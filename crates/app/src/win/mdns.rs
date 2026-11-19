//! Bonjour advertisement of `_airplay._tcp` and `_raop._tcp` (§4.1) with
//! automatic renaming on name conflicts ("Name (2)", "Name (3)" …).

use super::events::{EventSender, UiEvent};
use airplay::discovery_txt::{self, TxtOptions, AIRPLAY_SERVICE, RAOP_SERVICE};
use airplay::DeviceIdentity;
use crossbeam_channel::{unbounded, Sender};
use ism_common::config::conflict_name;
use win_media::dnssd::{self, RegisterResult, Registration, ServiceSpec, STATUS_NAME_CONFLICT};

/// Give up renaming after this many attempts.
const MAX_RENAMES: u32 = 20;

#[derive(Debug, Clone)]
pub struct MdnsParams {
    pub identity: DeviceIdentity,
    /// Name the user configured (or the computer name).
    pub base_name: String,
    pub port: u16,
    pub pin_required: bool,
    pub if_index: u32,
}

/// Outcome of handling a completion callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdnsOutcome {
    Ok,
    /// Re-registered under a new name.
    Renamed(String),
    Failed(u32),
    /// Stale callback from an older registration.
    Ignored,
}

pub struct Mdns {
    params: MdnsParams,
    attempt: u32,
    advertised: String,
    regs: Vec<Registration>,
    tx: Sender<RegisterResult>,
    failed: bool,
}

impl Mdns {
    /// Starts a forwarder thread turning DNS callbacks into `UiEvent::Mdns`.
    pub fn new(params: MdnsParams, events: EventSender) -> Mdns {
        let (tx, rx) = unbounded::<RegisterResult>();
        let _ = std::thread::Builder::new()
            .name("mdns-events".into())
            .spawn(move || {
                for r in rx {
                    events.send(UiEvent::Mdns(r));
                }
            });
        let advertised = params.base_name.clone();
        let mut m = Mdns {
            params,
            attempt: 1,
            advertised,
            regs: Vec::new(),
            tx,
            failed: false,
        };
        m.register();
        m
    }

    pub fn advertised_name(&self) -> &str {
        &self.advertised
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    fn register(&mut self) {
        self.regs.clear();
        self.failed = false;
        let p = &self.params;
        let host = format!("{}.local", win_platform::shell::dns_host_name());
        let opts = TxtOptions {
            pin_required: p.pin_required,
        };
        let specs = [
            ServiceSpec {
                instance: self.advertised.clone(),
                service: AIRPLAY_SERVICE.into(),
                host: host.clone(),
                port: p.port,
                txt: discovery_txt::airplay_txt(&p.identity, opts),
                if_index: p.if_index,
            },
            ServiceSpec {
                instance: discovery_txt::raop_instance_name(&p.identity, &self.advertised),
                service: RAOP_SERVICE.into(),
                host,
                port: p.port,
                txt: discovery_txt::raop_txt(&p.identity, opts),
                if_index: p.if_index,
            },
        ];
        for s in &specs {
            match dnssd::register(s, self.tx.clone()) {
                Ok(r) => self.regs.push(r),
                Err(e) => {
                    tracing::error!(service = %s.service, error = %e, "mDNS registration failed");
                    self.failed = true;
                }
            }
        }
        tracing::info!(name = %self.advertised, port = p.port, "mDNS registered");
    }

    /// Re-advertise with new parameters (name, PIN flag, port, interface).
    pub fn update(&mut self, params: MdnsParams) {
        let rename = params.base_name != self.params.base_name;
        self.params = params;
        if rename {
            self.attempt = 1;
            self.advertised = self.params.base_name.clone();
        }
        self.register();
    }

    /// Handle a completion callback.
    pub fn on_result(&mut self, r: &RegisterResult) -> MdnsOutcome {
        let current = if r.service == RAOP_SERVICE {
            discovery_txt::raop_instance_name(&self.params.identity, &self.advertised)
        } else {
            self.advertised.clone()
        };
        if r.instance != current {
            return MdnsOutcome::Ignored;
        }
        match r.status {
            0 => MdnsOutcome::Ok,
            STATUS_NAME_CONFLICT if self.attempt < MAX_RENAMES => {
                self.attempt += 1;
                self.advertised = conflict_name(&self.params.base_name, self.attempt);
                tracing::warn!(name = %self.advertised, "mDNS name conflict; renaming");
                self.register();
                MdnsOutcome::Renamed(self.advertised.clone())
            }
            s => {
                tracing::error!(status = s, service = %r.service, "mDNS registration completed with error");
                self.failed = true;
                MdnsOutcome::Failed(s)
            }
        }
    }
}

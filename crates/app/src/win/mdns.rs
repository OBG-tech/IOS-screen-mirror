//! Bonjour advertisement of `_airplay._tcp` and `_raop._tcp` (§4.1).

use super::events::{EventSender, UiEvent};
use airplay::discovery_txt::{self, TxtOptions, AIRPLAY_SERVICE, RAOP_SERVICE};
use airplay::DeviceIdentity;
use crossbeam_channel::{unbounded, Receiver, Sender, TryRecvError};
use ism_common::config::conflict_name;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use win_media::dnssd::{self, Registration, ServiceSpec, STATUS_NAME_CONFLICT};

const MAX_RENAMES: u32 = 20;
const REGISTER_TIMEOUT: Duration = Duration::from_millis(2500);
const WITHDRAW_TIMEOUT: Duration = Duration::from_millis(1250);

pub struct MdnsParams {
    pub identity: DeviceIdentity,
    pub base_name: String,
    pub port: u16,
    pub pin_required: bool,
    pub if_index: u32,
}

struct Publish {
    generation: u64,
    specs: [ServiceSpec; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Registered,
    NameConflict,
    Failed,
}

pub struct RegisterResult {
    generation: u64,
    outcome: Outcome,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MdnsOutcome {
    Registered,
    Renamed(String),
    Failed,
    Ignored,
}

pub struct Mdns {
    params: MdnsParams,
    attempt: u32,
    advertised: String,
    generation: u64,
    tx: Sender<Publish>,
    worker: JoinHandle<()>,
    failed: bool,
    refreshing: bool,
    started: bool,
}

fn withdraw(regs: &mut Vec<Registration>) {
    let pending: Vec<_> = regs.drain(..).map(Registration::withdraw).collect();
    let deadline = Instant::now() + WITHDRAW_TIMEOUT;
    for rx in pending {
        match rx.recv_deadline(deadline) {
            Ok(0) => tracing::info!("mDNS service withdrawn"),
            Ok(status) => tracing::warn!(status, "mDNS withdrawal failed"),
            Err(e) => tracing::warn!(error = %e, "mDNS withdrawal did not complete"),
        }
    }
}

fn publish(specs: &[ServiceSpec; 2], regs: &mut Vec<Registration>) -> Outcome {
    let pending = specs.each_ref().map(dnssd::register);
    let deadline = Instant::now() + REGISTER_TIMEOUT;
    let mut outcome = Outcome::Registered;
    for (spec, result) in specs.iter().zip(pending) {
        let service = &spec.service;
        let rx = match result {
            Ok(rx) => rx,
            Err(e) => {
                tracing::error!(%service, error = %e, "mDNS registration failed");
                outcome = Outcome::Failed;
                continue;
            }
        };
        match rx.recv_deadline(deadline) {
            Ok(Ok(r)) => regs.push(r),
            Ok(Err(STATUS_NAME_CONFLICT)) if outcome != Outcome::Failed => {
                outcome = Outcome::NameConflict;
            }
            Ok(Err(status)) => {
                tracing::error!(%service, status, "mDNS registration rejected");
                outcome = Outcome::Failed;
            }
            Err(e) => {
                tracing::error!(%service, error = %e, "mDNS registration did not complete");
                outcome = Outcome::Failed;
            }
        }
    }
    outcome
}

// Serialize withdrawal and registration off the UI thread. A burst of network
// changes during withdrawal only needs the most recent pair of records.
fn run(rx: Receiver<Publish>, events: EventSender) {
    let mut regs = Vec::with_capacity(2);
    while let Ok(mut next) = rx.recv() {
        withdraw(&mut regs);
        loop {
            match rx.try_recv() {
                Ok(newer) => next = newer,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        events.send(UiEvent::Mdns(RegisterResult {
            generation: next.generation,
            outcome: publish(&next.specs, &mut regs),
        }));
    }
    withdraw(&mut regs);
}

impl Mdns {
    pub fn new(params: MdnsParams, events: EventSender) -> std::io::Result<Mdns> {
        let (tx, rx) = unbounded();
        let worker = std::thread::Builder::new()
            .name("mdns".into())
            .spawn(move || run(rx, events))?;
        let advertised = params.base_name.clone();
        let mut m = Mdns {
            params,
            attempt: 1,
            advertised,
            generation: 0,
            tx,
            worker,
            failed: false,
            refreshing: false,
            started: true,
        };
        m.register();
        Ok(m)
    }

    pub fn stop(self) {
        drop(self.tx);
        if self.worker.join().is_err() {
            tracing::warn!("mDNS worker panicked");
        }
    }

    pub fn advertised_name(&self) -> &str {
        &self.advertised
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn refreshing(&self) -> bool {
        self.refreshing
    }

    pub fn refresh(&mut self) -> bool {
        if !self.refreshing {
            self.refreshing = true;
            self.register();
        }
        self.refreshing
    }

    fn register(&mut self) {
        let manual = self.refreshing;
        if !self.started {
            self.refreshing = true;
        }
        self.started = false;
        self.generation += 1;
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
        let generation = self.generation;
        tracing::info!(generation, name = %self.advertised, port = p.port, if_index = p.if_index, manual, "mDNS registration requested");
        if self.tx.send(Publish { generation, specs }).is_err() {
            self.failed = true;
            self.refreshing = false;
            tracing::error!("mDNS worker unavailable");
        }
    }

    pub fn update(&mut self, params: MdnsParams) {
        if params.base_name != self.params.base_name {
            self.attempt = 1;
            self.advertised = params.base_name.clone();
        }
        self.params = params;
        self.register();
    }

    pub fn on_result(&mut self, r: RegisterResult) -> MdnsOutcome {
        if r.generation != self.generation {
            return MdnsOutcome::Ignored;
        }
        if r.outcome == Outcome::NameConflict && self.attempt < MAX_RENAMES {
            self.attempt += 1;
            self.advertised = conflict_name(&self.params.base_name, self.attempt);
            tracing::warn!(name = %self.advertised, "mDNS name conflict; renaming");
            self.register();
            return MdnsOutcome::Renamed(self.advertised.clone());
        }
        self.refreshing = false;
        self.failed = r.outcome != Outcome::Registered;
        if self.failed {
            tracing::error!(generation = r.generation, "mDNS discovery unavailable");
            MdnsOutcome::Failed
        } else {
            tracing::info!(generation = r.generation, name = %self.advertised, port = self.params.port, "mDNS registered");
            MdnsOutcome::Registered
        }
    }
}

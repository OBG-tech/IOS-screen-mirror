//! mDNS service registration via the system `DnsServiceRegister` API
//! (Windows 10 1809+, §4.1). No UDP 5353 socket of our own, so it coexists
//! with Apple Bonjour.
//!
//! Name-conflict reporting by this API is verification item §16 #2: the
//! completion status is surfaced to the caller, who retries with
//! `ism_common::config::conflict_name`.

use crate::util::wide;
use crate::{MediaError, Result};
use crossbeam_channel::Sender;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::Dns::*;

/// `DNS_REQUEST_PENDING`: registration continues asynchronously.
const DNS_REQUEST_PENDING: u32 = 9506;
/// Name already in use (DNS_ERROR_RCODE_YXDOMAIN); verification item §16 #2.
pub const STATUS_NAME_CONFLICT: u32 = 9017;

#[derive(Debug, Clone)]
pub struct ServiceSpec {
    /// Instance name without the service type, e.g. `Living Room PC`.
    pub instance: String,
    /// `_airplay._tcp` / `_raop._tcp`.
    pub service: String,
    /// `<hostname>.local`
    pub host: String,
    pub port: u16,
    pub txt: Vec<(String, String)>,
    /// 0 = all interfaces.
    pub if_index: u32,
}

impl ServiceSpec {
    pub fn full_name(&self) -> String {
        format!("{}.{}.local", self.instance, self.service)
    }
}

/// Completion result delivered on the channel given to [`register`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterResult {
    pub service: String,
    pub instance: String,
    /// 0 = success; otherwise a DNS status code.
    pub status: u32,
}

struct Ctx {
    tx: Sender<RegisterResult>,
    service: String,
    instance: String,
}

/// A live registration; deregisters on drop.
pub struct Registration {
    req: Box<DNS_SERVICE_REGISTER_REQUEST>,
    instance: *mut DNS_SERVICE_INSTANCE,
    _ctx: Box<Ctx>,
    _strings: Vec<Vec<u16>>,
}

unsafe impl Send for Registration {}

unsafe extern "system" fn on_complete(
    status: u32,
    ctx: *const core::ffi::c_void,
    inst: *const DNS_SERVICE_INSTANCE,
) {
    if !ctx.is_null() {
        let ctx = &*(ctx as *const Ctx);
        let _ = ctx.tx.try_send(RegisterResult {
            service: ctx.service.clone(),
            instance: ctx.instance.clone(),
            status,
        });
    }
    if !inst.is_null() {
        DnsServiceFreeInstance(inst);
    }
}

unsafe extern "system" fn on_deregistered(
    _: u32,
    _: *const core::ffi::c_void,
    inst: *const DNS_SERVICE_INSTANCE,
) {
    if !inst.is_null() {
        DnsServiceFreeInstance(inst);
    }
}

pub fn register(spec: &ServiceSpec, tx: Sender<RegisterResult>) -> Result<Registration> {
    let name = wide(&spec.full_name());
    let host = wide(&spec.host);
    let mut strings: Vec<Vec<u16>> = Vec::with_capacity(spec.txt.len() * 2 + 2);
    let mut keys = Vec::with_capacity(spec.txt.len());
    let mut values = Vec::with_capacity(spec.txt.len());
    for (k, v) in &spec.txt {
        strings.push(wide(k));
        keys.push(PCWSTR(strings.last().unwrap().as_ptr()));
        strings.push(wide(v));
        values.push(PCWSTR(strings.last().unwrap().as_ptr()));
    }
    let instance = unsafe {
        DnsServiceConstructInstance(
            PCWSTR(name.as_ptr()),
            PCWSTR(host.as_ptr()),
            None,
            None,
            spec.port,
            0,
            0,
            keys.len() as u32,
            keys.as_ptr(),
            values.as_ptr(),
        )
    };
    if instance.is_null() {
        return Err(MediaError::Other(
            "DnsServiceConstructInstance failed".into(),
        ));
    }
    strings.push(name);
    strings.push(host);
    let ctx = Box::new(Ctx {
        tx,
        service: spec.service.clone(),
        instance: spec.instance.clone(),
    });
    let req = Box::new(DNS_SERVICE_REGISTER_REQUEST {
        Version: DNS_QUERY_REQUEST_VERSION1.0,
        InterfaceIndex: spec.if_index,
        pServiceInstance: instance,
        pRegisterCompletionCallback: Some(on_complete),
        pQueryContext: &*ctx as *const Ctx as *mut _,
        hCredentials: HANDLE::default(),
        unicastEnabled: BOOL(0),
    });
    let status = unsafe { DnsServiceRegister(&*req, None) };
    if status != DNS_REQUEST_PENDING {
        unsafe { DnsServiceFreeInstance(instance) };
        return Err(MediaError::Other(format!(
            "DnsServiceRegister failed: {status}"
        )));
    }
    Ok(Registration {
        req,
        instance,
        _ctx: ctx,
        _strings: strings,
    })
}

impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            // Deregistration completes through a callback too. Our context is
            // about to be freed, so use one that ignores it.
            self.req.pRegisterCompletionCallback = Some(on_deregistered);
            self.req.pQueryContext = std::ptr::null_mut();
            let _ = DnsServiceDeRegister(&*self.req, None);
            DnsServiceFreeInstance(self.instance);
        }
    }
}

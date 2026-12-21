//! Asynchronous DNS-SD registration and withdrawal via Windows DNS (§4.1).

use crate::util::wide;
use crate::{MediaError, Result};
use crossbeam_channel::{bounded, Receiver, Sender};
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::Dns::*;

const DNS_REQUEST_PENDING: u32 = 9506;
/// DNS_ERROR_RCODE_YXDOMAIN; verification item §16 #2.
pub const STATUS_NAME_CONFLICT: u32 = 9017;

#[derive(Debug, Clone)]
pub struct ServiceSpec {
    pub instance: String,
    pub service: String,
    pub host: String,
    pub port: u16,
    pub txt: Vec<(String, String)>,
    /// 0 = all interfaces.
    pub if_index: u32,
}

pub type RegisterResult = std::result::Result<Registration, u32>;

enum Completion {
    Register(Sender<RegisterResult>),
    Withdraw(Sender<u32>),
}

struct Request {
    raw: DNS_SERVICE_REGISTER_REQUEST,
    _strings: Vec<Vec<u16>>,
    completion: Option<Completion>,
}

// Ownership of the boxed request passes exclusively to the DNS callback and
// back via the channel. The instance and its backing strings stay at fixed addresses.
unsafe impl Send for Request {}

impl Drop for Request {
    fn drop(&mut self) {
        unsafe { DnsServiceFreeInstance(self.raw.pServiceInstance) };
    }
}

impl Request {
    fn submit(mut self: Box<Self>, completion: Completion) {
        let withdraw = matches!(completion, Completion::Withdraw(_));
        self.completion = Some(completion);
        // A pending call owns the request until its one completion, even if
        // the caller stops waiting. Synchronous errors have no callback.
        let ptr = Box::into_raw(self);
        unsafe {
            (*ptr).raw.pQueryContext = ptr.cast();
            let raw = &raw const (*ptr).raw;
            let status = if withdraw {
                DnsServiceDeRegister(raw, None)
            } else {
                DnsServiceRegister(raw, None)
            };
            if status != DNS_REQUEST_PENDING {
                on_complete(status, ptr.cast(), std::ptr::null());
            }
        }
    }
}

unsafe extern "system" fn on_complete(
    status: u32,
    ctx: *const core::ffi::c_void,
    inst: *const DNS_SERVICE_INSTANCE,
) {
    let mut req = Box::from_raw(ctx.cast_mut().cast::<Request>());
    if !inst.is_null() && !std::ptr::eq(inst, req.raw.pServiceInstance) {
        DnsServiceFreeInstance(inst);
    }
    match req.completion.take() {
        Some(Completion::Register(tx)) => {
            let result = if status == 0 {
                Ok(Registration(Some(req)))
            } else {
                Err(status)
            };
            let _ = tx.try_send(result);
        }
        Some(Completion::Withdraw(tx)) => {
            let _ = tx.try_send(status);
        }
        None => {}
    }
}

pub struct Registration(Option<Box<Request>>);

impl Registration {
    pub fn withdraw(mut self) -> Receiver<u32> {
        let (tx, rx) = bounded(1);
        if let Some(req) = self.0.take() {
            req.submit(Completion::Withdraw(tx));
        }
        rx
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // A late successful registration must not outlive its abandoned receiver.
        if let Some(req) = self.0.take() {
            req.submit(Completion::Withdraw(bounded(1).0));
        }
    }
}

pub fn register(spec: &ServiceSpec) -> Result<Receiver<RegisterResult>> {
    let name = wide(&format!("{}.{}.local", spec.instance, spec.service));
    let host = wide(&spec.host);
    let mut strings = Vec::with_capacity(spec.txt.len() * 2 + 2);
    let mut keys = Vec::with_capacity(spec.txt.len());
    let mut values = Vec::with_capacity(spec.txt.len());
    for (k, v) in &spec.txt {
        let (key, value) = (wide(k), wide(v));
        keys.push(PCWSTR(key.as_ptr()));
        values.push(PCWSTR(value.as_ptr()));
        strings.extend([key, value]);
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
    strings.extend([name, host]);
    let req = Box::new(Request {
        raw: DNS_SERVICE_REGISTER_REQUEST {
            Version: DNS_QUERY_REQUEST_VERSION1.0,
            InterfaceIndex: spec.if_index,
            pServiceInstance: instance,
            pRegisterCompletionCallback: Some(on_complete),
            pQueryContext: std::ptr::null_mut(),
            hCredentials: HANDLE::default(),
            unicastEnabled: BOOL(0),
        },
        _strings: strings,
        completion: None,
    });
    let (tx, rx) = bounded(1);
    req.submit(Completion::Register(tx));
    Ok(rx)
}

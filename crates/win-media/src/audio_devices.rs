//! Audio endpoint enumeration and change notifications (§6.2, §6.3).

use crate::util::from_wide;
use crate::Result;
use crossbeam_channel::Sender;
use ism_common::status::AudioDeviceInfo;
use windows::core::{implement, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    DefaultChanged,
    Added(String),
    Removed(String),
    StateChanged(String),
}

pub fn enumerator() -> Result<IMMDeviceEnumerator> {
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

pub fn device_id(dev: &IMMDevice) -> Result<String> {
    unsafe {
        let p = dev.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s)
    }
}

fn friendly_name(dev: &IMMDevice) -> String {
    unsafe {
        dev.OpenPropertyStore(STGM_READ)
            .and_then(|ps| ps.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
}

/// Default render endpoint for the multimedia role.
pub fn default_device(e: &IMMDeviceEnumerator) -> Option<IMMDevice> {
    unsafe { e.GetDefaultAudioEndpoint(eRender, eMultimedia).ok() }
}

/// Active endpoint by ID (`None` if missing or not active).
pub fn device_by_id(e: &IMMDeviceEnumerator, id: &str) -> Option<IMMDevice> {
    let w = crate::util::wide(id);
    unsafe {
        let d = e.GetDevice(PCWSTR(w.as_ptr())).ok()?;
        let state = d.GetState().ok()?;
        (state == DEVICE_STATE_ACTIVE).then_some(d)
    }
}

/// All active render endpoints.
pub fn list() -> Result<Vec<AudioDeviceInfo>> {
    let e = enumerator()?;
    let default_id = default_device(&e).and_then(|d| device_id(&d).ok());
    let mut out = Vec::new();
    unsafe {
        let coll = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..coll.GetCount()? {
            let d = coll.Item(i)?;
            let id = device_id(&d)?;
            out.push(AudioDeviceInfo {
                is_default: default_id.as_deref() == Some(id.as_str()),
                name: friendly_name(&d),
                id,
            });
        }
    }
    Ok(out)
}

/// IMMNotificationClient that forwards to a channel; never blocks (§6.3).
#[implement(IMMNotificationClient)]
struct Notifier {
    tx: Sender<DeviceEvent>,
}

fn pcwstr(p: &PCWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { from_wide(p.as_wide()) }
    }
}

impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        let _ = self.tx.try_send(DeviceEvent::StateChanged(pcwstr(id)));
        Ok(())
    }
    fn OnDeviceAdded(&self, id: &PCWSTR) -> windows::core::Result<()> {
        let _ = self.tx.try_send(DeviceEvent::Added(pcwstr(id)));
        Ok(())
    }
    fn OnDeviceRemoved(&self, id: &PCWSTR) -> windows::core::Result<()> {
        let _ = self.tx.try_send(DeviceEvent::Removed(pcwstr(id)));
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eMultimedia {
            let _ = self.tx.try_send(DeviceEvent::DefaultChanged);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Registered notification client; unregisters on drop.
pub struct DeviceWatcher {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

unsafe impl Send for DeviceWatcher {}

impl DeviceWatcher {
    pub fn new(tx: Sender<DeviceEvent>) -> Result<Self> {
        let enumerator = enumerator()?;
        let client: IMMNotificationClient = Notifier { tx }.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client)? };
        Ok(DeviceWatcher { enumerator, client })
    }
}

impl Drop for DeviceWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

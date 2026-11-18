//! Network category (Public / Private / Domain) and change events via
//! `INetworkListManager` (§4.2).

use crate::Result;
use windows::core::{implement, Interface, GUID};
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::System::Com::{CoCreateInstance, IConnectionPoint, IConnectionPointContainer, CLSCTX_ALL};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Public,
    Private,
    Domain,
    Unknown,
}

fn manager() -> Result<INetworkListManager> {
    Ok(unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)? })
}

/// Category of the connected networks; the most restrictive wins
/// (any Public network → Public).
pub fn current_category() -> Result<Category> {
    let m = manager()?;
    let mut result = Category::Unknown;
    unsafe {
        let nets = m.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        loop {
            let mut item = [None];
            let mut fetched = 0u32;
            if nets.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(net) = item[0].take() else { break };
            let c = match net.GetCategory()? {
                NLM_NETWORK_CATEGORY_PUBLIC => Category::Public,
                NLM_NETWORK_CATEGORY_PRIVATE => Category::Private,
                NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => Category::Domain,
                _ => Category::Unknown,
            };
            result = match (result, c) {
                (_, Category::Public) | (Category::Public, _) => Category::Public,
                (Category::Unknown, x) => x,
                (x, _) => x,
            };
        }
    }
    Ok(result)
}

#[implement(INetworkEvents)]
struct Sink {
    cb: Box<dyn Fn() + Send + Sync>,
}

impl INetworkEvents_Impl for Sink_Impl {
    fn NetworkAdded(&self, _: &GUID) -> windows::core::Result<()> {
        (self.cb)();
        Ok(())
    }
    fn NetworkDeleted(&self, _: &GUID) -> windows::core::Result<()> {
        (self.cb)();
        Ok(())
    }
    fn NetworkConnectivityChanged(&self, _: &GUID, _: NLM_CONNECTIVITY) -> windows::core::Result<()> {
        (self.cb)();
        Ok(())
    }
    fn NetworkPropertyChanged(&self, _: &GUID, _: NLM_NETWORK_PROPERTY_CHANGE) -> windows::core::Result<()> {
        (self.cb)();
        Ok(())
    }
}

/// Active event subscription; unadvises on drop. The callback runs on a
/// system thread and must only post a message.
pub struct NetworkWatcher {
    cp: IConnectionPoint,
    cookie: u32,
    _mgr: INetworkListManager,
}

impl NetworkWatcher {
    pub fn new(cb: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let mgr = manager()?;
        unsafe {
            let cpc: IConnectionPointContainer = mgr.cast()?;
            let cp = cpc.FindConnectionPoint(&INetworkEvents::IID)?;
            let sink: INetworkEvents = Sink { cb: Box::new(cb) }.into();
            let cookie = cp.Advise(&sink)?;
            Ok(NetworkWatcher { cp, cookie, _mgr: mgr })
        }
    }
}

impl Drop for NetworkWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cp.Unadvise(self.cookie);
        }
    }
}

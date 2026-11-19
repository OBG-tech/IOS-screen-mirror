//! Network category (Public / Private / Domain) and change events via
//! `INetworkListManager` (§4.2).

use crate::Result;
use windows::core::{implement, Interface, GUID};
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::System::Com::{
    CoCreateInstance, IConnectionPoint, IConnectionPointContainer, CLSCTX_ALL,
};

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

/// Connectivity bits that mean the adapter actually carries traffic.
const TRAFFIC: i32 = NLM_CONNECTIVITY_IPV4_SUBNET.0
    | NLM_CONNECTIVITY_IPV4_LOCALNETWORK.0
    | NLM_CONNECTIVITY_IPV4_INTERNET.0
    | NLM_CONNECTIVITY_IPV6_SUBNET.0
    | NLM_CONNECTIVITY_IPV6_LOCALNETWORK.0
    | NLM_CONNECTIVITY_IPV6_INTERNET.0;

impl Category {
    /// Higher = more permissive for local discovery.
    fn rank(self) -> u8 {
        match self {
            Category::Unknown => 0,
            Category::Public => 1,
            Category::Private => 2,
            Category::Domain => 3,
        }
    }
}

fn adapter_index(guid: &GUID) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceGuidToLuid, ConvertInterfaceLuidToIndex,
    };
    use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let mut luid = NET_LUID_LH::default();
    let mut index = 0u32;
    unsafe {
        if ConvertInterfaceGuidToLuid(guid, &mut luid).is_err()
            || ConvertInterfaceLuidToIndex(&luid, &mut index).is_err()
        {
            return None;
        }
    }
    Some(index)
}

/// Category of the network the receiver is reachable on.
///
/// With `if_index != 0` (a NIC chosen in settings) this is that adapter's
/// network. Otherwise only adapters that actually carry traffic count and
/// the most permissive one wins: an idle VPN or virtual adapter on a Public
/// network must not hide the Private Wi-Fi the iPhone is on.
pub fn current_category(if_index: u32) -> Result<Category> {
    let m = manager()?;
    let mut active = Category::Unknown;
    let mut idle = Category::Unknown;
    unsafe {
        let conns = m.GetNetworkConnections()?;
        loop {
            let mut item = [None];
            let mut fetched = 0u32;
            if conns.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(conn) = item[0].take() else { break };
            let connectivity = conn.GetConnectivity().map(|c| c.0).unwrap_or(0);
            if connectivity == NLM_CONNECTIVITY_DISCONNECTED.0 {
                continue;
            }
            let c = match conn.GetNetwork().and_then(|n| n.GetCategory()) {
                Ok(NLM_NETWORK_CATEGORY_PUBLIC) => Category::Public,
                Ok(NLM_NETWORK_CATEGORY_PRIVATE) => Category::Private,
                Ok(NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED) => Category::Domain,
                _ => Category::Unknown,
            };
            if if_index != 0 {
                if conn.GetAdapterId().ok().and_then(|g| adapter_index(&g)) == Some(if_index) {
                    return Ok(c);
                }
                continue;
            }
            let slot = if connectivity & TRAFFIC != 0 {
                &mut active
            } else {
                &mut idle
            };
            if c.rank() > slot.rank() {
                *slot = c;
            }
        }
    }
    Ok(if if_index != 0 {
        Category::Unknown
    } else if active != Category::Unknown {
        active
    } else {
        idle
    })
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
    fn NetworkConnectivityChanged(
        &self,
        _: &GUID,
        _: NLM_CONNECTIVITY,
    ) -> windows::core::Result<()> {
        (self.cb)();
        Ok(())
    }
    fn NetworkPropertyChanged(
        &self,
        _: &GUID,
        _: NLM_NETWORK_PROPERTY_CHANGE,
    ) -> windows::core::Result<()> {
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
            Ok(NetworkWatcher {
                cp,
                cookie,
                _mgr: mgr,
            })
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

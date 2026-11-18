//! Windows Firewall rules (§4.2). Only called from an elevated process
//! (`--firewall add|remove`); `status()` works unelevated.
//!
//! Rules: `ios-screen-mirror (TCP-In)` / `(UDP-In)`, group `ios-screen-mirror`,
//! program = this exe, remote = LocalSubnet, any port, profile Private
//! (+ Public on request).

use crate::{PlatformError, Result};
use windows::core::BSTR;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub const GROUP: &str = "ios-screen-mirror";
const RULES: [(&str, i32); 2] = [("ios-screen-mirror (TCP-In)", 6), ("ios-screen-mirror (UDP-In)", 17)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FirewallStatus {
    /// Both rules exist, are enabled and point at `exe`.
    pub present: bool,
    /// Rules include the Public profile.
    pub public: bool,
}

fn policy() -> Result<INetFwPolicy2> {
    Ok(unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)? })
}

/// Add (or replace) both rules for `exe`. Requires elevation.
pub fn add(exe: &str, public: bool) -> Result<()> {
    remove()?;
    let pol = policy()?;
    unsafe {
        let rules = pol.Rules()?;
        let mut profiles = NET_FW_PROFILE2_PRIVATE.0;
        if public {
            profiles |= NET_FW_PROFILE2_PUBLIC.0;
        }
        for (name, proto) in RULES {
            let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
            r.SetName(&BSTR::from(name))?;
            r.SetGrouping(&BSTR::from(GROUP))?;
            r.SetApplicationName(&BSTR::from(exe))?;
            r.SetProtocol(proto)?;
            r.SetDirection(NET_FW_RULE_DIR_IN)?;
            r.SetAction(NET_FW_ACTION_ALLOW)?;
            r.SetRemoteAddresses(&BSTR::from("LocalSubnet"))?;
            r.SetProfiles(profiles)?;
            r.SetEnabled(VARIANT_TRUE)?;
            rules.Add(&r)?;
        }
    }
    Ok(())
}

/// Remove every rule of our group (including ones a portable copy added).
pub fn remove() -> Result<()> {
    let pol = policy()?;
    unsafe {
        let rules = pol.Rules()?;
        for (name, _) in RULES {
            // Remove deletes one rule per call; loop while any remain.
            for _ in 0..16 {
                if rules.Item(&BSTR::from(name)).is_err() {
                    break;
                }
                rules.Remove(&BSTR::from(name)).map_err(PlatformError::from)?;
            }
        }
    }
    Ok(())
}

pub fn status(exe: &str) -> Result<FirewallStatus> {
    let pol = policy()?;
    let mut st = FirewallStatus { present: true, public: true };
    unsafe {
        let rules = pol.Rules()?;
        for (name, _) in RULES {
            match rules.Item(&BSTR::from(name)) {
                Ok(r) => {
                    let app = r.ApplicationName().map(|b| b.to_string()).unwrap_or_default();
                    let enabled = r.Enabled().map(|v| v != VARIANT_FALSE).unwrap_or(false);
                    if !enabled || !app.eq_ignore_ascii_case(exe) {
                        st.present = false;
                    }
                    let prof = r.Profiles().unwrap_or(0);
                    if prof & NET_FW_PROFILE2_PUBLIC.0 == 0 {
                        st.public = false;
                    }
                }
                Err(_) => {
                    st.present = false;
                    st.public = false;
                }
            }
        }
    }
    Ok(st)
}

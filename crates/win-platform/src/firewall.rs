//! Windows Firewall rules (§4.2). Only called from an elevated process
//! (`--firewall add|remove`); `status()` works unelevated.
//!
//! Rules: `ios-screen-mirror (TCP-In)` / `(UDP-In)`, group `ios-screen-mirror`,
//! program = this exe, remote = LocalSubnet, any port, profile Private
//! (+ Public on request).

use crate::{PlatformError, Result};
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub const GROUP: &str = "ios-screen-mirror";
const RULES: [(&str, i32); 2] = [
    ("ios-screen-mirror (TCP-In)", 6),
    ("ios-screen-mirror (UDP-In)", 17),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FirewallStatus {
    /// Inbound TCP and UDP reach `exe` on the Private profile (and on Domain
    /// while connected to a domain network), by any rule.
    pub present: bool,
    /// Same for the Public profile.
    pub public: bool,
    /// Our own named rules exist (what `remove()` deletes).
    pub ours: bool,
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
                rules
                    .Remove(&BSTR::from(name))
                    .map_err(PlatformError::from)?;
            }
        }
    }
    Ok(())
}

/// Normalise a program path for comparison: expand `%VAR%`, drop a `\\?\`
/// prefix, lower-case.
fn norm_path(p: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let mut s = p.trim().to_owned();
    if s.contains('%') {
        let src = crate::util::wide(&s);
        let mut buf = vec![0u16; 1024];
        let n = unsafe {
            ExpandEnvironmentStringsW(windows::core::PCWSTR(src.as_ptr()), Some(&mut buf))
        } as usize;
        if n > 0 && n <= buf.len() {
            s = crate::util::from_wide(&buf);
        }
    }
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.to_lowercase()
}

/// Rule covers every local port (empty or `*`).
fn any_port(r: &INetFwRule) -> bool {
    let p = unsafe { r.LocalPorts() }
        .map(|b| b.to_string())
        .unwrap_or_default();
    let p = p.trim();
    p.is_empty() || p == "*"
}

/// Whether inbound TCP + UDP to `exe` is allowed, per profile.
///
/// Counts every enabled inbound rule for this program, not only ours: when
/// the user answers Windows' own "allow access" prompt, the system creates
/// `TCP/UDP Query User{…}` rules that are just as effective. Block rules win
/// over allow rules, and a profile with the firewall off allows everything.
pub fn status(exe: &str) -> Result<FirewallStatus> {
    use windows::Win32::System::Ole::IEnumVARIANT;
    use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_DISPATCH};

    let pol = policy()?;
    let exe_n = norm_path(exe);
    // Profile bitmasks per protocol (0 = TCP, 1 = UDP).
    let mut allow = [0i32; 2];
    let mut block = [0i32; 2];
    let mut ours = [false; 2];
    unsafe {
        let rules = pol.Rules()?;
        let en: IEnumVARIANT = rules._NewEnum()?.cast()?;
        loop {
            let mut v = [VARIANT::default()];
            let mut fetched = 0u32;
            if en.Next(&mut v, &mut fetched).is_err() || fetched == 0 {
                break;
            }
            let rule = {
                let inner = &v[0].Anonymous.Anonymous;
                if inner.vt == VT_DISPATCH {
                    inner
                        .Anonymous
                        .pdispVal
                        .as_ref()
                        .and_then(|d| d.cast::<INetFwRule>().ok())
                } else {
                    None
                }
            };
            let _ = VariantClear(&mut v[0]);
            let Some(r) = rule else { continue };

            let Ok(app) = r.ApplicationName() else {
                continue;
            };
            if app.is_empty() || norm_path(&app.to_string()) != exe_n {
                continue;
            }
            if r.Direction().ok() != Some(NET_FW_RULE_DIR_IN)
                || r.Enabled().ok() != Some(VARIANT_TRUE)
            {
                continue;
            }
            let protos: &[usize] = match r.Protocol().unwrap_or(0) {
                6 => &[0],
                17 => &[1],
                256 => &[0, 1], // NET_FW_IP_PROTOCOL_ANY
                _ => continue,
            };
            let name = r.Name().map(|b| b.to_string()).unwrap_or_default();
            for (i, (n, _)) in RULES.iter().enumerate() {
                if name == *n {
                    ours[i] = true;
                }
            }
            if !any_port(&r) {
                continue;
            }
            let prof = r.Profiles().unwrap_or(0);
            let target = if r.Action().ok() == Some(NET_FW_ACTION_ALLOW) {
                &mut allow
            } else {
                &mut block
            };
            for &p in protos {
                target[p] |= prof;
            }
        }

        let allowed = |profile: NET_FW_PROFILE_TYPE2| -> bool {
            if pol
                .get_FirewallEnabled(profile)
                .map(|v| v == VARIANT_FALSE)
                .unwrap_or(false)
            {
                return true;
            }
            if pol
                .get_BlockAllInboundTraffic(profile)
                .map(|v| v != VARIANT_FALSE)
                .unwrap_or(false)
            {
                return false;
            }
            (0..2).all(|p| allow[p] & profile.0 != 0 && block[p] & profile.0 == 0)
        };
        let current = pol.CurrentProfileTypes().unwrap_or(0);
        let domain_ok = current & NET_FW_PROFILE2_DOMAIN.0 == 0 || allowed(NET_FW_PROFILE2_DOMAIN);
        Ok(FirewallStatus {
            present: allowed(NET_FW_PROFILE2_PRIVATE) && domain_ok,
            public: allowed(NET_FW_PROFILE2_PUBLIC),
            ours: ours[0] && ours[1],
        })
    }
}

/// Calls `cb` (on a background thread) whenever the firewall rule set
/// changes. Event-driven via `RegNotifyChangeKeyValue` on the policy key,
/// which standard users may read; no polling.
pub struct FirewallWatcher {
    stop: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

const RULES_KEY: windows::core::PCWSTR =
    windows::core::w!(r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy");

impl FirewallWatcher {
    pub fn new(cb: impl Fn() + Send + 'static) -> Result<Self> {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Registry::*;
        use windows::Win32::System::Threading::{
            CreateEventW, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
        };

        let mut key = HKEY::default();
        unsafe {
            RegOpenKeyExW(HKEY_LOCAL_MACHINE, RULES_KEY, None, KEY_NOTIFY, &mut key)
                .ok()
                .map_err(PlatformError::from)?;
        }
        let arm = move |key: HKEY, ev: HANDLE| unsafe {
            RegNotifyChangeKeyValue(
                key,
                true,
                REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET,
                Some(ev),
                true,
            )
        };
        let (change, stop) = unsafe {
            let change = CreateEventW(None, false, false, None);
            let stop = CreateEventW(None, true, false, None);
            match (change, stop) {
                (Ok(c), Ok(s)) => (c, s),
                (c, s) => {
                    for h in [c, s].into_iter().flatten() {
                        let _ = CloseHandle(h);
                    }
                    let _ = RegCloseKey(key);
                    return Err(PlatformError::Other("CreateEvent failed".into()));
                }
            }
        };
        if let Err(e) = arm(key, change).ok() {
            unsafe {
                let _ = CloseHandle(change);
                let _ = CloseHandle(stop);
                let _ = RegCloseKey(key);
            }
            return Err(e.into());
        }
        // Raw values so the thread closure is Send; the thread owns `key` and
        // `change`, `stop` lives until Drop has joined the thread.
        let (key_raw, change_raw, stop_raw) = (key.0 as isize, change.0 as isize, stop.0 as isize);
        let thread = std::thread::Builder::new()
            .name("firewall-watch".into())
            .spawn(move || {
                let key = HKEY(key_raw as _);
                let change = HANDLE(change_raw as _);
                let stop = HANDLE(stop_raw as _);
                loop {
                    let r = unsafe { WaitForMultipleObjects(&[change, stop], false, INFINITE) };
                    if r != WAIT_OBJECT_0 {
                        break; // stop signalled or wait failed
                    }
                    // A rule edit is a burst of writes; let it settle.
                    if unsafe { WaitForSingleObject(stop, 300) } == WAIT_OBJECT_0 {
                        break;
                    }
                    if arm(key, change).is_err() {
                        tracing::warn!("re-arming the firewall watcher failed");
                        cb();
                        break;
                    }
                    cb();
                }
                unsafe {
                    let _ = CloseHandle(change);
                    let _ = RegCloseKey(key);
                }
            })?;
        Ok(FirewallWatcher {
            stop: stop_raw,
            thread: Some(thread),
        })
    }
}

impl Drop for FirewallWatcher {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::SetEvent;
        let stop = HANDLE(self.stop as _);
        unsafe {
            let _ = SetEvent(stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(stop);
        }
    }
}

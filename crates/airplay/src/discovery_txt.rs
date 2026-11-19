//! TXT records for `_airplay._tcp` and `_raop._tcp` (§4.1).
//!
//! Feature/flag values follow UxPlay; they are verification item §16 #1.

use crate::{DeviceIdentity, MODEL, SOURCE_VERSION};

pub const AIRPLAY_SERVICE: &str = "_airplay._tcp";
pub const RAOP_SERVICE: &str = "_raop._tcp";

/// Feature bits (low, high). Mirrors UxPlay's default advertisement.
pub const FEATURES_LO: u32 = 0x5A7F_FEE6;
pub const FEATURES_HI: u32 = 0x0;

/// Status flags. 0x4 = "audio cable attached" (as advertised by UxPlay).
pub const FLAGS_DEFAULT: u32 = 0x4;
/// Set when a PIN is required for unpaired devices (verification item §16 #1).
pub const FLAG_PIN_REQUIRED: u32 = 0x8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxtOptions {
    pub pin_required: bool,
}

pub fn features_string() -> String {
    format!("0x{FEATURES_LO:X},0x{FEATURES_HI:X}")
}

fn flags(opts: TxtOptions) -> String {
    let mut f = FLAGS_DEFAULT;
    if opts.pin_required {
        f |= FLAG_PIN_REQUIRED;
    }
    format!("0x{f:X}")
}

pub type Txt = Vec<(String, String)>;

fn kv(k: &str, v: impl Into<String>) -> (String, String) {
    (k.to_owned(), v.into())
}

/// Records for `<name>._airplay._tcp.local`.
pub fn airplay_txt(id: &DeviceIdentity, opts: TxtOptions) -> Txt {
    vec![
        kv("deviceid", id.device_id_string()),
        kv("features", features_string()),
        kv("flags", flags(opts)),
        kv("model", MODEL),
        kv("pi", id.pi.clone()),
        kv("pk", id.public_key_hex()),
        kv("srcvers", SOURCE_VERSION),
        kv("vv", "2"),
    ]
}

/// Instance name for `_raop._tcp`: `<deviceid without colons>@<name>`.
pub fn raop_instance_name(id: &DeviceIdentity, name: &str) -> String {
    format!("{}@{}", id.device_id_compact(), name)
}

/// Records for `<deviceid>@<name>._raop._tcp.local`.
pub fn raop_txt(id: &DeviceIdentity, opts: TxtOptions) -> Txt {
    vec![
        kv("ch", "2"),
        kv("cn", "0,1,2,3"),
        kv("da", "true"),
        kv("et", "0,3,5"),
        kv("vv", "2"),
        kv("ft", features_string()),
        kv("am", MODEL),
        kv("md", "0,1,2"),
        kv("rhd", "5.6.0.0"),
        kv("pw", "false"),
        kv("sf", flags(opts)),
        kv("sr", "44100"),
        kv("ss", "16"),
        kv("sv", "false"),
        kv("tp", "UDP"),
        kv("txtvers", "1"),
        kv("vs", SOURCE_VERSION),
        kv("vn", "65537"),
        kv("pk", id.public_key_hex()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records() {
        let id = DeviceIdentity::generate();
        let t = airplay_txt(
            &id,
            TxtOptions {
                pin_required: false,
            },
        );
        let get = |k: &str| {
            t.iter()
                .find(|(a, _)| a == k)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        assert_eq!(get("model"), MODEL);
        assert_eq!(get("flags"), "0x4");
        assert_eq!(get("pk").len(), 64);
        let t = airplay_txt(&id, TxtOptions { pin_required: true });
        assert!(t.iter().any(|(k, v)| k == "flags" && v == "0xC"));
        let name = raop_instance_name(&id, "PC");
        assert!(name.ends_with("@PC"));
        assert_eq!(name.len(), 12 + 3);
        // Every TXT string must fit into one 255-byte TXT chunk.
        for (k, v) in raop_txt(
            &id,
            TxtOptions {
                pin_required: false,
            },
        ) {
            assert!(k.len() + v.len() + 1 <= 255);
        }
    }
}

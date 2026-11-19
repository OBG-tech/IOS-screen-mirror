//! `GET /info` response (binary plist). Display parameters tell iOS the
//! desired mirroring resolution / frame rate (§5.3).

use crate::{discovery_txt, DeviceIdentity, MODEL, SOURCE_VERSION};
use plist::{Dictionary, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayParams {
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
}

#[derive(Debug, Clone)]
pub struct InfoParams<'a> {
    pub identity: &'a DeviceIdentity,
    pub name: &'a str,
    pub display: DisplayParams,
    /// Advertise H.265 support (§5.3; exact field is verification item §16 #6).
    pub hevc: bool,
    pub pin_required: bool,
}

fn int(v: i64) -> Value {
    Value::Integer(v.into())
}

pub fn build_info(p: &InfoParams<'_>) -> Vec<u8> {
    let mut root = Dictionary::new();

    let mut audio_formats = Vec::new();
    for ty in [100i64, 101] {
        let mut d = Dictionary::new();
        d.insert("type".into(), int(ty));
        d.insert("audioInputFormats".into(), int(0x0100_0000));
        d.insert("audioOutputFormats".into(), int(0x0100_0000));
        audio_formats.push(Value::Dictionary(d));
    }
    root.insert("audioFormats".into(), Value::Array(audio_formats));

    let mut latencies = Vec::new();
    for ty in [100i64, 101] {
        let mut d = Dictionary::new();
        d.insert("type".into(), int(ty));
        d.insert("audioType".into(), Value::String("default".into()));
        d.insert("inputLatencyMicros".into(), int(0));
        d.insert("outputLatencyMicros".into(), int(0));
        latencies.push(Value::Dictionary(d));
    }
    root.insert("audioLatencies".into(), Value::Array(latencies));

    let mut display = Dictionary::new();
    display.insert(
        "uuid".into(),
        Value::String("e0ff8a27-6738-3d56-8a16-cc53aacee925".into()),
    );
    display.insert("width".into(), int(p.display.width as i64));
    display.insert("height".into(), int(p.display.height as i64));
    display.insert("widthPixels".into(), int(p.display.width as i64));
    display.insert("heightPixels".into(), int(p.display.height as i64));
    display.insert("widthPhysical".into(), Value::Boolean(false));
    display.insert("heightPhysical".into(), Value::Boolean(false));
    display.insert(
        "refreshRate".into(),
        Value::Real(1.0 / p.display.max_fps.max(1) as f64),
    );
    display.insert("maxFPS".into(), int(p.display.max_fps as i64));
    display.insert("overscanned".into(), Value::Boolean(false));
    display.insert("rotation".into(), Value::Boolean(false));
    display.insert("features".into(), int(if p.hevc { 30 } else { 14 }));
    root.insert(
        "displays".into(),
        Value::Array(vec![Value::Dictionary(display)]),
    );

    let features = ((discovery_txt::FEATURES_HI as i64) << 32) | discovery_txt::FEATURES_LO as i64;
    root.insert("features".into(), int(features));
    root.insert(
        "deviceID".into(),
        Value::String(p.identity.device_id_string()),
    );
    root.insert(
        "macAddress".into(),
        Value::String(p.identity.device_id_string()),
    );
    root.insert("keepAliveLowPower".into(), Value::Boolean(true));
    root.insert("keepAliveSendStatsAsBody".into(), Value::Boolean(true));
    root.insert("model".into(), Value::String(MODEL.into()));
    root.insert("name".into(), Value::String(p.name.into()));
    root.insert("pi".into(), Value::String(p.identity.pi.clone()));
    root.insert("pk".into(), Value::Data(p.identity.public_key().to_vec()));
    root.insert("sourceVersion".into(), Value::String(SOURCE_VERSION.into()));
    let mut flags = discovery_txt::FLAGS_DEFAULT as i64;
    if p.pin_required {
        flags |= discovery_txt::FLAG_PIN_REQUIRED as i64;
    }
    root.insert("statusFlags".into(), int(flags));
    root.insert("vv".into(), int(2));

    let mut out = Vec::with_capacity(1024);
    Value::Dictionary(root)
        .to_writer_binary(&mut out)
        .expect("writing plist to Vec cannot fail");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_is_binary_plist() {
        let id = DeviceIdentity::generate();
        let bytes = build_info(&InfoParams {
            identity: &id,
            name: "PC",
            display: DisplayParams {
                width: 1920,
                height: 1080,
                max_fps: 60,
            },
            hevc: false,
            pin_required: true,
        });
        assert!(bytes.starts_with(b"bplist00"));
        let v = Value::from_reader(std::io::Cursor::new(&bytes)).unwrap();
        let d = v.as_dictionary().unwrap();
        assert_eq!(d.get("name").and_then(|v| v.as_string()), Some("PC"));
        let disp = d.get("displays").unwrap().as_array().unwrap()[0]
            .as_dictionary()
            .unwrap();
        assert_eq!(disp.get("width").unwrap().as_unsigned_integer(), Some(1920));
    }
}

//! Static UI strings for zh-CN and en-US (design §8.4).
//!
//! Every key must define both languages; the `strings!` macro only accepts
//! entries with both `zh` and `en`, so a missing translation is a compile error.
//! Placeholders use `{0}`, `{1}`… and are filled by [`Lang::fmt`].

mod strings;

pub use strings::Key;

use serde::{Deserialize, Serialize};

/// Concrete UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// User preference stored in config: follow the OS or a fixed language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LangPref {
    #[default]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

impl LangPref {
    /// Resolve against the OS UI language tag (e.g. `zh-CN`, `en-US`).
    /// Rule (§8.4): any `zh-*` → Simplified Chinese, everything else → English.
    pub fn resolve(self, os_locale: &str) -> Lang {
        match self {
            LangPref::ZhCn => Lang::ZhCn,
            LangPref::EnUs => Lang::EnUs,
            LangPref::System => Lang::from_locale(os_locale),
        }
    }
}

impl Lang {
    pub fn from_locale(tag: &str) -> Lang {
        let t = tag.trim().to_ascii_lowercase();
        if t == "zh" || t.starts_with("zh-") || t.starts_with("zh_") {
            Lang::ZhCn
        } else {
            Lang::EnUs
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Lang::ZhCn => "zh-CN",
            Lang::EnUs => "en-US",
        }
    }

    #[inline]
    pub fn tr(self, key: Key) -> &'static str {
        key.text(self)
    }

    /// Translate and substitute `{0}`, `{1}`, … placeholders.
    pub fn fmt(self, key: Key, args: &[&str]) -> String {
        let src = key.text(self);
        let mut out = String::with_capacity(src.len() + 16);
        let mut rest = src;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            match after.find('}') {
                Some(end) => match after[..end].parse::<usize>() {
                    Ok(i) if i < args.len() => {
                        out.push_str(args[i]);
                        rest = &after[end + 1..];
                    }
                    _ => {
                        out.push('{');
                        rest = after;
                    }
                },
                None => {
                    out.push('{');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_rule() {
        assert_eq!(Lang::from_locale("zh-CN"), Lang::ZhCn);
        assert_eq!(Lang::from_locale("zh-TW"), Lang::ZhCn);
        assert_eq!(Lang::from_locale("en-GB"), Lang::EnUs);
        assert_eq!(Lang::from_locale("ja-JP"), Lang::EnUs);
    }

    #[test]
    fn formatting() {
        let s = Lang::EnUs.fmt(Key::SwitchPrompt, &["iPhone"]);
        assert!(s.contains("iPhone"));
        assert!(!s.contains("{0}"));
    }

    #[test]
    fn all_keys_non_empty() {
        for k in Key::ALL {
            assert!(!k.text(Lang::ZhCn).is_empty(), "{k:?}");
            assert!(!k.text(Lang::EnUs).is_empty(), "{k:?}");
        }
    }
}

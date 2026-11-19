//! Compiles the FairPlay (playfair) C sources from `third_party/playfair`
//! (fetched by `scripts/fetch-third-party.{sh,ps1}`).
//!
//! When the sources are missing, or when cross-checking for Windows from a
//! non-Windows host without an MSVC-compatible C toolchain, the C build is
//! skipped and `cfg(ism_no_fairplay)` is set: everything still type-checks and
//! FairPlay calls return an error at runtime.

use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ism_no_fairplay)");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let tp = manifest.join("../../third_party");
    let src = tp.join("playfair");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-env-changed=ISM_SKIP_NATIVE");

    if std::env::var_os("ISM_SKIP_NATIVE").is_some() || !native_toolchain_available() {
        println!("cargo:warning=playfair: native C build skipped (no toolchain for target); FairPlay disabled");
        println!("cargo:rustc-cfg=ism_no_fairplay");
        return;
    }
    if !src.join("playfair.c").exists() {
        println!("cargo:warning=playfair: third_party/playfair missing, run scripts/fetch-third-party; FairPlay disabled");
        println!("cargo:rustc-cfg=ism_no_fairplay");
        return;
    }

    let mut b = cc::Build::new();
    b.include(manifest.join("csrc"))
        .include(&tp)
        .include(&src)
        .warnings(false)
        .static_crt(true);
    for f in [
        "playfair.c",
        "omg_hax.c",
        "modified_md5.c",
        "sap_hash.c",
        "hand_garble.c",
        "fairplay_playfair.c",
    ] {
        b.file(src.join(f));
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        b.define("_CRT_SECURE_NO_WARNINGS", None);
    }
    b.compile("playfair");
}

/// Building MSVC objects needs cl.exe / clang-cl and the Windows SDK, which a
/// macOS/Linux host normally does not have (`cargo check --target
/// x86_64-pc-windows-msvc`). Native builds (host == target) are always tried.
fn native_toolchain_available() -> bool {
    let host = std::env::var("HOST").unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    if host == target {
        return true;
    }
    if target.contains("windows-msvc") && !host.contains("windows") {
        return std::env::var_os("CC").is_some()
            || std::env::var_os(format!("CC_{}", target.replace('-', "_"))).is_some();
    }
    true
}

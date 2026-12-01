//! Builds the fdk-aac *decoder* libraries from `third_party/fdk-aac`
//! (fetched by `scripts/fetch-third-party.{sh,ps1}`) as a static library.
//!
//! Skipped (setting `cfg(ism_no_fdk)`) when the sources are missing or when
//! cross-checking for Windows MSVC from a non-Windows host.

use std::path::PathBuf;

const DEC_LIBS: &[&str] = &[
    "libAACdec",
    "libArithCoding",
    "libDRCdec",
    "libFDK",
    "libMpegTPDec",
    "libPCMutils",
    "libSACdec",
    "libSBRdec",
    "libSYS",
];

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ism_no_fdk)");
    println!("cargo:rerun-if-env-changed=ISM_SKIP_NATIVE");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../../third_party/fdk-aac");
    println!("cargo:rerun-if-changed={}", root.display());
    // fdk-aac v3 moved all C++ libraries below cpp/; v2 kept them at the root.
    let source_root = if root.join("cpp/libAACdec/include/aacdecoder_lib.h").exists() {
        root.join("cpp")
    } else {
        root.clone()
    };

    let host = std::env::var("HOST").unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    let cross_msvc = target.contains("windows-msvc")
        && !host.contains("windows")
        && std::env::var_os("CXX").is_none()
        && std::env::var_os(format!("CXX_{}", target.replace('-', "_"))).is_none();

    if std::env::var_os("ISM_SKIP_NATIVE").is_some() || cross_msvc {
        println!("cargo:warning=fdk-aac: native build skipped (no toolchain for target); AAC decoding disabled");
        println!("cargo:rustc-cfg=ism_no_fdk");
        return;
    }
    if !source_root
        .join("libAACdec/include/aacdecoder_lib.h")
        .exists()
    {
        println!("cargo:warning=fdk-aac: third_party/fdk-aac missing, run scripts/fetch-third-party; AAC decoding disabled");
        println!("cargo:rustc-cfg=ism_no_fdk");
        return;
    }

    let mut b = cc::Build::new();
    b.cpp(true).warnings(false).static_crt(true).opt_level(2);
    for lib in DEC_LIBS {
        b.include(source_root.join(lib).join("include"));
        let src = source_root.join(lib).join("src");
        for e in std::fs::read_dir(&src).expect("fdk src dir") {
            let p = e.unwrap().path();
            // arch-specific files under src/arm, src/mips are #included by the generic ones
            if p.extension().and_then(|x| x.to_str()) == Some("cpp") {
                b.file(p);
            }
        }
    }
    if target.contains("msvc") {
        b.flag("/EHsc");
    } else {
        b.flag_if_supported("-fno-exceptions")
            .flag_if_supported("-fno-rtti");
    }
    b.compile("fdk_aac_dec");
}

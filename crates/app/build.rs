//! Embeds the Windows resources (§15.4): VERSIONINFO and the application
//! manifest (asInvoker, Per-Monitor V2 DPI, Windows 10/11, Common Controls v6)
//! and the icons from `assets/` (`icon.ico`, `icon-idle.ico`, `icon-warning.ico`,
//! `icon-error.ico`).
//! On non-Windows hosts without a resource compiler this is a no-op.

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/icon-error.ico");
    println!("cargo:rerun-if-changed=../../assets/icon-idle.ico");
    println!("cargo:rerun-if-changed=../../assets/icon-warning.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let parts: Vec<&str> = version.split('.').collect();
    let comma = format!("{},{},{},0", parts[0], parts[1], parts[2]);
    let macros = [
        format!("ISM_VERSION={version}"),
        format!("ISM_VERSION_NUM={comma}"),
    ];
    let r = embed_resource::compile("res/app.rc", macros.iter());
    if let Err(e) = r.manifest_optional() {
        println!("cargo:warning=windows resources not embedded: {e}");
    }
}

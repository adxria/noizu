//! Embeds the icon, version info and manifest into noizu.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/noizu.ico");
    println!("cargo:rerun-if-changed=assets/noizu.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/noizu.ico")
        .set_manifest_file("assets/noizu.manifest")
        .set("ProductName", "noizu")
        .set("FileDescription", "noizu ノイズ – background noise")
        .set("CompanyName", "adoria")
        .set("LegalCopyright", "© 2026 adoria. MIT licence.")
        .set("OriginalFilename", "noizu.exe");
    if let Err(e) = res.compile() {
        // Don't fail the build over cosmetics, but make it visible.
        println!("cargo:warning=could not embed Windows resources: {e}");
    }
}

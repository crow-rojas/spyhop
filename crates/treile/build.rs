//! Windows version information and icon for treile.exe.
//!
//! SignPath Foundation signs only binaries whose product name is the project's and whose
//! product version is the release's (docs/code-signing-policy.md), and Windows shows these in
//! the file's properties and in SmartScreen prompts. Other targets need nothing.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // assets/icon.ico: the app icon (assets/README.md), relative to this crate.
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/icon.ico");
    res.set("ProductName", "Treile")
        .set("FileDescription", "Treile agent")
        .set("LegalCopyright", "MIT License (see LICENSE)")
        .set("OriginalFilename", "treile.exe")
        .set("InternalName", "treile");
    // FileVersion and ProductVersion default to CARGO_PKG_VERSION, the workspace version.
    if let Err(e) = res.compile() {
        panic!("embedding the Windows version resource failed: {e}");
    }
}

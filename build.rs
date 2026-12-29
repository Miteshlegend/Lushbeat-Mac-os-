//! Puts the Lushbeat icon and version details into the Windows program file. The icon is resource 1,
//! which is also the one the window shows in its title bar and on the taskbar.
fn main() {
    println!("cargo:rerun-if-changed=assets/lushbeat.rc");
    println!("cargo:rerun-if-changed=assets/lushbeat.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/lushbeat.rc", embed_resource::NONE).manifest_optional().expect("icon resource");
    }
}

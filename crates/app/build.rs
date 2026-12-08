fn main() {
    embed_icon();
}

/// Puts the chatcli icon in the Windows exe (resource 1), so Explorer, the taskbar and
/// Alt+Tab show it. Other systems build without a resource.
#[cfg(windows)]
fn embed_icon() {
    println!("cargo:rerun-if-changed=icon.rc");
    println!("cargo:rerun-if-changed=../../assets/icon/chatcli.ico");
    embed_resource::compile("icon.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

#[cfg(not(windows))]
fn embed_icon() {}

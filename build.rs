fn main() {
    println!("cargo:rerun-if-changed=packaging/windows.rc");
    println!("cargo:rerun-if-changed=packaging/icons/copilot-proxy.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for(
            "packaging/windows.rc",
            ["copilot-proxy-rs"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("could not embed Windows app icon");
    }
}

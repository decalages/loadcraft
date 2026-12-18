/// Icon of the Windows program. GPUI uses resource number 1 for its windows.
fn main() {
    println!("cargo:rerun-if-changed=loadcraft.rc");
    println!("cargo:rerun-if-changed=icon/loadcraft.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("loadcraft.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}

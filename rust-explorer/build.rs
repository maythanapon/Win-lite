fn main() {
    println!("cargo:rerun-if-changed=resources.rc");
    println!("cargo:rerun-if-changed=../assets/my-explorer.manifest");
    println!("cargo:rerun-if-changed=assets/rust-explorer.ico");

    embed_resource::compile("resources.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile resources.rc");
}

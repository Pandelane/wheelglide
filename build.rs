fn main() {
    println!("cargo:rerun-if-changed=wheelglide.rc");
    println!("cargo:rerun-if-changed=assets/wheelglide.ico");
    embed_resource::compile("wheelglide.rc", embed_resource::NONE)
        .manifest_required()
        .expect("compile WheelGlide icon resource");
}

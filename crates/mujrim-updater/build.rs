include!("../../build/windows_manifest.rs");

fn main() {
    embed_as_invoker();
    // Cargo tells the target to build scripts only.
    let target = std::env::var("TARGET").expect("Cargo names the target");
    println!("cargo:rustc-env=MUJRIM_TARGET={target}");
}

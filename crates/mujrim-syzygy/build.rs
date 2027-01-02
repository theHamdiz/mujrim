//! Compiles Fathom, which reads the files of the tables.

use std::path::Path;

fn main() {
    let fathom = Path::new("fathom");
    let mut build = cc::Build::new();
    build
        .file(fathom.join("tbprobe.c"))
        .define("TB_NO_HELPER_API", None)
        // Atomic numbers came with C11, and with MSVC they are behind a switch.
        .std("c11")
        .flag_if_supported("/experimental:c11atomics")
        .flag_if_supported("-Wno-deprecated-declarations")
        .flag_if_supported("-Wno-sign-compare")
        .flag_if_supported("-Wno-macro-redefined")
        .opt_level(3);
    build.compile("fathom");
    println!("cargo:rerun-if-changed=fathom");
}

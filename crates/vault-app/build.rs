fn main() {
    println!("cargo:rerun-if-changed=src/updater_macos.m");
    println!("cargo:rerun-if-changed=src/input_source_macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/updater_macos.m")
            .file("src/input_source_macos.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("vault_native");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Carbon");
    }
}

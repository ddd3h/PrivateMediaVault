fn main() {
    println!("cargo:rerun-if-changed=src/updater_macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/updater_macos.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("vault_updater");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}

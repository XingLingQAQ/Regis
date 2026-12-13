fn main() {
    println!("cargo:rustc-check-cfg=cfg(regis_compact_shim)");
    // Select the entry point and linker policy together. A diagnostic build
    // with assertions may use the standard runtime, even in release mode.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("PROFILE").as_deref() == Ok("release")
        && std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_none()
        && !cfg!(debug_assertions)
    {
        println!("cargo:rustc-cfg=regis_compact_shim");
        println!("cargo:rustc-link-arg-bin=regis-com=/ENTRY:mainCRTStartup");
        println!("cargo:rustc-link-arg-bin=regis-com=/SUBSYSTEM:CONSOLE");
        println!("cargo:rustc-link-arg-bin=regis-com=/NODEFAULTLIB");
    }
}

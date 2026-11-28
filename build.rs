fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Keep the Windows CLI's native stack reserve in line with the Unix
    // hosts used for the language's bounded recursive compilation passes.
    // PE reserves address space here, not eight MiB of committed memory.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => println!("cargo:rustc-link-arg-bin=flux=/STACK:8388608"),
        Ok("gnu") => println!("cargo:rustc-link-arg-bin=flux=-Wl,--stack,8388608"),
        _ => {}
    }
}

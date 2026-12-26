//! Select the FCMA implementation only when the compiler provides its intrinsics.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(wavegraph_fcma)");
    println!("cargo::rustc-check-cfg=cfg(kani)");

    // The feature requests this backend. Rust 1.102 provides the intrinsics,
    // and the planner still has to establish CPU support before using them.
    #[cfg(feature = "fcma")]
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64")
        && autocfg::new().probe_rustc_version(1, 102)
    {
        println!("cargo::rustc-cfg=wavegraph_fcma");
    }
}

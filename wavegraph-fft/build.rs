//! Select the SIMD backends that the compiler and target can build.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(wavegraph_avx)");
    println!("cargo::rustc-check-cfg=cfg(wavegraph_sse)");
    println!("cargo::rustc-check-cfg=cfg(wavegraph_fcma)");
    println!("cargo::rustc-check-cfg=cfg(kani)");

    // The soft-float ABI on x86_64-unknown-none forbids even defining
    // functions that enable SSE. Both backends need baseline SSE. The
    // planner checks the stronger instruction requirements separately.
    #[cfg(any(feature = "avx", feature = "sse"))]
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
        && std::env::var("CARGO_CFG_TARGET_FEATURE")
            .is_ok_and(|features| features.split(',').any(|feature| feature == "sse"))
    {
        #[cfg(feature = "avx")]
        println!("cargo::rustc-cfg=wavegraph_avx");
        #[cfg(feature = "sse")]
        println!("cargo::rustc-cfg=wavegraph_sse");
    }

    // The feature requests this backend. Rust 1.102 provides the intrinsics,
    // and the planner still has to establish CPU support before using them.
    #[cfg(feature = "fcma")]
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64")
        && autocfg::new().probe_rustc_version(1, 102)
    {
        println!("cargo::rustc-cfg=wavegraph_fcma");
    }
}

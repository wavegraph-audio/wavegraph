//! Inspect the assembly for a four-point SSE butterfly on `f32` input.
//!
//! Mark the function of interest with `#[inline(never)]` so you can find its
//! body in the assembly. Keep any required target feature on the function,
//! such as `#[target_feature(enable = "sse4.1")]`.
//!
//! ```sh
//! cargo rustc -p wavegraph-fft --release --features sse --example asmtest -- --emit=asm
//! ```
//!
//! Search for the function in `target/release/examples/asmtest-*.s`.

use wavegraph_fft::FftPlannerSse;
use wavegraph_fft::num_complex::Complex32;

fn main() {
    let mut planner =
        FftPlannerSse::new().expect("this example requires the SSE backend and SSE4.1");
    let fft = planner
        .plan_fft_forward(4)
        .expect("valid transform dimensions");

    let mut buffer = vec![Complex32::new(0.0, 0.0); 100];
    fft.process(&mut buffer)
        .expect("valid transform dimensions");
}

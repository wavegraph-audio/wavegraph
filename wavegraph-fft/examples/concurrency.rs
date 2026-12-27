//! Show how to use an `FFT` object from multiple threads

extern crate alloc;

use alloc::sync::Arc;
use std::thread;

use wavegraph_fft::FftPlanner;
use wavegraph_fft::num_complex::Complex32;

fn main() {
    // Verify that the planner is sync + send
    fn test_sync<T: Sync + Send>(val: T) -> T {
        val
    }
    let mut planner = test_sync(FftPlanner::new());
    let fft = planner
        .plan_fft_forward(100)
        .expect("valid transform dimensions");

    let threads: Vec<thread::JoinHandle<_>> = (0..2)
        .map(|_| {
            let fft_copy = Arc::clone(&fft);
            thread::spawn(move || {
                let mut buffer = vec![Complex32::new(0.0, 0.0); 100];
                fft_copy
                    .process(&mut buffer)
                    .expect("valid transform dimensions");
            })
        })
        .collect();

    for thread in threads {
        thread.join().expect("the FFT worker panicked");
    }
}

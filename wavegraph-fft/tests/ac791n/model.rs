//! Independent Fourier sums for the raw AC791N integer interface.
//! This checks frame scaling and layout. It rounds once on output and
//! does not model fixed-point rounding inside individual radix stages.

use core::f64::consts::TAU;
use wavegraph_fft::{ac791n::Engine, num_complex::Complex64};

#[derive(Clone, Copy, Debug)]
pub(super) struct Config {
    pub(super) n: usize,
    pub(super) real: bool,
    pub(super) inverse: bool,
}

impl wavegraph_fft::ac791n::Configuration for Config {
    fn points(&self) -> usize {
        self.n
    }
    fn is_real(&self) -> bool {
        self.real
    }
    fn is_inverse(&self) -> bool {
        self.inverse
    }
}

impl Config {
    pub(super) const SHARED: &[usize] = &[
        20, 30, 40, 60, 64, 80, 120, 128, 160, 240, 256, 320, 480, 512, 960, 1024, 2048,
    ];

    // The complex table includes three sizes absent from the real table.
    pub(super) fn complex(n: usize, inverse: bool) -> Option<Self> {
        (!(n == 10 && inverse) && (matches!(n, 10 | 15 | 32) || Self::SHARED.contains(&n)))
            .then_some(Self {
                n,
                real: false,
                inverse,
            })
    }
}

#[derive(Debug)]
pub(super) struct Mock {
    pub words: Vec<i32>,
    pub calls: usize,
    pub fail: bool,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            words: vec![0; 4096],
            calls: 0,
            fail: false,
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "the rounded value fits in 29 signed bits"
)]
fn quantize(x: f64) -> i32 {
    let y = x.round();
    let limit = f64::from(1 << 28);
    assert!((-limit..limit).contains(&y), "29-bit overflow at {y}");
    y as i32
}

impl Engine<Config> for Mock {
    type Error = ();

    fn words(&mut self) -> Result<&mut [i32], ()> {
        Ok(&mut self.words)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "N <= 2048 bounds all indices and products. The Fourier sums use f64."
    )]
    fn run(&mut self, Config { n, real, inverse }: Config) -> Result<(), ()> {
        self.calls += 1;
        if self.fail {
            return Err(());
        }

        // Check the integer inputs actually submitted. An ideal DFT
        // with signed 29-bit outputs misses the earlier discontinuity
        // seen in a 960-point real forward transform on the FM-1.
        if !inverse {
            let lanes = if real { n } else { 2 * n };
            let total: u64 = self.words[..lanes]
                .iter()
                .map(|x| u64::from(x.unsigned_abs()))
                .sum();
            assert!(total < 1 << 27, "N={n} absolute input sum {total}");
        }

        // Imaginary DC and Nyquist would alter the opposite endpoints
        // on silicon. The caller must zero them before submission.
        if real && inverse {
            assert_eq!((self.words[1], self.words[n + 1]), (0, 0));
        }

        // Copy the complete input before writing in place. Real synthesis
        // reconstructs the omitted bins by X[N-k] = conj(X[k]).
        let read = |i| f64::from(self.words[i]);
        let input: Vec<_> = (0..n)
            .map(|j| {
                if real && !inverse {
                    Complex64::new(read(j), 0.0)
                } else if real && j > n / 2 {
                    let i = 2 * (n - j);
                    Complex64::new(read(i), -read(i + 1))
                } else {
                    Complex64::new(read(2 * j), read(2 * j + 1))
                }
            })
            .collect();

        // For a direct DFT the coefficient at (j, k) is root[j*k mod N].
        // Only the raw inverse divides the sum, by 2^floor(log2 N).
        let len = u16::try_from(n).map_err(|_| ())?;
        let step = if inverse { TAU } else { -TAU } / f64::from(len);
        let roots: Vec<_> = (0..len)
            .map(|k| Complex64::from_polar(1.0, step * f64::from(k)))
            .collect();
        let divisor = if inverse {
            f64::from(1 << n.ilog2())
        } else {
            1.0
        };

        // Only real analysis emits a half spectrum. Real synthesis
        // returns one word per sample, all other modes return pairs.
        let count = if real && !inverse { n / 2 + 1 } else { n };
        for k in 0..count {
            let mut sum = Complex64::default();
            for (j, x) in input.iter().enumerate() {
                sum += x * roots[(j * k) % n];
            }
            if real && inverse {
                self.words[k] = quantize(sum.re / divisor);
            } else {
                self.words[2 * k] = quantize(sum.re / divisor);
                self.words[2 * k + 1] = quantize(sum.im / divisor);
            }
        }
        Ok(())
    }
}

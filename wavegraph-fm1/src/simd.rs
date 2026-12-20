//! Block kernels shared by the graph bytecode, sidechain mixer and stereo returns.

use wavegraph_core::sample::I24;
use wavegraph_dsp::dsp::{Dsp, Software};
use wavegraph_supersaw::{Supersaw, Tuning};

#[cfg(all(
    target_os = "none",
    any(feature = "qualified-usb", feature = "pi32v2-simd")
))]
pub(super) fn measured_revision() -> bool {
    fm1::identity::chip_id() == Some(0x0000_6f01)
}

#[cfg(all(target_os = "none", feature = "pi32v2-simd"))]
mod native;

struct Operations {
    mix: fn(&[I24], &[I24], &mut [I24]),
    gain: fn(&[I24], u8, &mut [I24]),
    add_side: fn(&mut [[i32; 2]], &[I24], u8),
    supersaw: for<'a> fn(&'a Tuning) -> Supersaw<'a>,
}

static PORTABLE: Operations = Operations {
    mix: mix_q23,
    gain: |input, level, out| Software.gain(input, level, out),
    add_side,
    supersaw: |tuning| Supersaw::new(tuning),
};

/// An immutable dispatch table shared by all audio nodes for one boot.
#[derive(Clone, Copy)]
pub(super) struct Kernels(&'static Operations);

impl Kernels {
    pub(super) fn detect() -> Self {
        // The web emulator has no matching chip ID. QEMU models that ID but
        // jumps straight into the app without loading m-bootloader.
        #[cfg(all(target_os = "none", feature = "pi32v2-simd"))]
        if measured_revision()
            && fm1::identity::bootloader().is_some_and(|id| id.board == fm1::identity::FM1_BOARD)
        {
            return Self(&native::PAIRED);
        }
        Self(&PORTABLE)
    }

    pub(super) fn supersaw(self, tuning: &Tuning) -> Supersaw<'_> {
        (self.0.supersaw)(tuning)
    }

    /// Add a Q23 side signal to the left return and subtract it from the right.
    /// Restore the requested headroom before saturating each lane to i32.
    pub(super) fn add_side<const HEADROOM: u8>(self, wet: &mut [[i32; 2]], side: &[I24]) {
        const { assert!(HEADROOM <= 7) };
        (self.0.add_side)(wet, side, HEADROOM);
    }
}

impl Dsp<I24> for Kernels {
    fn mix(&mut self, a: &[I24], b: &[I24], out: &mut [I24]) {
        (self.0.mix)(a, b, out);
    }

    fn gain(&mut self, input: &[I24], level: u8, out: &mut [I24]) {
        (self.0.gain)(input, level, out);
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Two Q23 samples fit in i32."
)]
fn mix_q23(a: &[I24], b: &[I24], out: &mut [I24]) {
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out = I24::new_unchecked((a.inner() + b.inner()).clamp(-(1 << 23), (1 << 23) - 1));
    }
}

fn add_side(wet: &mut [[i32; 2]], side: &[I24], headroom: u8) {
    for (frame, sample) in wet.iter_mut().zip(side) {
        let difference = sample.inner() << headroom;
        frame[0] = frame[0].saturating_add(difference);
        frame[1] = frame[1].saturating_sub(difference);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_mix_and_gain_match_bytecode_at_rails_and_on_short_inputs() {
        let src = [-8_388_608, -1, 0, 1, 8_388_607].map(I24::new_unchecked);
        let mut kernels = Kernels::detect();
        for &a in &src {
            for &b in &src {
                let left = [a; 17];
                let right = [b; 16];
                for len in 0..=17 {
                    let mut expected = [a; 19];
                    let mut actual = expected;
                    Software.mix(&left[..len], &right, &mut expected[1..]);
                    kernels.mix(&left[..len], &right, &mut actual[1..]);
                    assert_eq!(actual, expected);
                    for gain in [0, 1, 63, 64, 65, 128, 255] {
                        Software.gain(&left[..len], gain, &mut expected[1..]);
                        kernels.gain(&left[..len], gain, &mut actual[1..]);
                        assert_eq!(actual, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn stereo_side_clips_independently_and_leaves_the_tail() {
        let mut frames = [[i32::MAX - 1, i32::MIN + 1], [100, -100], [1, 2]];
        Kernels::detect().add_side::<3>(
            &mut frames,
            &[I24::new_unchecked(1), I24::new_unchecked(-7)],
        );
        assert_eq!(frames, [[i32::MAX, i32::MIN], [44, -44], [1, 2]]);
    }
}

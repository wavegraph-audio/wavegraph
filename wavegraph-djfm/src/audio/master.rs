//! Ramp K1 drive into the shared limiter and meter each accepted block.

use super::{I24, OUTPUT_FRAMES, OutputBlock, RATE};
use crate::controls::MAX_DRIVE_DB;
use wavegraph_fx::Limiter;

/// Amplitude ratios 10^(dB / 20) for the thirteen K1 positions. Reuse
/// the same scale for the reduction meter without logs on the audio core.
const DRIVE: [f32; MAX_DRIVE_DB as usize + 1] = [
    1.0, 1.1220185, 1.2589254, 1.4125376, 1.5848932, 1.7782794, 1.9952623, 2.2387211, 2.5118864,
    2.818383, 3.1622777, 3.5481339, 3.9810717,
];

pub(super) struct MasterDrive {
    drive: f32,
    limiter: Limiter,
}

#[allow(
    clippy::cast_precision_loss,
    reason = "The block length, frame indices, and signed Q23 inputs are exact in f32."
)]
impl MasterDrive {
    pub(super) fn new() -> Self {
        Self {
            drive: 1.0,
            limiter: Limiter::new(RATE).expect("positive DAC rate"),
        }
    }

    /// Process in place. Report peak reduction in whole dB while enabled.
    /// Keep this loop in flash rather than expanding the SRAM worker entry.
    #[inline(never)]
    pub(super) fn process(&mut self, pcm: &mut OutputBlock, db: u8) -> u8 {
        let target = DRIVE[usize::from(db.min(MAX_DRIVE_DB))];
        let start = self.drive;
        if target == 1.0 && start == 1.0 {
            return 0;
        }

        // One block spans 2.9 ms at 44,118 Hz. Interpolate the input
        // drive on edits. For bypass, crossfade the limited output to
        // dry instead. Reducing the input alone would leave the 80 ms
        // release audible until a sudden jump back to unity.
        let drive_step = if db == 0 { 0.0 } else { target - start };
        let mut min_gain = 1.0_f32;
        for (i, frame) in pcm.iter_mut().enumerate() {
            let t = (i + 1) as f32 / OUTPUT_FRAMES as f32;
            let dry = frame.map(|x| x as f32);
            let drive = start + t * drive_step;
            let wet = self.limiter.process_stereo(dry.map(|x| x * drive));
            let output = if db == 0 {
                core::array::from_fn(|ch| dry[ch] + (1.0 - t) * (wet[ch] - dry[ch]))
            } else {
                wet
            };
            *frame = output.map(|x| I24::from_pcm_f32(x).inner());
            min_gain = min_gain.min(self.limiter.gain());
        }
        self.drive = target;
        if db == 0 {
            self.limiter.reset();
            return 0;
        }

        // Peak reduction is -20 log10(min_gain). Round up at n - 0.5 dB
        // by comparing 10^(0.5/20) / min_gain to each whole-dB ratio.
        let rounded = 1.059_253_7 / min_gain;
        (1..=MAX_DRIVE_DB)
            .rev()
            .find(|&n| rounded >= DRIVE[usize::from(n)])
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_bit_exact_and_drive_ramps_in_and_out() {
        let mut limiter = MasterDrive::new();
        let dry = [[I24::MIN.inner(), I24::MAX.inner()]; OUTPUT_FRAMES];
        let mut block = dry;
        assert_eq!(limiter.process(&mut block, 0), 0);
        assert_eq!(block, dry);

        let quiet = [[1_000_000, -500_000]; OUTPUT_FRAMES];
        block = quiet;
        assert_eq!(limiter.process(&mut block, 6), 0);
        assert!((1_000_001..1_010_000).contains(&block[0][0]));
        assert!(block.windows(2).all(|w| w[0][0] < w[1][0]));
        block = quiet;
        assert_eq!(limiter.process(&mut block, 6), 0);
        assert_eq!(block, [[1_995_262, -997_631]; OUTPUT_FRAMES]);
        block = quiet;
        assert_eq!(limiter.process(&mut block, 0), 0);
        assert!(block.windows(2).all(|w| w[0][0] > w[1][0]));
        block = dry;
        assert_eq!(limiter.process(&mut block, 0), 0);
        assert_eq!(block, dry);
    }

    #[test]
    fn either_peak_limits_both_channels_immediately_then_releases_across_blocks() {
        for side in 0..2 {
            let mut limiter = MasterDrive::new();
            let mut block = [[0; 2]; OUTPUT_FRAMES];
            assert_eq!(limiter.process(&mut block, 12), 0);
            let mut peak = [1 << 21; 2];
            peak[side] = I24::MIN.inner();
            let probe = [500_000, -250_000];
            block.fill(probe);
            block[0] = peak;
            assert_eq!(limiter.process(&mut block, 12), 12);
            assert_eq!(block[0], peak);
            assert!((500_000..501_000).contains(&block[1][0]));
            let mut previous = block[OUTPUT_FRAMES - 1][0];
            for _ in 0..27 {
                block.fill(probe);
                limiter.process(&mut block, 12);
                assert!(block[0][0] >= previous);
                previous = block[OUTPUT_FRAMES - 1][0];
            }
            // 28 blocks span 81 ms. After one time constant a constant
            // probe has recovered about 63% of the 12 dB gain step
            // measured in linear amplitude.
            assert!((1_430_000..1_470_000).contains(&previous));
            assert!(block.iter().all(|[l, r]| (l + 2 * r).abs() <= 1));
        }
    }

    #[test]
    fn bypass_under_reduction_reaches_dry_without_a_jump_or_a_stale_envelope() {
        let mut master = MasterDrive::new();
        let mut hot = [[I24::MIN.inner(), 0]; OUTPUT_FRAMES];
        assert_eq!(master.process(&mut hot, 12), 12);
        let probe = [1_000_000, -250_000];
        let mut block = [probe; OUTPUT_FRAMES];
        assert_eq!(master.process(&mut block, 0), 0);
        assert_eq!(block.last(), Some(&probe));
        // A reset on the last frame alone would put the preceding
        // sample near 0.27 times dry after only 2.9 ms of release.
        assert!(block.iter().all(|p| p[0].abs_diff(probe[0]) < 30_000));
        assert_eq!(master.limiter.gain(), 1.0);
        block.fill(probe);
        assert_eq!(master.process(&mut block, 12), 0);
        assert!(block[OUTPUT_FRAMES - 1][0] > 3_980_000);
    }

    #[test]
    fn peak_reduction_tracks_drive_at_both_rails_and_never_leaks_into_bypass() {
        let mut limiter = MasterDrive::new();
        let hot = [[I24::MAX.inner(), I24::MIN.inner()]; OUTPUT_FRAMES];
        for drive in 1..=MAX_DRIVE_DB {
            let mut block = hot;
            assert_eq!(limiter.process(&mut block, drive), drive);
            // Multiplying by the linked gain can round just inside
            // full scale. Q23 truncation then costs one code at most.
            for [l, r] in block {
                assert!((I24::MAX.inner() - 1..=I24::MAX.inner()).contains(&l));
                assert!((I24::MIN.inner()..=I24::MIN.inner() + 1).contains(&r));
            }
        }
        let mut block = [[0; 2]; OUTPUT_FRAMES];
        limiter.process(&mut block, 0);
        block.fill([-123_456, 654_321]);
        assert_eq!(limiter.process(&mut block, 0), 0);
        assert_eq!(block, [[-123_456, 654_321]; OUTPUT_FRAMES]);
    }
}

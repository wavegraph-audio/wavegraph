//! Per-stream state and the scratch shared between sequential transforms.
use super::WINDOW as N;
use crate::{Complex32, Libm, PackedRealFft, PhaseMath, Rates, Stage, Stereo, TransformError};
use wavegraph_fft::{PackedRealPlan, RealFft, TwiddleTable};

#[path = "phase.rs"]
mod phase;
use phase::Phases;
pub use phase::Workspace;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Output frames per analysis. Quarter-window hops overlap by 75% at unity.
pub const HOP: usize = N / 4;
const HALF: usize = N / 2;
/// Independent bins in the half spectrum, including DC and Nyquist.
pub const BINS: usize = HALF + 1;

/// Frames of input history before the integer source cursor.
///
/// With tempo T and pitch P, mapping an onset in either direction moves
/// it by about N * max(|T/P - 1|, |P/T - 1|). Reserve 5/16 of a window
/// for that displacement and the FIR guard. Clamp extreme onset offsets
/// to the available margin, including the four-frame search tolerance.
pub const MARGIN: usize = 5 * N / 16;
/// Length of the input slice, including the margins on both ends.
pub const INPUT_FRAMES: usize = N + 2 * MARGIN;

const PAD: usize = 32;
// At the extreme rates the resampler step lies between 58,360 and
// 80,070 Q16 ticks. Floor the shortest hop and round the longest up,
// allowing any initial sub-sample phase.
const MAX_HOP: usize = (HOP * 80_070).div_ceil(65_536);
const _: () = {
    let min_hop = HOP * 58_360 / 65_536;
    assert!(MAX_HOP + 2 * PAD < 2 * min_hop && 5 * min_hop >= N);
};

/// A borrowed analysis window centered on a known transport position.
///
/// The cursor lies at `pcm[MARGIN]` plus `fraction / 65536` frames.
/// Supply real contiguous samples, padding only beyond track boundaries.
/// Advance the cursor by `HOP * rates.source_step()` Q16 ticks per call.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// Stereo frames in chronological order.
    pub pcm: &'a [Stereo; INPUT_FRAMES],
    /// Absolute source frame at the integer part of the cursor.
    pub frame: u32,
    /// Fractional part of the source cursor in Q16.
    pub fraction: u16,
    /// Independent transport and musical pitch for this hop.
    pub rates: Rates,
}

/// Portable, in-place real FFT with compile-time roots. One plan can
/// serve both channels and any number of sequential streams.
#[derive(Debug)]
pub struct Software(PackedRealPlan<'static, f32>);

impl Default for Software {
    fn default() -> Self {
        static ROOTS: TwiddleTable<f32, HALF> = TwiddleTable::<f32, HALF>::new();
        let plan = RealFft::from_table(N, &ROOTS).expect("fixed radix-2 table");
        Self(PackedRealPlan::new(plan, &mut []).expect("radix-2 needs no scratch"))
    }
}

impl Software {
    /// Construct a radix-2 plan without allocating or computing roots.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl PackedRealFft for Software {
    type Error = TransformError;

    fn bins_len(&self) -> usize {
        self.0.bins_len()
    }

    fn forward_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Self::Error> {
        self.0.forward_packed(bins)
    }

    fn inverse_packed(&mut self, bins: &mut [Complex32]) -> Result<(), Self::Error> {
        self.0.inverse_packed(bins)
    }
}

/// Phase history, overlap, and resampling cursor for one stereo stream.
///
/// After a reset, four hops build up the Hann overlap. The fifth and
/// subsequent calls to [`Self::process`] produce [`HOP`] frames each.
/// Read them before the next call, either in one block or in parts.
pub struct PhaseVocoder {
    phases: Phases,
    scan: phase::Scan,
    // The inverse produces a window at the source rate. Keep the
    // unfinished contributions in float until the last overlap.
    tail: [[f32; 2]; N],
    frame: u32,
    start: i32,
    hops: [usize; 4],
    warm: u8,
    // Fraction of a synthesis frame carried between hops in Q16.
    residue: u16,
    remaining: usize,
    step: i32,
}

impl core::fmt::Debug for PhaseVocoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PhaseVocoder")
            .field("frame", &self.frame)
            .field("warm", &self.warm)
            .finish_non_exhaustive()
    }
}

impl Default for PhaseVocoder {
    fn default() -> Self {
        Self::new()
    }
}

impl PhaseVocoder {
    /// Create an empty stream, suitable for static storage.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            phases: Phases::new(),
            scan: phase::Scan::EMPTY,
            tail: [[0.; 2]; N],
            frame: 0,
            start: 0,
            hops: [0; 4],
            warm: 0,
            residue: 0,
            remaining: 0,
            step: 0,
        }
    }

    /// Discard pending output, phase history, and overlap on a seek,
    /// track change, or break in the sample stream.
    pub fn reset(&mut self) {
        // The next analysis overwrites every old bin and tail sample.
        self.warm = 0;
        self.remaining = 0;
        self.scan = phase::Scan::EMPTY;
        self.residue = 0;
        self.hops = [0; 4];
    }

    /// Whether the last processed hop completed the initial overlap.
    #[must_use]
    pub const fn ready(&self) -> bool {
        self.warm >= 5
    }

    /// True during the first audible hop, for fading in the processed signal.
    #[must_use]
    pub const fn first_output(&self) -> bool {
        self.warm == 5
    }

    /// Process the next window. Returns false while priming. Each call
    /// replaces any unread output, even when the transform fails.
    ///
    /// # Errors
    /// The FFT must accept exactly [`BINS`] slots. If either channel fails,
    /// the stream resets and returns the original transform error.
    pub fn process<F: PackedRealFft + ?Sized>(
        &mut self,
        work: &mut Workspace,
        fft: &mut F,
        input: Input<'_>,
    ) -> Result<bool, F::Error> {
        self.process_with(work, fft, input, |_| {})
    }

    /// Like [`Self::process`], with a callback after each completed stage.
    /// This lets embedded hosts measure CPU time without a timer dependency.
    ///
    /// # Errors
    /// A failed transform resets the stream and returns the FFT's error.
    pub fn process_with<F: PackedRealFft + ?Sized>(
        &mut self,
        work: &mut Workspace,
        fft: &mut F,
        input: Input<'_>,
        completed: impl FnMut(Stage),
    ) -> Result<bool, F::Error> {
        self.process_with_math::<Libm, _>(work, fft, input, completed)
    }

    /// Select [`PhaseMath`] independently of the transform. For example,
    /// `process_with_math::<M, _>` uses the scalar operations of `M` with
    /// any software or device plan that accepts [`BINS`] complex slots.
    /// Use `|_| {}` when no stage timings are needed.
    ///
    /// # Errors
    /// A failed transform resets the stream and returns the FFT's error.
    pub fn process_with_math<M: PhaseMath, F: PackedRealFft + ?Sized>(
        &mut self,
        work: &mut Workspace,
        fft: &mut F,
        input: Input<'_>,
        mut completed: impl FnMut(Stage),
    ) -> Result<bool, F::Error> {
        self.remaining = 0;
        let (at, advance, attack) = self.align(&input);
        let src = &input.pcm[at..at + N];
        if let Err(error) = work.forward(src, fft) {
            self.reset();
            return Err(error);
        }
        completed(Stage::Analysis);
        let last = self.hops[0];
        self.phases.lock::<M>(work, advance, last, attack);
        completed(Stage::Rotation);
        if let Err(error) = work.inverse(fft) {
            self.reset();
            return Err(error);
        }
        completed(Stage::Inverse);
        self.synthesize(work, last);
        completed(Stage::Synthesis);
        self.warm = (self.warm + 1).min(6);
        if self.ready() {
            self.remaining = HOP;
        }
        Ok(self.ready())
    }

    fn align(&mut self, input: &Input<'_>) -> (usize, Option<i16>, phase::Edge) {
        let source = input.rates.source;
        self.step = input.rates.step;
        let (mut offset, mut attack) = self.scan.align(input, source, self.step, self.residue);

        // Subtract absolute positions in i64 before narrowing the local
        // advance. A discontinuity cannot contribute an overlap or a
        // phase observation, so repeat the scan with a fresh history.
        let delta = i64::from(input.frame) - i64::from(self.frame) + i64::from(offset - self.start);
        let advance = i16::try_from(delta)
            .ok()
            .filter(|&n| self.warm != 0 && n > 0 && usize::from(n.unsigned_abs()) < HALF);
        if self.warm != 0 && advance.is_none() {
            self.reset();
            (offset, attack) = self.scan.align(input, source, self.step, 0);
        }
        self.start = offset;
        self.frame = input.frame;
        let at = MARGIN
            .checked_add_signed(isize::try_from(offset).expect("window offset"))
            .expect("bounded window");
        (at, advance, attack)
    }

    fn synthesize(&mut self, work: &Workspace, last: usize) {
        // At sample i the prior overlap lives at i + last. Reading
        // strictly ahead of the write cursor lets one array hold both
        // generations. A zero hop means the prior generation is stale.
        for i in 0..N {
            let earlier = if last != 0 && i + last < N {
                self.tail[i + last]
            } else {
                [0.; 2]
            };
            let [l, r] = work.time(i);
            // The unnormalized inverse contributes N, so divide by N
            // along with the synthesis Hann before summing the windows.
            let weight = Workspace::hann(i) * (1.0 / phase::small(N));
            self.tail[i] = [earlier[0] + l * weight, earlier[1] + r * weight];
        }

        // At 48 kHz or a nonzero transposition the hop changes, so
        // the sum of squared Hann weights is no longer exactly 3/2.
        // The shortest possible hop exceeds N/5. At most
        // four earlier contributions can meet the current window.
        let end = i32::from(self.residue) + self.step * i32::try_from(HOP).expect("hop");
        let next = usize::try_from(end >> 16).expect("positive hop");
        if self.warm >= 4 {
            // The last center is strictly before the next hop plus
            // the left pad. Include the FIR's 32 right taps as well.
            // For quarter-window hops, summing four squared Hann
            // windows cancels the cosines at the first two harmonics,
            // leaving 4 * (1/4 + 1/8) = 3/2 in the complete overlap.
            let quarter = self.hops == [HOP; 4];
            for i in 0..next + 2 * PAD + 1 {
                let gain = if quarter && i < HOP {
                    2. / 3.
                } else {
                    let w = Workspace::hann(i);
                    let mut sum = w * w;
                    let mut j = i;
                    for &hop in &self.hops {
                        j += hop;
                        if j >= N {
                            break;
                        }
                        let w = Workspace::hann(j);
                        sum += w * w;
                    }
                    1.0 / sum
                };
                // Each finished PCM16 pair occupies half a float pair.
                // After reading i, write only into float index i/2.
                // MAX_HOP + 2*PAD + 1 <= 2*min_hop guarantees that
                // every overwritten pair precedes the next hop's
                // first read, even across a pitch change.
                let [l, r] = self.tail[i];
                let pair = [quantize(l * gain), quantize(r * gain)];
                bytemuck::cast_slice_mut::<_, Stereo>(&mut self.tail)[i] = pair;
            }
        }
        // Keep 32 samples of history for the FIR. Its last right-hand
        // taps use the partial sum before the next near-zero Hann onset.
        self.residue = u16::try_from(end & 65535).expect("Q16 residue");
        let [a, b, c, _] = self.hops;
        self.hops = [next, a, b, c];
    }

    /// Write up to one hop of stereo PCM16 through the portable FIR.
    /// Returns the number written. While priming or after the last
    /// frame of a hop, returns zero and leaves the destination alone.
    pub fn render(&mut self, out: &mut [Stereo]) -> usize {
        let step = self.step;
        self.render_with(out, |dst, window, fraction| {
            *dst = crate::fir::interpolate_at_step(window, fraction, step);
        })
    }

    /// Render with a caller-supplied fractional-delay filter or output
    /// format. Each call to `write` gets one destination frame and the
    /// 64 chronological frames surrounding position 31 + fraction/65536.
    /// Returns the number written, leaving any unused suffix untouched.
    pub fn render_with<T>(
        &mut self,
        out: &mut [T],
        mut write: impl FnMut(&mut T, &[Stereo; 64], u16),
    ) -> usize {
        let take = self.remaining.min(out.len());
        if take != 0 {
            self.write_frames(&mut out[..take], &mut write);
        }
        take
    }

    fn write_frames<T>(
        &mut self,
        out: &mut [T],
        write: &mut impl FnMut(&mut T, &[Stereo; 64], u16),
    ) {
        // Count back from the known end phase. This keeps partial reads
        // exact without a division in the audio callback. Only the
        // prefix converted to PCM16 by synthesize may be played.
        let hop = self.hops[0];
        let end = (i32::try_from(PAD + hop).expect("bounded hop") << 16) + i32::from(self.residue);
        let mut phase = end - i32::try_from(self.remaining).expect("one hop") * self.step;
        let pcm = &bytemuck::cast_slice::<_, Stereo>(&self.tail)[..hop + 2 * PAD + 1];
        for sample in &mut *out {
            let at = usize::try_from(phase >> 16).expect("positive phase") - 31;
            let window = pcm[at..].first_chunk().expect("output guards");
            let fraction = u16::try_from(phase & 65535).expect("fraction");
            write(sample, window, fraction);
            phase += self.step;
        }
        self.remaining -= out.len();
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Hann-normalized PCM16 saturates at either rail."
)]
fn quantize(x: f32) -> i16 {
    x as i16
}

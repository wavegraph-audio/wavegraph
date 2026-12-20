//! Two opposing fractional taps on the same band-limited mono input.
//! The short delay memory is shared because both BBD paths receive the same mix.
mod mks50;
use mks50::WetPath;

const PCM_MAX: f32 = f32::from_bits(1.0_f32.to_bits() - 1);
use wavegraph_core::sample::{FromSample, I24};

/// Panel controls for the MKS-50-inspired parallel delay paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChorusControls {
    /// LFO panel value, 0..=127. The MKS-50 uses a nonlinear rate curve.
    pub rate: u8,
    /// Sweep depth, 0..=128. The Hoover setting is 64.
    pub depth: u8,
    /// Wet-path brightness, 0..=128. The dry path is unaffected.
    pub tone: u8,
    /// Dry/wet balance, 0..=100. The MKS-50 has unity dry plus its wet return
    /// at 50. Below 50 the wet level fades, and above 50 the dry level fades.
    pub mix: u8,
    /// Enable the delayed returns.
    pub enabled: bool,
}

impl ChorusControls {
    /// Original Hoover chorus settings used by the channel insert.
    pub const INITIAL: Self = Self {
        rate: 92,
        depth: 64,
        tone: 128,
        mix: 37,
        enabled: true,
    };

    /// MKS-50 nominal equal dry and wet routing. The wet chain also has insertion loss.
    pub const MKS50: Self = Self {
        mix: 50,
        ..Self::INITIAL
    };
}

/// Two band-limited, oppositely swept delay taps on one mono input.
///
/// The channel insert ([`Self::new`]) varies both delays directly. The
/// Hoover ensemble ([`Self::mks50`]) varies the clock speeds that determine
/// the delays. Each instance keeps one input history and one free-running
/// low-frequency oscillator (LFO). Striking a key leaves both running.
#[derive(Clone, Copy, Debug)]
pub struct Chorus {
    ring: [i16; 256],
    cursor: u8,
    phase: u32,
    filtered: f32,
    center: f32,
    pole: f32,
    period: f32,
    step: u32,
    sweep_scale: f32,
    dry: f32,
    wet: f32,
    enabled: bool,
    // Zero input leaves the filter unchanged and the entire delay ring is zero.
    silent: bool,
    mks50: bool,
    color: WetPath,
}
impl Chorus {
    /// Construct from the sample period in seconds.
    #[must_use]
    pub fn new(period: f32) -> Self {
        Self::with_model(period, false)
    }

    /// Construct the Hoover's MKS-50 ensemble. `period` is seconds per frame.
    ///
    /// # How one note becomes a stereo ensemble
    ///
    /// Follow the chorus in the [Roland MKS-50 service notes], printed
    /// pp. 4 and 11. The direct signal goes to both outputs. A filtered
    /// copy feeds two MN3009 bucket-brigade devices (BBDs). Each chip
    /// passes a sample of the input voltage down a chain of capacitors.
    /// Its MN3101 clock driver sets the pace. An inverted control signal
    /// makes one clock speed up while the other slows down.
    ///
    /// The [MN3009] has 256 stages. Its two clock phases move charge two
    /// stages per full cycle. A steady clock at `f` Hz gives a delay of
    /// `256 / (2 * f)` seconds. WaveGraph uses this steady-clock formula
    /// at each frame, approximating the clock as constant over one trip
    /// through the chain. For center delay `D` and fractional clock change
    /// `s`, the two delays are `D / (1 - s)` and `D / (1 + s)`.
    ///
    /// In the Hoover at the FM-1 rate, `D = 3.5 ms` and the clock sweeps
    /// about 34% either way. At one extreme, the taps read about 2.6 ms
    /// and 5.3 ms into the past. Those are WaveGraph voicing choices. The
    /// [Alpha Juno measurements] supply the sweep **rate**. At setting 92
    /// the taps trade places about every 345 ms, half a cycle at 1.449 Hz.
    ///
    /// Why does that change pitch? At frame `n`, a tap delayed by `d[n]`
    /// frames reads position `n - d[n]`. Subtract the previous position
    /// and it has advanced by `1 - (d[n] - d[n - 1])` frames. A shortening
    /// delay plays the past faster and sounds sharp. The other side goes
    /// flat. Each return has its own reconstruction filter and mixes with
    /// the steady dry note. That gives the impression of extra oscillators.
    ///
    /// The wet filters approximate the circuit response. Both taps read
    /// the same 256 audio frames with linear interpolation. That buffer
    /// length is a storage budget independent of the chip's stage count.
    /// The model omits individual charge transfers, analog noise, and
    /// detector-controlled expansion. For comparison, [June-21] drives its
    /// [delays] a quarter cycle apart. [Junologue] reads opposing taps from
    /// a filtered buffer.
    ///
    /// # Catch a note played while the chorus was off
    ///
    /// Send a single pulse with the returns muted, then switch them on.
    /// The switch leaves the delay lines running. At zero sweep both sides
    /// first pick up the pulse at frame 154, the earlier neighbor of
    /// `0.0035 * 24_000_000 / 544 = 154.41` frames. With the same pulse
    /// and the Hoover's sweep depth, one return arrives before that frame
    /// and the other after it.
    ///
    /// ```
    /// use wavegraph_fx::{Chorus, ChorusControls};
    ///
    /// fn arrival(depth: u8, channel: usize) -> usize {
    ///     let mut chorus = Chorus::mks50(544.0 / 24_000_000.0);
    ///     let controls = ChorusControls { depth, ..ChorusControls::MKS50 };
    ///     chorus.set_controls(ChorusControls { enabled: false, ..controls });
    ///     assert_eq!(chorus.stereo_frame(0.5), [0.5; 2]);
    ///
    ///     // From here on the input is silent. Only the return can be heard.
    ///     chorus.set_controls(controls);
    ///     (1..256)
    ///         .find(|_| chorus.stereo_frame(0.0)[channel] != 0.0)
    ///         .expect("the pulse is still in the delay line")
    /// }
    ///
    /// assert_eq!([arrival(0, 0), arrival(0, 1)], [154, 154]);
    /// assert!(arrival(64, 0) < 154 && arrival(64, 1) > 154);
    /// ```
    ///
    /// [Roland MKS-50 service notes]: https://www.kiwitechnics.com/downloads/Kiwi-2/Roland%20MKS-50%20Service%20Manual.pdf#page=9
    /// [MN3009]: https://www.ka-electronics.com/images/pdf/Panasonic_BBD.pdf#page=38
    /// [Alpha Juno measurements]: https://eokuwwy.blogspot.com/2021/06/roland-alpha-juno-12mks-50-chorus-rates.html
    /// [June-21]: https://github.com/mikerodd/june-21/blob/b46c09a0548cdbe1d23089c9406f3c67d4a83fb0/src/cabbage-module/june-21.csd#L975-L991
    /// [delays]: https://github.com/mikerodd/june-21/blob/b46c09a0548cdbe1d23089c9406f3c67d4a83fb0/src/cabbage-module/june-21.csd#L546-L561
    /// [Junologue]: https://github.com/peterall/junologue-chorus/blob/88bd17537afbe305e1b7d6476732ff09a9eae46d/junologue-chorus.cpp#L119-L167
    #[must_use]
    pub fn mks50(period: f32) -> Self {
        Self::with_model(period, true)
    }

    fn with_model(period: f32, mks50: bool) -> Self {
        // Dividing seconds by seconds per frame gives the center distance
        // in frames. Bound it for the fixed ring. At high sample rates the
        // 185-frame cap trades delay time for room to sweep past center.
        let mut chorus = Self {
            ring: [0; 256],
            cursor: 0,
            phase: 0,
            filtered: 0.0,
            center: (0.0035 / period).clamp(1.0, 185.0),
            period,
            pole: 0.0,
            step: 0,
            sweep_scale: 0.0,
            dry: 0.0,
            wet: 0.0,
            enabled: true,
            silent: false,
            mks50,
            color: if mks50 {
                WetPath::new(period)
            } else {
                WetPath::default()
            },
        };

        chorus.set_controls(if mks50 {
            ChorusControls::MKS50
        } else {
            ChorusControls::INITIAL
        });
        chorus
    }

    /// Change parameters without clearing the delay or resetting the LFO.
    ///
    /// In the MKS-50 model, rate settings 54, 92, and 127 give about
    /// 0.17, 1.45, and 10.1 Hz. The Hoover also clears
    /// [`ChorusControls::enabled`] at rate zero. Setting only the rate
    /// to zero here still runs the slowest sweep.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn set_controls(&mut self, controls: ChorusControls) {
        // A full LFO turn spans 2^32 phase counts. Multiplying cycles
        // per second by seconds per frame gives turns per frame.
        let hz = if self.mks50 {
            mks50::rate(controls.rate)
        } else {
            0.15 + f32::from(controls.rate.min(127)) * 0.012
        };
        self.step = (hz * self.period * 4294967296.0) as u32;

        // For center C and peak sweep a, the slowest MKS clock gives
        // delay C / (1 - a). Requiring at most 252 frames gives
        // a <= 1 - C/252. The insert sweeps delay directly, so its
        // constraint is C * (1 + a) <= 254. Both leave room in the
        // 256-frame ring to read the older interpolation neighbor.
        let limit = if self.mks50 {
            1.0 - self.center / 252.0
        } else {
            254.0 / self.center - 1.0
        };

        // Depth 64 asks for a 34% swing. Fold the normalization of the
        // signed triangle (peak magnitude 16384) into its scale here.
        let depth = (0.34 * (f32::from(controls.depth.min(128)) / 64.0)).min(limit);
        self.sweep_scale = depth / 16384.0;

        // A one-pole low-pass at f Hz closes the fraction
        // 1 - exp(-2*pi*f*period) of the remaining gap per frame.
        // -expm1(-x) preserves small fractions. The MKS tone control
        // lowers the model's 872 Hz input pole as far as 300 Hz.
        let tone = f32::from(controls.tone.min(128));
        self.pole = if self.mks50 {
            let hz = 300.0 + 572.0 * (tone / 128.0);
            -libm::expm1f(-core::f32::consts::TAU * hz * self.period)
        } else {
            ((2_400.0 + 200.0 * tone) * self.period).min(1.0)
        };

        // At midpoint the MKS dry gain is one and the wet gain reflects
        // the estimated 0.914 low-frequency return/dry resistor ratio.
        // Only one path fades on either side of this point. Divide by
        // 2^15 to bring wet samples from ring counts back to amplitude.
        let wet = f32::from(controls.mix.min(100)) / 100.0;
        (self.dry, self.wet) = if self.mks50 {
            (
                (2.0 * (1.0 - wet)).min(1.0),
                (2.0 * wet).min(1.0) * (0.914 / 32768.0),
            )
        } else {
            (1.0 - wet, wet / 32768.0)
        };

        self.enabled = controls.enabled;
        self.silent = false;
    }
    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "The delay fits in the 256-frame ring and the difference of two i16 samples fits in f32"
    )]
    fn tap(&self, cursor: u8, delay: f32) -> f32 {
        // For delay k + r frames, with k whole and 0 <= r < 1, a is
        // k frames old and b is k + 1 frames old. Wrapping a byte
        // addresses both neighbors modulo the 256 slots in the ring.
        let whole = delay as u8;
        let i = cursor.wrapping_sub(whole);
        let a = self.ring[usize::from(i)];
        let b = self.ring[usize::from(i.wrapping_sub(1))];

        // Move a fraction r from a toward b. Widen before subtracting
        // because the two endpoints can span the full signed PCM range.
        let delta = i32::from(b) - i32::from(a);
        f32::from(a) + (delay - f32::from(whole)) * delta as f32
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn write<const MKS: bool>(&mut self, input: f32) {
        // Both clocks see the same input network. Filter once before
        // storing each sample. The direct path bypasses this network.
        self.filtered += self.pole * (input - self.filtered);
        let sample = if MKS {
            if input == 0.0 && self.filtered.abs() < 1e-17 {
                self.filtered = 0.0;
            }
            self.color.write(self.filtered)
        } else {
            self.filtered
        };

        // Quantize the shared history to 16 bits. Its 256 entries cost
        // 512 bytes regardless of how far apart the two read taps are.
        self.ring[usize::from(self.cursor)] = (sample * 32767.0) as i16;
        self.cursor = self.cursor.wrapping_add(1);
        self.phase = self.phase.wrapping_add(self.step);
    }

    #[inline]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_precision_loss,
        reason = "Signed triangle is in -16384..16384"
    )]
    fn wet_frame<const MKS: bool>(&mut self, input: f32) -> [f32; 2] {
        // Read both clocks before write advances them. The saved cursor
        // names this frame, so a delay of one reads the preceding frame.
        let cursor = self.cursor;

        // Reflect the second half of the LFO cycle back down the first.
        // Centering 0..=32767 on 16384 gives a signed triangle. Its slope
        // reverses twice per cycle, swapping which side sounds sharper.
        let hi = (self.phase >> 16) as u16;
        let folded = if hi < 32768 { hi } else { !hi };
        let sweep = (i32::from(folded) - 16384) as f32 * self.sweep_scale;
        self.write::<MKS>(input);

        let wet = if MKS {
            // For s = sweep and D = center, a clock scaled by 1 - s
            // gives D / (1 - s) = D * (1 + s) / (1 - s*s). The other
            // side reverses s, so both taps share a single division.
            let common = self.center / (1.0 - sweep * sweep);
            let left = self.tap(cursor, common * (1.0 + sweep));
            let right = self.tap(cursor, common * (1.0 - sweep));
            self.color.reconstruct(left, right)
        } else {
            [
                self.tap(cursor, self.center * (1.0 + sweep)),
                self.tap(cursor, self.center * (1.0 - sweep)),
            ]
        };

        // Add both delayed signals in the same polarity as the dry note.
        // Opposite clock motion creates width even with identical dry inputs.
        let dry = self.dry * input;
        wet.map(|sample| dry + self.wet * sample)
    }

    /// Process one normalized mono sample and return left and right.
    ///
    /// Bypass keeps writing the delay history. The MKS-50 model also
    /// runs both return filters while muted and limits the final outputs
    /// to the normalized PCM range, including on the dry path.
    pub fn stereo_frame(&mut self, input: f32) -> [f32; 2] {
        self.silent = false;
        if self.mks50 {
            let wet = self.wet_frame::<true>(input);
            (if self.enabled && self.wet != 0.0 {
                wet
            } else {
                [input; 2]
            })
            .map(pcm_range)
        } else if self.enabled && self.wet != 0.0 {
            self.wet_frame::<false>(input)
        } else {
            self.write::<false>(input);
            [input; 2]
        }
    }

    /// Fold the stereo chorus into a mono output for the common length of both slices.
    pub fn mono_block<S: FromSample<f32>>(&mut self, input: &[f32], output: &mut [S]) {
        self.silent = false;
        self.frames(input.iter().copied().zip(output), mono);
    }

    /// Render the stereo chorus as `mid = (L + R)/2` and `side = (L - R)/2`
    /// to the common slice length.
    ///
    /// If neither channel clips, the common dry note cancels in the difference.
    /// Recover the pair with `L = mid + side` and `R = mid - side`, up
    /// to clipping and sample conversion. Dropping the side signal gives
    /// the same center as [`Self::mono_block`].
    pub fn mid_side_block<S: FromSample<f32>>(
        &mut self,
        input: &[f32],
        mid: &mut [S],
        side: &mut [S],
    ) {
        self.silent = false;
        self.frames(
            input.iter().copied().zip(mid.iter_mut().zip(side)),
            mid_side,
        );
    }

    /// Render the chorus tail after the dry input has fallen silent.
    pub fn mono_silence<S: FromSample<f32>>(&mut self, output: &mut [S]) {
        if self.skip_silence(output.len()) {
            output.fill_with(|| S::from_sample(0.0));
        } else {
            self.frames(core::iter::repeat(0.0).zip(output), mono);
        }
    }

    /// Render both mid and side tails after the dry input has fallen silent.
    pub fn mid_side_silence<S: FromSample<f32>>(&mut self, mid: &mut [S], side: &mut [S]) {
        let len = mid.len().min(side.len());
        if self.skip_silence(len) {
            mid[..len].fill_with(|| S::from_sample(0.0));
            side[..len].fill_with(|| S::from_sample(0.0));
        } else {
            self.frames(
                core::iter::repeat(0.0).zip(mid.iter_mut().zip(side)),
                mid_side,
            );
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Both clocks wrap at their native word size"
    )]
    fn skip_silence(&mut self, len: usize) -> bool {
        if len == 0 {
            return true;
        }

        if !self.silent {
            // A zero input can still produce a tail. Skip only once the
            // next filter update reproduces its state and writes another
            // zero to an empty ring. The original insert can settle on a
            // nonzero subnormal that rounds to zero in PCM. Preserve it.
            let next = self.filtered + self.pole * (0.0 - self.filtered);
            self.silent = self.filtered.abs() < 1.0 / 32768.0
                && next == self.filtered
                && self.center.is_finite()
                && (!self.mks50 || (self.filtered == 0.0 && self.color.silent()))
                && self.ring.iter().all(|&sample| sample == 0);
            if self.silent {
                self.filtered = next;
            }
        }

        // Only the clocks still move. Adding len increments at once,
        // modulo 2^8 and 2^32 respectively, puts the next strike at the
        // same write position and sweep phase as explicit silent frames.
        if self.silent {
            self.cursor = self.cursor.wrapping_add(len as u8);
            self.phase = self.phase.wrapping_add(self.step.wrapping_mul(len as u32));
        }
        self.silent
    }

    #[inline]
    fn frames<T>(
        &mut self,
        frames: impl Iterator<Item = (f32, T)>,
        mut emit: impl FnMut(T, [f32; 2]),
    ) {
        let wet = self.enabled && self.wet != 0.0;
        if self.mks50 {
            for (input, out) in frames {
                let lr = self.wet_frame::<true>(input);
                emit(out, (if wet { lr } else { [input; 2] }).map(pcm_range));
            }
        } else if wet {
            for (input, out) in frames {
                emit(out, self.wet_frame::<false>(input));
            }
        } else {
            for (input, out) in frames {
                self.write::<false>(input);
                emit(out, [input; 2]);
            }
        }
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Fold the stereo returns to one signed Q23 channel strip sample.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Q23 samples fit exactly in f32 and the mixed result is clamped"
    )]
    pub fn tick(&mut self, input: I24) -> I24 {
        // Q23 counts scale by 2^23. Folding to mono contributes a factor
        // of 1/2, so the stereo sum returns to PCM with a factor of 2^22.
        let [left, right] = self.stereo_frame(input.inner() as f32 / 8_388_608.0);
        super::pcm(((left + right) * 4_194_304.0) as i32)
    }
}

#[inline]
fn pcm_range(x: f32) -> f32 {
    x.clamp(-1.0, PCM_MAX)
}

#[inline]
fn mono<S: FromSample<f32>>(out: &mut S, [l, r]: [f32; 2]) {
    *out = S::from_sample((l + r) * 0.5);
}

#[inline]
fn mid_side<S: FromSample<f32>>((mid, side): (&mut S, &mut S), [l, r]: [f32; 2]) {
    *mid = S::from_sample((l + r) * 0.5);
    *side = S::from_sample(pcm_range((l - r) * 0.5));
}

use crate::{Muffler, VoiceParams, overdrive::Overdrive, voice::Voice};
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};

/// Both taps belong to the same frame. The gain is applied at each
/// outlet so it cannot change the operating point of either clipper.
#[inline(always)]
fn output_frame(
    x: f32,
    muffler: &mut crate::muffler::Stage,
    overdrive: &mut Overdrive,
    gain: f32,
) -> (f32, f32) {
    let voice = || x;
    let outputs = |clean: f32, driven: f32| (clean * gain, driven * gain);
    include!(concat!(env!("OUT_DIR"), "/output.rs"))
}

/// Oscillator shapes on the 303's waveform switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waveform {
    /// Rising sawtooth.
    Sawtooth,
    /// Pulse wave using the duty cycle in [`VoiceParams::pulse_width`].
    Square,
}

/// The panel control varied by [`Message::Modulate`].
///
/// A message supplies one destination and a signed amount `a` in `-1..=1`.
/// At the start of each span between events the renderer takes the current
/// panel value `v` and computes the sounding value below. For example,
/// `a = 1/3` doubles the cutoff, raising it by one octave. A panel edit while
/// the note is held moves the starting point of the next calculation.
///
/// | Destination | Sounding value | Limits during modulation |
/// | --- | --- | --- |
/// | Pitch | `v + 2*a` semitones | Unclamped tuning offset |
/// | Cutoff | `v * 2^(3*a)` Hz | 62 to 8000 Hz |
/// | Resonance, Accent, Overdrive | `v + a` | 0 to 1 |
/// | EnvMod | `v + 6*a` octaves | 0 to 6 octaves |
/// | Decay | `v + 1.95*a` seconds | 0.05 to 2 s |
/// | Attack | `v + 0.060*a` seconds | 0 to 60 ms |
/// | FilterDrive | `v + 36*a` dB | 0 to 36 dB |
///
/// Selecting another destination releases the previous one. Zero uses the
/// stored settings directly, including any native values outside these limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Destination {
    /// Oscillator pitch, up to two semitones either side of the tuned pitch.
    Pitch,
    /// Filter cutoff, up to three octaves either side of the base cutoff.
    Cutoff,
    /// Filter resonance.
    Resonance,
    /// Filter envelope depth.
    EnvMod,
    /// Filter envelope decay time.
    Decay,
    /// VCA attack time.
    Attack,
    /// Accent amount.
    Accent,
    /// Drive into the ladder filter.
    FilterDrive,
    /// Post-VCA overdrive, independent of the oscillator's filter input gain.
    Overdrive,
}

impl Destination {
    /// Borrow the stored voice settings unless this destination needs an edited copy.
    #[inline(never)]
    fn apply<'a>(
        self,
        stored: &'a VoiceParams,
        effective: &'a mut Option<VoiceParams>,
        overdrive: &mut f32,
        amount: f32,
    ) -> &'a VoiceParams {
        if self == Self::Overdrive {
            *overdrive = (*overdrive + amount).clamp(0.0, 1.0);
            return stored;
        }

        // Edit a span-local copy so releasing modulation restores the panel value.
        let p = effective.insert(*stored);
        match self {
            Self::Pitch => p.tuning_st += 2.0 * amount,
            Self::Cutoff => {
                p.cutoff_hz =
                    (p.cutoff_hz * crate::dsp::fast_exp2(3.0 * amount)).clamp(62.0, 8000.0)
            }
            Self::Resonance => p.resonance = (p.resonance + amount).clamp(0.0, 1.0),
            Self::EnvMod => p.env_oct = (p.env_oct + 6.0 * amount).clamp(0.0, 6.0),
            Self::Decay => p.decay_s = (p.decay_s + 1.95 * amount).clamp(0.05, 2.0),
            Self::Attack => p.attack_s = (p.attack_s + 0.060 * amount).clamp(0.0, 0.060),
            Self::Accent => p.accent = (p.accent + amount).clamp(0.0, 1.0),
            Self::FilterDrive => {
                p.filter_drive_db = (p.filter_drive_db + 36.0 * amount).clamp(0.0, 36.0)
            }
            Self::Overdrive => {}
        }
        p
    }
}

/// Notes and panel changes for the 303's message inlet.
///
/// The gate belongs to the most recent note-on. With an open gate, `slide`
/// changes the pitch target while carrying the envelopes across the interval.
/// A late note-off for the old pitch cannot cut the new note short. With a
/// closed gate even a slide begins a fresh attack. See [`Tb303`] for a timed
/// slide rendered to PCM. Out-of-range notes and controls are ignored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    /// Open the gate on a MIDI note in 0..=127.
    NoteOn {
        /// MIDI note number.
        note: u8,
        /// Trigger the accent circuit.
        accent: bool,
        /// Glide from an open gate, carrying the envelopes across the change.
        slide: bool,
    },
    /// Release the gate if the held note has this MIDI note number.
    NoteOff(u8),
    /// Set the filter cutoff in Hz (positive and finite).
    CutoffHz(f32),
    /// Set the filter resonance in 0..=1.
    Resonance(f32),
    /// Set the filter envelope depth in octaves (finite).
    EnvOctaves(f32),
    /// Set the unaccented envelope decay in seconds (nonnegative and finite).
    DecaySeconds(f32),
    /// Set the VCA attack time constant in seconds (nonnegative and finite).
    AttackSeconds(f32),
    /// Set the oscillator gain into the resonant filter, in dB (0..=36).
    FilterDriveDb(f32),
    /// Select bass-preserving clipping after the VCA and before the overdrive.
    Muffler(Muffler),
    /// Set the [post-VCA overdrive](Tb303::overdrive) amount in 0..=1.
    /// Zero returns to dry bypass. [`Self::FilterDriveDb`] acts earlier,
    /// at the input to the resonant ladder.
    Overdrive(f32),
    /// Set the accent amount in 0..=1.
    Accent(f32),
    /// Set the tuning offset in semitones (finite).
    TuningSemitones(f32),
    /// Replace the current modulation with a bipolar offset in -1..=1.
    /// Zero bypasses modulation on all destinations.
    Modulate(Destination, f32),
    /// Select the oscillator shape using the voice's existing crossfade.
    Waveform(Waveform),
    /// Release the held note and clear the oscillator phase, ladder, envelopes,
    /// and output filter history at a transport discontinuity. Panel settings,
    /// effect selections, and the current modulation survive the reset.
    Reset,
}

impl Message {
    /// Strike a MIDI note, enabling accent at velocity 100 and above.
    /// Use [`Self::NoteOn`] to supply the accent bit directly from a pattern.
    #[must_use]
    pub const fn note_on(note: wavegraph_core::midi::Note, slide: bool) -> Self {
        Self::NoteOn {
            note: note.number,
            accent: note.velocity >= 100,
            slide,
        }
    }

    pub(crate) fn is_valid(self) -> bool {
        match self {
            Self::NoteOn { note, .. } | Self::NoteOff(note) => note <= 127,
            Self::CutoffHz(hz) => hz.is_finite() && hz > 0.0,
            Self::Resonance(v) | Self::Accent(v) | Self::Overdrive(v) => (0.0..=1.0).contains(&v),
            Self::EnvOctaves(v) | Self::TuningSemitones(v) => v.is_finite(),
            Self::DecaySeconds(s) | Self::AttackSeconds(s) => s.is_finite() && s >= 0.0,
            Self::FilterDriveDb(db) => (0.0..=36.0).contains(&db),
            Self::Modulate(_, v) => (-1.0..=1.0).contains(&v),
            Self::Waveform(_) | Self::Muffler(_) | Self::Reset => true,
        }
    }
}

/// A monophonic 303 instrument with one message inlet and one signal outlet.
///
/// The oscillator feeds the [diode ladder filter](crate::VoiceParams#diode-ladder-filter),
/// then the VCA shapes the note's amplitude. [`Muffler`] and the optional
/// [overdrive](Self::overdrive) process that voice before the final output gain.
/// Set [`params`](Self::params) for the initial calibration. To turn a panel knob
/// at a particular frame, send a [`Message`] to inlet zero.
///
/// # From the volume control to the output
///
/// On the [303 circuit diagram], start at pin 8 of the BA662A. C38 passes
/// the audio to VR8 while blocking the buffer's DC bias. VR8 acts as a
/// voltage divider. Moving its wiper toward ground lowers the signal sent
/// through C59 and R155 to Q34. External audio from MIX IN reaches the
/// same summing node through C58 and R156, so lowering the synth's volume
/// leaves the external source audible. Q34 and Q33 form the mixer. R153
/// feeds its output back to the summing node. One branch drives the
/// headphones, and the line branch leaves Q33 through R161 and C56.
///
/// In WaveGraph, [`with_output_gain`](Self::with_output_gain) scales
/// normalized samples at the outlet. The host mixes other sources. The
/// transistor mixer, output coupling, and headphone amplifier lie beyond
/// the voice model. When a host requests both taps, the filtered and
/// amplified note first goes through the [`Muffler`]. Calling its result
/// `x`, [`process_with_clean_tap`](Self::process_with_clean_tap) writes
/// `x * output_gain` to the clean tap and `overdrive(x) * output_gain` to
/// the driven tap. Lowering the output gain preserves the amount of drive.
///
/// [303 circuit diagram]: https://notebook.zoeblade.com/Downloads/Documentation/Roland/TB-303_service_notes.pdf#page=5
///
/// # Playing a timed patch
///
/// This one-object patch renders a 128-frame block at the FM-1's physical
/// sample rate. Frame 0 strikes an accented C. Frames 0 through 52 belong to
/// that note. At frame 53 the slide changes the target to G, a fifth above,
/// with the gate still open. Events tied at one frame take effect in slice order.
///
/// ```rust
/// use wavegraph_303::{Message, Tb303};
/// use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
/// use wavegraph_core::sample::I24;
///
/// let mut bass = Tb303::new(24_000_000.0 / 544.0);
/// let program = Program::<1>::decode(&[1, 1, 0, 0, 1])?; // Call object 0 into bus 0.
/// let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut bass];
/// let mut patch = program.bind(&mut objects)?;
///
/// let notes = [
///     Event {
///         frame: 0, port: 0,
///         message: Message::NoteOn { note: 36, accent: true, slide: false },
///     },
///     Event {
///         frame: 53, port: 0,
///         message: Message::NoteOn { note: 43, accent: false, slide: true },
///     },
/// ];
/// let mut buses = [[I24::default(); 128]; 1];
/// patch.render(&mut Software, &mut buses, &[&notes], |_, e| Err(e))?;
/// # assert!(buses[0].iter().any(|sample| sample.inner() != 0));
/// # Ok::<(), wavegraph_dsp::bytecode::Error>(())
/// ```
///
/// The same messages drive an `f32` outlet. Floating-point output preserves
/// peaks beyond unity. At an [`I24`] outlet, one unit of amplitude corresponds
/// to `2^23` PCM counts. Conversion truncates toward zero and saturates at
/// `-8_388_608` and `8_388_607`. [`with_output_gain`](Self::with_output_gain)
/// sets the headroom before this conversion.
#[derive(Debug)]
pub struct Tb303 {
    /// Panel settings and voice calibration. Send [`Message`]s to move panel
    /// controls at a particular frame during playback.
    pub params: VoiceParams,
    modulation: (Destination, f32),
    voice: Voice,
    held_note: Option<u8>,
    last_cycle_start: Option<usize>,
    suspend_idle: bool,
    output_gain: f32,
    overdrive_amount: f32,
    muffler: crate::muffler::Stage,
    overdrive: Overdrive,
}

impl Tb303 {
    /// Create a silent instrument for the host's physical sample rate in Hz.
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            params: VoiceParams::default(),
            modulation: (Destination::Pitch, 0.0),
            voice: Voice::new(sample_rate),
            held_note: None,
            last_cycle_start: None,
            suspend_idle: false,
            output_gain: 1.0,
            overdrive_amount: 0.0,
            muffler: crate::muffler::Stage::new(sample_rate),
            overdrive: Overdrive::new(sample_rate),
        }
    }

    /// Apply a note or control change at the current frame, without advancing time.
    pub fn apply(&mut self, message: Message) {
        if !message.is_valid() {
            return;
        }

        match message {
            Message::NoteOn {
                note,
                accent,
                slide,
            } => {
                self.voice.note_on(note, accent, slide);
                self.held_note = Some(note);
            }
            Message::NoteOff(note) if self.held_note == Some(note) => {
                self.voice.note_off();
                self.held_note = None;
            }
            Message::CutoffHz(hz) => self.params.cutoff_hz = hz,
            Message::Resonance(value) => self.params.resonance = value,
            Message::EnvOctaves(octaves) => self.params.env_oct = octaves,
            Message::DecaySeconds(seconds) => self.params.decay_s = seconds,
            Message::AttackSeconds(seconds) => self.params.attack_s = seconds,
            Message::FilterDriveDb(db) => self.params.filter_drive_db = db,
            Message::Muffler(mode) => self.muffler.select(mode),
            Message::Overdrive(amount) => self.overdrive_amount = amount,
            Message::Accent(value) => self.params.accent = value,
            Message::TuningSemitones(semitones) => self.params.tuning_st = semitones,
            Message::Modulate(target, value) => self.modulation = (target, value),
            Message::Waveform(shape) => self.params.waveform = shape,
            Message::Reset => {
                self.voice.reset();
                self.muffler.reset();
                self.overdrive.reset();
                self.held_note = None;
            }
            _ => {}
        }
    }

    /// Use the cheaper saturation curves at the stock stage drive of 0.75.
    /// The [diode ladder filter](crate::VoiceParams#diode-ladder-filter) keeps the same
    /// four integrators and two updates per output sample. Changing the
    /// stage drive selects the direct curves and preserves the filter state.
    #[must_use]
    pub fn with_compact_ladder(mut self) -> Self {
        self.voice.use_compact_ladder();
        self
    }

    /// Let the oscillator and ladder sleep during quiet spans between notes.
    ///
    /// By default the oscillator phase and ladder states advance throughout a
    /// rest. With suspension enabled, a span that begins with a closed gate
    /// and VCA amplitude below `1e-8` freezes that phase and filter state.
    /// Residual accent charge can color the next note, so the envelopes keep
    /// advancing while that charge or its source is significant. The Muffler
    /// and overdrive also render their own tails before their outputs go silent.
    #[must_use]
    pub fn with_idle_suspension(mut self) -> Self {
        self.suspend_idle = true;
        self
    }

    /// Attenuate the voice after its filter, Muffler, and overdrive, before output conversion.
    ///
    /// The default gain is `1.0`. A smaller gain reserves mixing headroom and
    /// avoids clipping a hot resonant voice at the [`I24`] rails. Both distortion
    /// stages run at their own internal levels. The same gain applies to
    /// native `f32` output. A gain of `0.0` mutes the output while the voice runs.
    ///
    /// # Panics
    /// Panics if `gain` is not finite or is outside `0.0..=1.0`.
    #[must_use]
    pub fn with_output_gain(mut self, gain: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&gain),
            "303 output gain must be finite and in 0.0..=1.0"
        );
        self.output_gain = gain;
        self
    }

    /// Selected Muffler position, including during a switch crossfade.
    #[must_use]
    pub fn muffler(&self) -> Muffler {
        self.muffler.mode
    }

    /// Stored post-VCA overdrive amount, before any modulation offset.
    ///
    /// # Post-VCA overdrive
    ///
    /// This WaveGraph effect takes the post-Muffler signal as its dry input.
    /// Its filter frequencies and gain were tuned against dry 303 phrases.
    /// The stock TB-303 voice ends upstream, and the selected frequencies
    /// describe the digital effect.
    ///
    /// 1. Divide the dry amplitude by 16 and limit it to `+/-8`. This fixes
    ///    the input reference for the clipper independently of the final
    ///    output gain. Subtract a 330 Hz one-pole low-pass from this signal to
    ///    high-pass it, keeping deep bass from dominating the distortion.
    /// 2. For a positive amount `a`, multiply by `12 + 660*a^2`. The squared
    ///    control gives finer adjustment at small settings. Shape the result
    ///    `x` with the symmetric cubic `x - 4*x^3/27` between `-1.5` and
    ///    `1.5`. At those endpoints the slope reaches zero and the curve
    ///    joins the flat output rails at `+/-1`.
    /// 3. A 1.8 kHz low-pass softens the resulting harmonics. A 110 Hz
    ///    high-pass removes DC, and `16 * 0.14` scales the wet output back
    ///    into voice units with a listening-level trim. The clipper runs at
    ///    the output sample rate. Harmonics beyond Nyquist can fold back
    ///    before the tone filter acts.
    ///
    /// Positive amounts select the wet path. Zero selects exact dry bypass.
    /// Changes ramp gain and dry/wet mix from their current values over 64
    /// frames, so crossing zero does not switch abruptly. To adjust the
    /// level *entering the ladder*, use [`Message::FilterDriveDb`].
    #[must_use]
    pub fn overdrive(&self) -> f32 {
        self.overdrive_amount
    }

    /// Zero-based frame of the last oscillator wrap in the most recent process block,
    /// or `None` if the oscillator did not wrap.
    ///
    /// A scope can trigger here while displaying the filtered waveform.
    /// Resonance or clipping can add zero crossings to that signal. The
    /// oscillator phase supplies one trigger per cycle even during a slide.
    /// Each render block starts a fresh search, including a zero-frame block.
    #[must_use]
    pub fn last_cycle_start(&self) -> Option<usize> {
        self.last_cycle_start
    }

    /// Fill a mono block with floating-point samples. To schedule changes within
    /// a block, use the WaveGraph [`Process`] implementation.
    pub fn render(&mut self, output: &mut [f32]) {
        self.process_block(output, &mut [], &[]);
    }

    // SAFETY: the FM-1 linker places .data in executable SRAM and startup copies it before use.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio")
    )]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The span offset never exceeds the valid output slice length."
    )]
    fn render_span<S: OutputSample>(&mut self, output: &mut [S], clean: &mut [S], start: usize) {
        if output.is_empty() {
            return;
        }

        // No event can change the controls inside this span. Derive the sounding
        // values once and leave the stored panel controls ready for the next event.
        let mut effective;
        let mut overdrive = self.overdrive_amount;
        let (target, amount) = self.modulation;
        let params = if amount == 0.0 {
            &self.params
        } else {
            effective = None;
            target.apply(&self.params, &mut effective, &mut overdrive, amount)
        };
        self.overdrive.set_amount(overdrive);
        let gain = self.output_gain;

        // A sleeping VCA feeds zero into the output stages, which can still ring.
        let voice_sleeping = self.suspend_idle && self.voice.skip_silence(params, output.len());
        if voice_sleeping {
            self.render_silence(output, clean);
            return;
        }

        // Both outlets hear the same oscillator and envelopes. Branch after
        // the Muffler so a host can mix the clean tap with other distortion.
        let mut tap = clean.iter_mut();
        if let Some(frame) = self.voice.render_with(params, output, |dst, x| {
            let (dry, driven) = output_frame(x, &mut self.muffler, &mut self.overdrive, gain);
            if let Some(sample) = tap.next() {
                S::write(sample, dry);
            }
            S::write(dst, driven);
        }) {
            // A scope addresses the whole block. Later spans that have no wrap
            // leave the most recent trigger intact.
            self.last_cycle_start = start.checked_add(frame);
        }
    }

    /// Render the driven voice and its post-Muffler, pre-overdrive signal into
    /// equally sized signed 24-bit PCM buffers. The taps share one voice and
    /// output gain. The clean tap includes any clipping selected by [`Muffler`].
    ///
    /// Supply events for inlet zero in nondecreasing frame order. Each event
    /// takes effect immediately before its frame, with ties applied in slice
    /// order. As on the [`Process`] inlet, an event at the end of a nonempty
    /// block belongs to frame zero of the next block. A zero-frame call can
    /// deliver events at offset zero without advancing the voice.
    ///
    /// # Panics
    /// Panics if the lengths differ, event offsets decrease, or an offset
    /// exceeds the buffer length.
    pub fn process_with_clean_tap(
        &mut self,
        driven: &mut [I24],
        clean: &mut [I24],
        events: &[wavegraph_core::Event<Message>],
    ) {
        assert_eq!(driven.len(), clean.len());
        self.process_block(driven, clean, events);
    }

    fn process_block<S: OutputSample>(
        &mut self,
        output: &mut [S],
        mut clean: &mut [S],
        events: &[wavegraph_core::Event<Message>],
    ) {
        self.last_cycle_start = None;
        let mut start = 0;
        for event in events {
            // The previous settings own [start, event.frame). With tied
            // events the span is empty and no sample is generated between them.
            let span = &mut output[start..event.frame];
            let (tap, rest) = clean.split_at_mut(span.len().min(clean.len()));
            self.render_span(span, tap, start);
            clean = rest;

            self.apply(event.message);
            start = event.frame;
        }

        self.render_span(&mut output[start..], clean, start);
    }

    // Keep the released overdrive's tail loop in cached flash. Duplicating its
    // inlined sample operation here must not consume the active renderer's SRAM.
    #[inline(never)]
    fn render_silence<S: OutputSample>(&mut self, output: &mut [S], clean: &mut [S]) {
        // Stored crossover energy can reach both taps even with zero input.
        if !self.muffler.bypassed() && !self.muffler.skip_silence(output.len()) {
            let mut tap = clean.iter_mut();
            for sample in output {
                let (dry, driven) = output_frame(
                    0.0,
                    &mut self.muffler,
                    &mut self.overdrive,
                    self.output_gain,
                );
                if let Some(clean) = tap.next() {
                    S::write(clean, dry);
                }
                S::write(sample, driven);
            }
            return;
        }

        // The clean tap is now silent. Only the overdrive's own filter
        // states can contribute to the driven tap.
        for sample in clean {
            S::write(sample, 0.0);
        }

        let sleeping = self.overdrive.skip_silence(output.len());
        for sample in output {
            let value = if sleeping {
                0.0
            } else {
                self.overdrive.sample(0.0)
            };
            S::write(sample, value * self.output_gain);
        }
    }
}

macro_rules! impl_process {
    ($sample:ty) => {
        impl Process<Message, $sample> for Tb303 {
            fn inlets(&self) -> &[Port] {
                &[Port::Message]
            }

            fn outlets(&self) -> &[Port] {
                &[Port::Signal]
            }

            fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, $sample>) {
                self.process_block(cx.outputs[0], &mut [], cx.events);
            }
        }
    };
}

impl_process!(f32);
impl_process!(I24);

trait OutputSample {
    fn write(&mut self, sample: f32);
}

impl OutputSample for f32 {
    #[inline(always)]
    fn write(&mut self, sample: f32) {
        *self = sample;
    }
}

impl OutputSample for I24 {
    #[inline(always)]
    fn write(&mut self, sample: f32) {
        *self = I24::from_pcm_f32(sample * 8_388_608.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overdrive_modulation_borrows_the_stored_voice_settings() {
        let stored = VoiceParams::default();
        let mut effective = None;
        let mut overdrive = 0.5;
        let params = Destination::Overdrive.apply(&stored, &mut effective, &mut overdrive, 0.25);

        assert!(core::ptr::eq(params, &stored));
        assert!(effective.is_none());
        assert_eq!(overdrive, 0.75);
    }
}

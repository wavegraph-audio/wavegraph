#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

pub mod controls;
#[cfg(feature = "ui")]
mod ui;
mod voice;
use voice::{Frame, Modulation, Tone, Voice};
pub use wavegraph_core::Tuning;
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Event, Port, Process, ProcessContext};
use wavegraph_envelopes::linear::Timing;
use wavegraph_fx::{Chorus, ChorusControls};
use wavegraph_voices::VoiceBank;
pub use wavegraph_voices::VoiceMode;
use wavegraph_voices::keyboard::{KeyAction, KeyEvent, Keyboard};

/// Number of simultaneous oscillator and envelope pairs in [`Hoover`].
pub use wavegraph_voices::keyboard::POLYPHONY;

/// The sound shared by all keys, in Alpha Juno panel units.
///
/// # Four times, three levels
///
/// Imagine drawing a line from silence to three points on a graph. For
/// each point, choose how long it takes to get there (T1, T2, T3) and
/// how high to go (L1, L2, L3). Keep the last height until key-up. The
/// fourth time, T4, brings the line back to zero from wherever it is now.
/// A short note can end before the first point.
///
/// The familiar attack, decay, sustain, and release (ADSR) contour is
/// one choice. Put L1 at 127, choose the sustain level for both L2 and
/// L3, and set T3 to zero. T1 is attack, T2 is decay, and T4 is release.
/// Now leave the times alone and lower L1 below L2. What used to be the
/// decay becomes a second rise. Give T3 some time and L3 its own level
/// and the same envelope can climb, dip, and climb again on one key press.
///
/// | Contour | L1 | L2 | L3 | While the key stays down |
/// | --- | ---: | ---: | ---: | --- |
/// | Example ADSR | 127 | 64 | 64 | Peak, then hold at about half level |
/// | What The and Fast Hoover | 68 | 127 | 127 | Two slopes up to full level |
/// | Dominator | 24 | 127 | 87 | Wind up, overshoot, settle on pitch |
/// | Twin Peak | 117 | 32 | 103 | Two distinct swells without a retrigger |
///
/// See [Roland's diagram, p. 25][env] and [the envelope implementation][timing].
/// WaveGraph turns a panel time `t` into `8 * (t / 127)^3` seconds, rounded
/// to whole frames. This is an approximation. Keeping the original panel
/// numbers does not guarantee the timing of a particular Alpha Juno.
///
/// # How one contour plays three parts
///
/// Let `e` be the current level divided by 127, `r` the normalized
/// [`pitch_reference`](Self::pitch_reference), and `d` the normalized
/// [`sweep`](Self::sweep). For a key tuned to `f` Hz the main oscillator
/// runs at `f * (1 + 0.75 * d * (e - r) / r)` Hz before phase quantization.
/// The slope comes from two anchors. At `e = r` the key is in tune. At
/// `e = 0` and full sweep it starts at `f / 4`, two octaves down. The rise
/// from 1/4 to 1 accounts for the factor 0.75.
///
/// Meanwhile, the filter opens with `e` and the amplifier multiplies the
/// filtered sample by `e`. The oscillator starts low while the amplifier
/// is still closed. At full sweep, gain and pitch reach their maxima
/// together.
/// In [`Self::DOMINATOR`] the pitch reference is L3, so the note passes
/// through its destination on the way up and lands on it again on the way
/// down. At L2 the frequency ratio is `1 + 0.75 * (127 - 87) / 87`, about
/// 1.345. In semitones, `12 * log2(1.345)` is about 5.1.
///
/// # What the factory numbers tell us
///
/// The [Alpha Juno tone dump] and [MKS-50 b86 settings] agree on the
/// two PWM waves, sub 5, full pitch depth, chorus rate 92, and the seven
/// envelope controls. [`Self::PRESETS`] includes that envelope as WHAT THE.
/// The original has more ways to play it, including velocity control of
/// pitch and filter, keyboard tracking, and aftertouch. Here velocity sets
/// gain, the pitch reference is a WaveGraph control, and all three curves
/// follow the same level. The sound on a record can also include pitch
/// bends, sampling, and processing outside the synthesizer.
///
/// [env]: https://cdn.roland.com/assets/media/pdf/JUNO-1_OM.pdf#page=27
/// [timing]: https://docs.rs/wavegraph-envelopes/latest/wavegraph_envelopes/linear/struct.Timing.html#method.mks50
/// [Alpha Juno tone dump]: https://llamamusic.com/mks50/Alpha_HS_APR_Patch_Sample_Printout.PDF
/// [MKS-50 b86 settings]: https://tinyloops.com/doc/roland_mks-50/what_the.html
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Patch {
    /// Durations of three consecutive ramps, then the release from key-up.
    /// Each number measures time from the start of its own segment.
    pub times: [u8; 4],
    /// Independent targets for the first three stages. L3 holds until key-up.
    pub levels: [u8; 3],
    /// Alpha pulse waveform selector (0 off, 1 square, 2 narrow, 3 PWM).
    pub pulse_wave: u8,
    /// Alpha saw waveform selector (0 off, 1 plain, 2–5 chopped).
    pub saw_wave: u8,
    /// Alpha sub waveform selector (0–3 one octave down, 4–5 two down).
    pub sub_wave: u8,
    /// Sub oscillator level (0–3).
    pub sub_level: u8,
    /// Four-pole low-pass feedback (0–127).
    pub resonance: u8,
    /// Pre-filter bass boost, flat, low cut or higher cut (0–3).
    pub hpf: u8,
    /// Low-pass envelope depth (0–127).
    pub filter_env: u8,
    /// Pulse-width modulation speed. Zero selects static pulse width.
    pub pwm_rate: u8,
    /// Noise level (0–3).
    pub noise: u8,
    /// Base low-pass cutoff.
    pub cutoff: u8,
    /// Positive pitch sweep depth. At full depth the attack starts two octaves low.
    pub sweep: u8,
    /// Envelope level at the played pitch (64–127). Higher levels overshoot the key.
    pub pitch_reference: u8,
    /// Common pulse and chopped-saw PWM depth.
    pub pwm: u8,
    /// Ensemble speed. Zero bypasses both wet paths.
    pub chorus: u8,
}
impl Patch {
    /// The factory contour with shorter times for playing a riff.
    ///
    /// At 48 kHz, WHAT THE takes about 5.64 seconds to reach L2.
    /// FAST HOOVER takes about 45.5 ms. The two patches share every
    /// parameter except [`Self::times`]. Since L2 and L3 are both 127,
    /// the third segment is flat in either case.
    pub const HOOVER: Self = Self {
        times: [10, 22, 38, 23],
        levels: [68, 127, 127],
        pulse_wave: 3,
        saw_wave: 3,
        sub_wave: 5,
        sub_level: 3,
        resonance: 0,
        hpf: 0,
        filter_env: 75,
        pwm_rate: 102,
        noise: 1,
        cutoff: 77,
        sweep: 127,
        pitch_reference: 127,
        pwm: 127,
        chorus: 92,
    };
    /// WaveGraph's take on the repeated sweep in Human Resource's
    /// [Dominator]. The pulse at the played pitch is off. Listen for the
    /// chopped saw against the quarter-duty sub two octaves below it.
    ///
    /// At 120 BPM a sixteenth lasts 125 ms. T1 and T2 together take
    /// 126.5 ms at 48 kHz. Release after a sixteenth and the tail starts
    /// just shy of the peak. Hold for two beats and it starts on pitch
    /// at L3. The [key-up experiment] changes only the gate duration.
    ///
    /// [Dominator]: https://music.apple.com/us/song/dominator-extended-mix/1173863125
    /// [key-up experiment]: https://docs.rs/wavegraph-envelopes/latest/wavegraph_envelopes/linear/struct.Timing.html#catch-the-sweep-just-before-its-peak
    pub const DOMINATOR: Self = Self {
        times: [20, 29, 49, 40],
        levels: [24, 127, 87],
        pitch_reference: 87,
        pulse_wave: 0,
        cutoff: 72,
        ..Self::HOOVER
    };
    /// Dominator, Fast Hoover, the factory envelope comparison, and a two-peak pad.
    ///
    /// Try the factory times on the faster voice. All of the sound
    /// parameters, including both oscillator gates, still match.
    ///
    /// ```rust
    /// use wavegraph_hoover::Patch;
    ///
    /// let (_, original) = Patch::PRESETS[2];
    /// let slower = Patch { times: [99, 78, 75, 92], ..Patch::HOOVER };
    /// assert_eq!(slower, original);
    /// ```
    pub const PRESETS: [(&'static str, Self); 4] = [
        ("DOMINATOR", Self::DOMINATOR),
        ("FAST HOOVER", Self::HOOVER),
        (
            "WHAT THE",
            Self {
                times: [99, 78, 75, 92],
                ..Self::HOOVER
            },
        ),
        (
            "TWIN PEAK",
            Self {
                times: [25, 51, 64, 55],
                levels: [117, 32, 103],
                sweep: 18,
                pitch_reference: 127,
                pwm: 91,
                chorus: 54,
                cutoff: 90,
                pulse_wave: 1,
                saw_wave: 1,
                sub_wave: 0,
                sub_level: 1,
                resonance: 45,
                hpf: 1,
                filter_env: 100,
                noise: 0,
                pwm_rate: 42,
            },
        ),
    ];

    fn chorus_controls(self) -> ChorusControls {
        // The panel doubles as an on/off switch at zero. Preserve
        // the MKS-50 depth and return balance at every other setting.
        ChorusControls {
            rate: self.chorus,
            enabled: self.chorus != 0,
            ..ChorusControls::MKS50
        }
    }
}

/// Sample-offset controls for inlet zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    /// Start a note, or release it at velocity zero.
    NoteOn {
        /// MIDI note number.
        note: u8,
        /// MIDI strike velocity.
        velocity: u8,
    },
    /// Release this note from its current envelope level.
    NoteOff(u8),
    /// Apply a patch. Segment durations and targets latch on segment entry.
    Patch(Patch),
    /// Select polyphonic, unison or chord allocation.
    VoiceMode(VoiceMode),
}

/// The four-voice FM-1 bank. See [`HooverVoices`] for the signal path.
pub type Hoover<'a> = HooverVoices<'a, POLYPHONY>;

/// A bank of `N` digitally controlled oscillators (DCOs) with independent
/// envelopes and filters, mixed into one stereo chorus.
///
/// Poly mode allocates all `N` voices. A note-off searches the whole bank,
/// even if the key has fallen out of the shared keyboard's four-key history.
/// Chord, unison, and the return to poly mode use that history and the
/// original four-slot voicings. Slots beyond the bank size are omitted.
///
/// # One oscillator, three waves
///
/// In the rackmount MKS-50, an MB87123 (IC9) provides oscillator signals
/// for six voices. The [service notes, pp. 4 and 6][circuit] show the
/// saw, pulse, sub, and noise paths. [Roland's waveform chart][waves]
/// shows what the player can select. WaveGraph models the patterns with
/// a phase counter per key. The bit operations describe our synthesis
/// technique, not the internal logic of the Roland chip.
///
/// For a note at frequency `f`, turn the counter at `f / 4`. With A3
/// at 220 Hz that gives a 55 Hz sub. Reading the phase four times as
/// fast gives the main ramp. During a pitch sweep the same counter
/// drives both waves so their octave relationship survives the bend.
///
/// * **Pulse 3.** A moving threshold decides when the pulse goes high
///   each cycle. Changing the fraction of time it stays high changes
///   the balance of harmonics. This is pulse-width modulation (PWM).
/// * **Saw 3.** Keep the rising ramp but interrupt it twice per cycle.
///   The same width control moves both cuts. At half width the first
///   and third quarters disappear. The second and fourth quarters still
///   have different heights, so the original pitch survives the chopping.
/// * **Sub 5.** Pass only the last quarter of the slow cycle. The strong
///   sub gives the moving upper harmonics a bass line to pull against.
///
/// The model centers each shape by subtracting its expected mean. All
/// keys share a [triangle clock](wavegraph_voices::Pwm) for PWM and one noise source. A new strike
/// restarts the key's phase, but the PWM keeps moving during rests.
/// These hard edges are sampled directly and can alias at high pitches.
/// See [Boochow's oscillator analysis] for the component waveforms.
///
/// # The filter and amplifier
///
/// Roland's [main board, p. 11][board] gives each voice an IR3R05
/// filter and amplifier (IC5A through IC5F). The voice outputs meet at
/// the summing amplifier before the common high-pass stage. WaveGraph
/// puts the high-pass or bass boost inside each voice, ahead of its
/// resonant low-pass. That changes which signals share filter memory,
/// particularly as the envelope moves or a key retriggers.
///
/// The model tracks the low band. For bass boost it adds half that band
/// back to the signal. Flat passes the original signal. Both high-pass
/// settings subtract the low band, cancelling a steady input.
/// A [four-pole cascade] then smooths the signal. To add
/// resonance, subtract a scaled copy of its last output from the next
/// input. The factory comparison uses zero resonance. Its moving tone
/// comes from the oscillator shapes and [envelope](Patch) even with the
/// feedback path closed off.
///
/// After filtering, multiply by the envelope and strike velocity, sum
/// the keys, and feed the [stereo chorus]. The panel curves, mix weights,
/// and one-sample feedback are approximations. The model does not solve
/// the analog circuit or its gain control component by component.
///
/// [circuit]: https://www.kiwitechnics.com/downloads/Kiwi-2/Roland%20MKS-50%20Service%20Manual.pdf#page=4
/// [waves]: https://cdn.roland.com/assets/media/pdf/JUNO-1_OM.pdf#page=22
/// [Boochow's oscillator analysis]: https://blog.boochow.com/article/hoover-for-nts1.html
/// [board]: https://www.kiwitechnics.com/downloads/Kiwi-2/Roland%20MKS-50%20Service%20Manual.pdf#page=9
/// [four-pole cascade]: https://docs.rs/wavegraph-voices/latest/wavegraph_voices/struct.FourPoleLowPass.html
/// [stereo chorus]: https://docs.rs/wavegraph-fx/latest/wavegraph_fx/struct.Chorus.html#method.mks50
#[derive(Debug)]
pub struct HooverVoices<'a, const N: usize> {
    tuning: &'a Tuning,
    keyboard: Keyboard,
    voices: VoiceBank<Voice, N>,
    timing: Timing<3>,
    modulation: Modulation,
    tone: Tone,
    chorus: Chorus,
}
impl<'a, const N: usize> HooverVoices<'a, N> {
    /// Start silent with the Dominator patch selected.
    #[must_use]
    pub fn new(tuning: &'a Tuning) -> Self {
        // All clocks derive from the same seconds per frame. Preparing
        // the contour and oscillator controls once keeps the panel
        // conversions out of the per-sample path.
        let patch = Patch::DOMINATOR;
        let period = tuning.sample_period();
        let mut chorus = Chorus::mks50(period);
        chorus.set_controls(patch.chorus_controls());

        Self {
            tuning,
            keyboard: Keyboard::EMPTY,
            voices: VoiceBank::new([Voice::EMPTY; N]),
            timing: Timing::mks50(patch.times, patch.levels, period),
            modulation: Modulation::new(patch.pwm_rate, period),
            tone: Tone::new(patch, period),
            chorus,
        }
    }

    fn set_patch(&mut self, p: Patch) {
        // Replace the controls in place. A ramp already in progress
        // keeps its slope and target until the next segment. Neither
        // the oscillator phases nor the chorus history start over.
        let period = self.tuning.sample_period();
        self.timing = Timing::mks50(p.times, p.levels, period);
        self.tone = Tone::new(p, period);
        self.modulation.set_rate(p.pwm_rate, period);
        self.chorus.set_controls(p.chorus_controls());
    }

    fn revoice(&mut self, retune: bool) {
        // Chord and unison derive a set of pitches from the newest
        // held key. An edit to spread alone keeps the attack running.
        // A voice returning below Nyquist needs a fresh strike, while
        // slots leaving the playable range can finish T4.
        for (i, voice) in self.voices.slots_mut().iter_mut().enumerate() {
            if let Some((note, step)) = self.keyboard.tuned_voice(i, self.tuning) {
                if retune && voice.env.is_gated() {
                    voice.retune(step);
                } else {
                    *voice = Voice::strike(note, step, &self.timing, self.keyboard.mode);
                }
            } else {
                voice.env.release(&self.timing);
            }
        }
    }

    /// Apply one control at the current frame.
    ///
    /// Each key in poly mode runs its own contour. In chord and unison
    /// modes, releasing the newest key can bring a held key back as the
    /// root and restart the whole attack. A velocity of zero releases
    /// the key in any mode.
    pub fn apply(&mut self, message: Message) {
        match message {
            Message::Patch(patch) => self.set_patch(patch),
            Message::VoiceMode(mode) => self.apply_key(KeyEvent::Mode(mode)),
            Message::NoteOff(note) => self.apply_key(KeyEvent::Off(note)),
            Message::NoteOn { note, velocity } => self.apply_key(KeyEvent::On { note, velocity }),
        }
    }

    /// Apply a shared keyboard gesture at the current frame.
    pub fn apply_key(&mut self, event: KeyEvent) {
        match self.keyboard.apply(event, self.tuning) {
            KeyAction::Ignore => {}
            KeyAction::Revoice { retune } => self.revoice(retune),
            KeyAction::Release(note) => {
                for voice in self.voices.slots_mut() {
                    if voice.note.number == note {
                        voice.env.release(&self.timing);
                    }
                }
            }
            KeyAction::Assign(note, step) => {
                if let Some(voice) = self.voices.assign(note.number, Voice::state) {
                    *voice = Voice::strike(note, step, &self.timing, self.keyboard.mode);
                }
            }
        }
    }

    /// Render one stereo frame, including chorus tails after all keys are up.
    pub fn stereo_frame(&mut self) -> [f32; 2] {
        self.span(&mut [Frame::ZERO], &mut [0.0], |chorus, dry| {
            chorus.stereo_frame(dry[0])
        })
    }

    /// Run the outer Hoover graph once on matching scratch slices. Each
    /// producer hands its initialized slice to the next node by reference.
    #[inline]
    fn span<R>(
        &mut self,
        frames: &mut [Frame],
        dry: &mut [f32],
        finish: impl FnOnce(&mut Chorus, &[f32]) -> R,
    ) -> R {
        // Record one PWM position and noise sample per frame. Replaying
        // this slice keeps every key on the same clock.
        let modulation = || {
            let shared = frames;
            for frame in shared.iter_mut() {
                *frame = self.modulation.frame(&self.tone);
            }
            &*shared
        };

        // The bank runs the inner fused loop in slot order. Only a
        // complete dry sum should advance the shared delay lines.
        let bank = |input: &[Frame]| {
            let sum = dry;
            sum.fill(0.0);
            for voice in self.voices.slots_mut() {
                voice.mix(input, sum, &self.tone, &self.timing);
            }
            &*sum
        };
        let ensemble = |input: &[f32]| finish(&mut self.chorus, input);
        include!(concat!(env!("OUT_DIR"), "/block.rs"))
    }

    /// Render the mono signal and the stereo width of the ensemble.
    ///
    /// Given left and right samples `L` and `R`, the mid signal is
    /// `M = (L + R)/2` and the side signal is `S = (L - R)/2`. Rebuild
    /// stereo with `M + S` on the left and `M - S` on the right. If neither
    /// output clips, the common dry signal cancels in the difference.
    /// The single `Process` outlet delivers just the mid signal.
    ///
    /// # Panics
    /// The two outputs must have equal lengths. Events must be ordered by frame
    /// and fall within the block (including its end).
    pub fn process_mid_side<S: FromSample<f32>>(
        &mut self,
        mid: &mut [S],
        side: &mut [S],
        events: &[Event<Message>],
    ) {
        assert_eq!(mid.len(), side.len());
        self.render_events(mid, Some(side), events);
    }

    fn render_events<S: FromSample<f32>>(
        &mut self,
        mid: &mut [S],
        mut side: Option<&mut [S]>,
        events: &[Event<Message>],
    ) {
        // Render the half-open interval before each event with the
        // old settings. Equal offsets leave an empty interval, so two
        // edits at one frame take effect in order before its sample.
        let mut start = 0;
        for event in events {
            let range = start..event.frame;
            self.render(
                &mut mid[range.clone()],
                side.as_deref_mut().map(|s| &mut s[range]),
            );
            self.apply(event.message);
            start = event.frame;
        }

        // The final event supplies the settings for the rest of the
        // block. With no events this is the entire block.
        self.render(&mut mid[start..], side.map(|s| &mut s[start..]));
    }

    fn render<S: FromSample<f32>>(&mut self, out: &mut [S], side: Option<&mut [S]>) {
        if out.is_empty() {
            return;
        }

        // No envelopes are sounding. Jump both shared clocks ahead
        // and drain any audio already in the chorus. The next note
        // must sound the same as if we had ticked through the rest.
        if self.voices.slots().iter().all(|v| v.env.is_idle()) {
            self.modulation.advance(out.len());
            if let Some(side) = side {
                self.chorus.mid_side_silence(out, side);
            } else {
                self.chorus.mono_silence(out);
            }
            return;
        }

        // Work on one voice at a time with bounded scratch space.
        // The 32-frame span changes the work order, never the rate at
        // which we update the controls. The last span can be shorter.
        const SPAN: usize = 32;
        let mut frames = [Frame::ZERO; SPAN];
        let mut dry = [0.0; SPAN];
        let mut side_chunks = side.map(|s| s.chunks_mut(SPAN));
        for dst in out.chunks_mut(SPAN) {
            let frames = &mut frames[..dst.len()];
            let dry = &mut dry[..dst.len()];
            self.span(frames, dry, |chorus, sum| {
                if let Some(side) = side_chunks.as_mut().and_then(Iterator::next) {
                    chorus.mid_side_block(sum, dst, side);
                } else {
                    chorus.mono_block(sum, dst);
                }
            });
        }
    }
}
impl<S: FromSample<f32>, const N: usize> Process<Message, S> for HooverVoices<'_, N> {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, S>) {
        self.render_events(cx.outputs[0], None, cx.events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm1_pcm_outlet_folds_the_stereo_chorus_at_the_event_offsets() {
        use wavegraph_core::Event;
        use wavegraph_core::sample::I24;

        let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
        let mut mono = Hoover::new(&tuning);
        let mut stereo = Hoover::new(&tuning);
        let at = |frame, message| Event {
            frame,
            port: 0,
            message,
        };
        let events = [
            at(
                17,
                Message::NoteOn {
                    note: 55,
                    velocity: 112,
                },
            ),
            at(383, Message::NoteOff(55)),
            at(
                640,
                Message::Patch(Patch {
                    chorus: 0,
                    ..Patch::HOOVER
                }),
            ),
        ];
        let mut pcm = [I24::default(); 768];
        mono.process(&mut ProcessContext {
            frames: pcm.len(),
            inputs: &[],
            outputs: &mut [&mut pcm],
            events: &events,
            emit: &mut Err,
        });
        for (i, sample) in pcm.into_iter().enumerate() {
            for event in events.iter().filter(|e| e.frame == i) {
                stereo.apply(event.message);
            }
            let [left, right] = stereo.stereo_frame();
            if i >= 640 {
                assert_eq!(left, right);
            }
            assert_eq!(sample, I24::from_sample((left + right) * 0.5));
        }
        assert!(pcm[..17].iter().all(|s| s.inner() == 0));
        assert!(pcm[383..640].iter().any(|s| s.inner() != 0));
    }

    #[test]
    fn mid_side_returns_follow_the_same_stereo_patch_and_events() {
        let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
        let mut block = Hoover::new(&tuning);
        let mut scalar = Hoover::new(&tuning);
        let at = |frame, message| Event {
            frame,
            port: 0,
            message,
        };
        let events = [
            at(
                0,
                Message::NoteOn {
                    note: 62,
                    velocity: 120,
                },
            ),
            at(301, Message::NoteOff(62)),
            at(
                523,
                Message::Patch(Patch {
                    chorus: 0,
                    ..Patch::DOMINATOR
                }),
            ),
            at(587, Message::Patch(Patch::DOMINATOR)),
        ];
        let mut mid = [0.0; 800];
        let mut side = [0.0; 800];
        block.process_mid_side(&mut mid, &mut side, &events);
        for i in 0..mid.len() {
            for event in events.iter().filter(|e| e.frame == i) {
                scalar.apply(event.message);
            }
            let [l, r] = scalar.stereo_frame();
            assert_eq!(mid[i], (l + r) * 0.5);
            assert_eq!(side[i], (l - r) * 0.5);
        }
        assert!(side[300..523].iter().any(|&x| x != 0.0));
        assert!(side[523..587].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn silent_spans_preserve_free_running_pwm_noise_and_chorus_on_restrike() {
        let tuning = Tuning::new(24_000_000, 544).expect("FM-1 sample clock");
        let mut block = Hoover::new(&tuning);
        let mut scalar = Hoover::new(&tuning);
        let note = Message::NoteOn {
            note: 58,
            velocity: 117,
        };
        let mut compare = |event: Option<Message>, n: usize| {
            if let Some(message) = event {
                block.apply(message);
                scalar.apply(message);
            }
            let mut pcm = [0.0_f32; 257];
            block.render(&mut pcm[..n], None);
            for &sample in &pcm[..n] {
                let [l, r] = scalar.stereo_frame();
                assert_eq!(sample, (l + r) * 0.5);
            }
        };
        let patch = Patch {
            times: [3, 7, 11, 4],
            ..Patch::HOOVER
        };
        compare(Some(Message::Patch(patch)), 73);
        compare(Some(note), 255);
        compare(Some(Message::NoteOff(58)), 7);
        for n in [31, 32, 33, 127, 128, 129, 256, 257, 0] {
            compare(None, n);
        }
        compare(Some(note), 257);
    }

    #[test]
    fn four_note_chord_has_stereo_motion_and_releases_to_silence() {
        let tuning = Tuning::new(44_118, 1).expect("valid clock");
        let mut synth = Hoover::new(&tuning);
        for note in [48, 55, 58, 63] {
            synth.apply(Message::NoteOn {
                note,
                velocity: 127,
            });
        }
        let mut spread = 0.0;
        for _ in 0..8192 {
            let [l, r] = synth.stereo_frame();
            assert!(l.abs() < 1.0 && r.abs() < 1.0);
            spread += (l - r).abs();
        }
        assert!(spread > 1.0);
        for note in [48, 55, 58, 63] {
            synth.apply(Message::NoteOff(note));
        }
        for _ in 0..4096 {
            synth.stereo_frame();
        }
        assert!((0..128).any(|_| synth.stereo_frame() != [0.0; 2]));
        for _ in 0..8192 {
            synth.stereo_frame();
        }
        assert_eq!(synth.stereo_frame(), [0.0; 2]);
    }
}

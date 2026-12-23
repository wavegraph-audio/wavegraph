//! Four-voice keyboard playback of a bank of immutable PCM clips.

#[cfg(feature = "ima-adpcm")]
mod ima;
mod pcm;
mod tone;

pub use tone::Timbre;
use tone::VoiceTone;

use pcm::{Cursor, Pcm};
use wavegraph_core::sample::FromSample;
use wavegraph_core::{Port, Process, ProcessContext, midi::Note};
use wavegraph_voices::pcm::{interpolate_pcm16, pcm16le_frames};

/// Independent sample voices per chromatic player.
pub const POLYPHONY: usize = 4;

const FRAC_BITS: u32 = 15;
const ONE: u32 = 1 << FRAC_BITS;
const SEMITONES: [u32; 12] = [
    32768, 34716, 36781, 38968, 41285, 43740, 46341, 49097, 52016, 55109, 58386, 61858,
];
const FULL_GAIN: u32 = 1 << 24;

/// The two source frames bracketing one output time. Both stereo channels
/// use the same Q32 fractional distance from `first` to `next`.
#[derive(Clone, Copy)]
struct Window<const CHANNELS: usize> {
    first: [i16; CHANNELS],
    next: [i16; CHANNELS],
    fraction: u32,
}

impl<const CHANNELS: usize> Window<CHANNELS> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "The interpolated value lies between two PCM16 samples."
    )]
    fn interpolate(self) -> [i16; CHANNELS] {
        core::array::from_fn(|i| {
            interpolate_pcm16(self.first[i], self.next[i], self.fraction) as i16
        })
    }
}

/// A gain of 2^15 is unity. Each stage rounds down to PCM16 independently,
/// so combining velocity and release into one product would change quiet tails.
#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "PCM16 times a Q15 gain in 0..=1 fits i32 and cannot increase the magnitude."
)]
fn scale<const CHANNELS: usize>(frame: [i16; CHANNELS], gain: i32) -> [i16; CHANNELS] {
    frame.map(|value| ((i32::from(value) * gain) >> FRAC_BITS) as i16)
}

/// A drum pad selects an inclusive start and exclusive end in source frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slice {
    /// MIDI pad identity, independent of playback pitch.
    pub note: u8,
    /// First source frame.
    pub start: u32,
    /// First source frame outside the chop.
    pub end: u32,
}

/// Per-pad trim percentages, in the same order as the clip's eight slices.
pub type SliceTrims = [[u8; 2]; 8];

/// Use the complete factory region on every pad.
pub const FULL_SLICES: SliceTrims = [[0, 100]; 8];

/// Mono PCM16 with its recording rate and the MIDI key that plays it at native speed.
pub type Clip<'a> = ChannelClip<'a, 1>;

/// Interleaved left/right PCM16 with its recording rate and root key.
#[cfg(feature = "stereo")]
pub type StereoClip<'a> = ChannelClip<'a, 2>;

/// Sample data and frame-based playback metadata. Use [`Clip`] for mono or
/// `StereoClip` (feature `stereo`) for interleaved left/right audio.
#[derive(Clone, Copy, Debug)]
pub struct ChannelClip<'a, const CHANNELS: usize> {
    pcm: Pcm<'a, CHANNELS>,
    source_hz: u32,
    root: u8,
    native_bpm: u16,
    slices: Option<&'a [Slice; 8]>,
}

impl<'a> Clip<'a> {
    /// Borrow signed little-endian mono PCM16. Reject partial samples,
    /// a zero source rate or a non-MIDI root.
    #[must_use]
    pub const fn from_pcm16le(bytes: &'a [u8], source_hz: u32, root: u8) -> Option<Self> {
        Self::interleaved(bytes, source_hz, root)
    }

    /// Borrow the data chunk of a mono IMA ADPCM WAV with 64-byte blocks.
    /// `frames` excludes encoder padding in the final block.
    #[cfg(feature = "ima-adpcm")]
    #[must_use]
    pub const fn from_ima_adpcm(
        bytes: &'a [u8],
        frames: u32,
        source_hz: u32,
        root: u8,
    ) -> Option<Self> {
        let (blocks, tail) = bytes.as_chunks::<64>();
        if !tail.is_empty() || blocks.len() as u64 != frames.div_ceil(ima::FRAMES) as u64 {
            return None;
        }
        let mut remaining = blocks;
        while let [block, rest @ ..] = remaining {
            if block[2] > 88 || block[3] != 0 {
                return None;
            }
            remaining = rest;
        }
        Self::new(Pcm::Ima { blocks, frames }, source_hz, root)
    }

    /// A published region of shared native-endian PCM16 recording memory.
    #[cfg(feature = "recording")]
    #[must_use]
    pub const fn from_shared_pcm16(
        samples: &'a [core::sync::atomic::AtomicI16],
        source_hz: u32,
        root: u8,
    ) -> Option<Self> {
        Self::new(Pcm::Shared(samples), source_hz, root)
    }

    /// Borrow losslessly bit-packed PCM1, validating all groups once. Can be used in a static bank.
    #[cfg(feature = "packed-pcm")]
    #[must_use]
    pub const fn from_pcm1(bytes: &'a [u8], source_hz: u32, root: u8) -> Option<Self> {
        Self::packed(bytes, source_hz, root, false)
    }

    /// Lossless second differences stored in PCM1. The sample and its first difference
    /// both start at zero every 128 frames. All predictor arithmetic wraps at 16 bits.
    #[cfg(feature = "packed-pcm")]
    #[must_use]
    pub const fn from_delta_pcm1(bytes: &'a [u8], source_hz: u32, root: u8) -> Option<Self> {
        Self::packed(bytes, source_hz, root, true)
    }

    #[cfg(feature = "packed-pcm")]
    const fn packed(bytes: &'a [u8], source_hz: u32, root: u8, predictive: bool) -> Option<Self> {
        let Some(clip) = fm1_assets::pcm::PackedPcm16::parse(bytes) else {
            return None;
        };
        Self::new(Pcm::Packed { clip, predictive }, source_hz, root)
    }
}

#[cfg(feature = "stereo")]
impl<'a> StereoClip<'a> {
    /// Borrow signed little-endian PCM, with left then right samples in each stereo frame.
    /// Reject incomplete frames, zero Hz or a non-MIDI root.
    #[must_use]
    pub const fn from_pcm16le(bytes: &'a [u8], source_hz: u32, root: u8) -> Option<Self> {
        Self::interleaved(bytes, source_hz, root)
    }
}

impl<'a, const CHANNELS: usize> ChannelClip<'a, CHANNELS> {
    const fn interleaved(bytes: &'a [u8], source_hz: u32, root: u8) -> Option<Self> {
        let Some(frames) = pcm16le_frames::<CHANNELS>(bytes) else {
            return None;
        };
        Self::new(Pcm::Raw(frames), source_hz, root)
    }

    const fn new(pcm: Pcm<'a, CHANNELS>, source_hz: u32, root: u8) -> Option<Self> {
        if source_hz == 0 || root > 127 {
            return None;
        }
        Some(Self {
            pcm,
            source_hz,
            root,
            native_bpm: 0,
            slices: None,
        })
    }

    /// Follow the transport by varying playback speed. Zero leaves a clip at its own tempo.
    #[must_use]
    pub const fn with_native_tempo(mut self, bpm: u16) -> Self {
        self.native_bpm = bpm;
        self
    }

    /// Assign eight one-shot pads. Slice mode always reserves the root for the whole clip.
    #[must_use]
    pub const fn with_slices(mut self, pads: &'a [Slice; 8]) -> Self {
        self.slices = Some(pads);
        self
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "The validated percentages limit both offsets to the nonempty u32 source range."
    )]
    fn region(
        self,
        key: u8,
        playback: Playback,
        trims: &SliceTrims,
    ) -> Option<core::ops::Range<u32>> {
        let frames = self.pcm.frames();
        let (start, end, trim) = if playback.mode == PlaybackMode::Slice {
            if key == self.root {
                return (frames != 0).then_some(0..frames);
            }
            let (i, pad) = self
                .slices?
                .iter()
                .enumerate()
                .find(|(_, p)| p.note == key)?;
            (pad.start, pad.end, trims[i])
        } else {
            (0, frames, [playback.start, playback.end])
        };
        if start >= end || end > frames {
            return None;
        }
        let span = u64::from(end - start);
        let begin = start + (span * u64::from(trim[0]) / 100) as u32;
        let end = start + (span * u64::from(trim[1])).div_ceil(100) as u32;
        Some(begin..end)
    }

    /// MIDI key at which the clip plays at its original speed.
    #[must_use]
    pub const fn root_note(self) -> u8 {
        self.root
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A 7-bit key difference spans at most eleven octaves. Both scaled clock terms and rounding fit u64."
    )]
    fn step(self, note: u8, output_hz: u32) -> u32 {
        let interval = i32::from(note) - i32::from(self.root);
        let octave = interval.div_euclid(12);
        let semitone = usize::try_from(interval.rem_euclid(12)).expect("one octave");
        let numerator =
            (u64::from(self.source_hz) * u64::from(SEMITONES[semitone])) << octave.max(0);
        let denominator = u64::from(output_hz) << (-octave).max(0);
        u32::try_from((numerator + denominator / 2) / denominator)
            .unwrap_or(u32::MAX)
            .max(1)
    }
}

/// How a strike plays its selected region.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackMode {
    /// Play the region once, including after key release.
    OneShot,
    /// Play the region once and fade out on key release.
    Gate,
    /// Repeat the region forwards until key release, then fade out.
    Loop,
    /// Play a mapped drum chop at the root pitch. A new hit chokes the previous slice.
    Slice,
}

/// Playback settings latched on the next strike.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Playback {
    /// Key and loop behavior.
    pub mode: PlaybackMode,
    /// Inclusive start of the region, in percent (0–99).
    pub start: u8,
    /// Exclusive end of the region, in percent (1–100, greater than start).
    pub end: u8,
    /// Linear fade for the default flat amplitude gate. Zero selects a 64-frame de-click.
    /// A shaped amplitude envelope uses its own ADSR release.
    pub release_ms: u8,
}

impl Playback {
    /// Play the full sample with a gated release.
    pub const INITIAL: Self = Self {
        mode: PlaybackMode::Gate,
        start: 0,
        end: 100,
        release_ms: 0,
    };
}

/// Frame-timed controls for a chromatic sample player.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PitchedMessage {
    /// Choose the clip for the next strike. Out-of-range indices are ignored.
    Select(u8),
    /// Configure the next strike. Invalid trim ranges are ignored.
    Playback(Playback),
    /// Trim each chop relative to its own source range. The root always plays the full clip.
    SliceTrims(SliceTrims),
    /// Set the selected clip's tone. Edits also affect its sounding voices.
    Timbre(Timbre),
    /// Transport BPM for tempo-tagged clips. Zero selects the recording's own tempo.
    Tempo(u16),
    /// Restart the selected clip at this pitch and strike velocity.
    NoteOn(Note),
    /// Release the matching gated or looped note.
    NoteOff(u8),
    /// Silence all voices immediately, including one-shot tails.
    Stop,
}

/// Four chromatic voices share the bank and stream independently into one mono outlet.
pub type PitchedSampler<'a> = ChannelSampler<'a, 1>;

/// Four chromatic voices with separate left and right signal outlets. The two
/// channels of a voice share its playhead, pitch, gate and amplitude envelope.
#[cfg(feature = "stereo")]
pub type StereoPitchedSampler<'a> = ChannelSampler<'a, 2>;

/// Polyphonic playback of a bank of clips of the same channel layout. Use
/// [`PitchedSampler`] for mono or `StereoPitchedSampler` (feature `stereo`)
/// for left and right outlets.
#[derive(Clone, Debug)]
pub struct ChannelSampler<'a, const CHANNELS: usize> {
    bank: &'a [ChannelClip<'a, CHANNELS>],
    selected: &'a ChannelClip<'a, CHANNELS>,
    #[cfg(feature = "recording")]
    recording: Option<ChannelClip<'a, CHANNELS>>,
    program: Timbre,
    playback: Playback,
    trims: SliceTrims,
    bpm: u16,
    output_hz: u32,
    period: f32,
    voices: [Voice<'a, CHANNELS>; POLYPHONY],
    // Oldest strike first. Rotate indices so live decoders and filters stay in place.
    order: [u8; POLYPHONY],
}

#[derive(Clone, Debug)]
struct Voice<'a, const CHANNELS: usize> {
    clip: &'a ChannelClip<'a, CHANNELS>,
    tone: VoiceTone<CHANNELS>,
    active: Playback,
    start: Cursor<'a, CHANNELS>,
    cursor: Cursor<'a, CHANNELS>,
    region_frames: u32,
    remaining: u32,
    current: Option<[i16; CHANNELS]>,
    next: Option<[i16; CHANNELS]>,
    step_whole: u32,
    step_fraction: u32,
    fraction: u32,
    gain: i32,
    note: u8,
    held: bool,
    envelope: u32,
    release_step: u32,
}

impl<'a, const CHANNELS: usize> ChannelSampler<'a, CHANNELS> {
    /// Start silent with the first clip selected and gate mode enabled.
    /// An empty bank or zero output rate returns `None`.
    #[must_use]
    pub fn new(bank: &'a [ChannelClip<'a, CHANNELS>], output_hz: u32) -> Option<Self> {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Audio sample rates are represented in Hz."
        )]
        let rate = output_hz as f32;
        Self::at_sample_rate(bank, rate)
    }

    /// Use the actual output clock in Hz, including its fractional part.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Validated positive clock, rounded for the original PCM playback and release rates."
    )]
    pub fn at_sample_rate(bank: &'a [ChannelClip<'a, CHANNELS>], rate: f32) -> Option<Self> {
        let clip = bank.first()?;
        if !rate.is_finite() || rate < 1.0 {
            return None;
        }
        let output_hz = (rate + 0.5) as u32;
        let period = 1.0 / rate;
        Some(Self {
            bank,
            selected: clip,
            #[cfg(feature = "recording")]
            recording: None,
            program: Timbre::DRY,
            playback: Playback::INITIAL,
            trims: FULL_SLICES,
            bpm: 0,
            output_hz,
            period,
            voices: core::array::from_fn(|_| Voice::new(clip, period)),
            order: [0, 1, 2, 3],
        })
    }

    /// Replace the last bank entry with a recorded take. Voices using that entry
    /// stop at this block boundary. Passing `None` restores its factory clip.
    #[cfg(feature = "recording")]
    pub fn replace_recording(&mut self, recording: Option<ChannelClip<'a, CHANNELS>>) {
        let Some(slot) = self.bank.last() else { return };
        for voice in &mut self.voices {
            if core::ptr::eq(voice.clip, slot) {
                voice.current = None;
            }
        }
        self.recording = recording;
    }

    fn source(&self, slot: &ChannelClip<'a, CHANNELS>) -> ChannelClip<'a, CHANNELS> {
        #[cfg(feature = "recording")]
        if let Some(take) = self.recording
            && self
                .bank
                .last()
                .is_some_and(|last| core::ptr::eq(last, slot))
        {
            return take;
        }
        *slot
    }

    fn apply(&mut self, message: PitchedMessage) {
        match message {
            PitchedMessage::Select(index) => {
                if let Some(clip) = self.bank.get(usize::from(index)) {
                    self.selected = clip;
                }
            }
            PitchedMessage::Playback(p) if p.start < p.end && p.end <= 100 => self.playback = p,
            PitchedMessage::Playback(_) => (),
            PitchedMessage::SliceTrims(trims) => {
                if trims.iter().all(|&[start, end]| start < end && end <= 100) {
                    self.trims = trims;
                }
            }
            PitchedMessage::Tempo(bpm) => {
                self.bpm = bpm;
                for i in 0..POLYPHONY {
                    let source = self.source(self.voices[i].clip);
                    let voice = &mut self.voices[i];
                    if voice.current.is_some() && source.native_bpm != 0 {
                        voice.update_step(source, self.output_hz, self.period, bpm);
                    }
                }
            }
            PitchedMessage::Timbre(program) => {
                self.program = program;
                for voice in &mut self.voices {
                    if voice.current.is_some() && core::ptr::eq(self.selected, voice.clip) {
                        voice.tone.configure(program, self.period);
                    }
                }
            }
            PitchedMessage::Stop => {
                for voice in &mut self.voices {
                    voice.current = None;
                }
            }
            PitchedMessage::NoteOff(note)
            | PitchedMessage::NoteOn(Note {
                number: note,
                velocity: 0,
            }) => {
                for voice in &mut self.voices {
                    if voice.current.is_some() && voice.note == note && voice.held {
                        voice.release(self.output_hz);
                    }
                }
            }
            PitchedMessage::NoteOn(note) if note.number < 128 => {
                let source = self.source(self.selected);
                let Some(region) = source.region(note.number, self.playback, &self.trims) else {
                    return;
                };
                if self.playback.mode == PlaybackMode::Slice {
                    for voice in &mut self.voices {
                        if core::ptr::eq(voice.clip, self.selected) {
                            voice.current = None;
                        }
                    }
                }
                let rank = self
                    .order
                    .iter()
                    .position(|&i| {
                        let v = &self.voices[usize::from(i)];
                        v.current.is_some() && v.note == note.number
                    })
                    .or_else(|| {
                        self.order
                            .iter()
                            .position(|&i| self.voices[usize::from(i)].current.is_none())
                    })
                    .or_else(|| {
                        self.order
                            .iter()
                            .position(|&i| !self.voices[usize::from(i)].held)
                    })
                    .unwrap_or(0);
                let slot = usize::from(self.order[rank]);
                self.order[rank..].rotate_left(1);
                let voice = &mut self.voices[slot];
                voice.clip = self.selected;
                voice.strike(
                    source,
                    note,
                    self.playback,
                    self.program,
                    self.period,
                    region,
                );
                voice.update_step(source, self.output_hz, self.period, self.bpm);
            }
            PitchedMessage::NoteOn(_) => (),
        }
    }

    fn render<S: FromSample<i16>>(
        &mut self,
        outputs: &mut [&mut [S]; CHANNELS],
        frames: core::ops::Range<usize>,
    ) {
        // The decoder and filter run only for voices that actually sound in this span.
        let mut active = self.voices.iter_mut().filter(|v| v.current.is_some());
        let Some(first) = active.next() else {
            for output in outputs {
                output[frames.clone()].fill_with(|| S::from_sample(0));
            }
            return;
        };
        let mut write = |i: usize, frame: [i16; CHANNELS]| {
            for (output, sample) in outputs.iter_mut().zip(frame) {
                output[i] = S::from_sample(sample);
            }
        };
        if active.next().is_none() {
            for i in frames {
                write(i, first.next_frame());
            }
            return;
        }
        for i in frames {
            let mut sums = [0i32; CHANNELS];
            for voice in &mut self.voices {
                for (sum, sample) in sums.iter_mut().zip(voice.next_frame()) {
                    #[allow(clippy::arithmetic_side_effects, reason = "Four PCM16 voices fit i32.")]
                    {
                        *sum += i32::from(sample);
                    }
                }
            }
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Saturate the wide mix once, after summing four PCM16 voices."
            )]
            let mixed = sums.map(|sum| sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16);
            write(i, mixed);
        }
    }
}

impl<'a, const CHANNELS: usize> Voice<'a, CHANNELS> {
    fn new(clip: &'a ChannelClip<'a, CHANNELS>, period: f32) -> Self {
        Self {
            clip,
            tone: VoiceTone::new(period),
            active: Playback::INITIAL,
            start: clip.pcm.cursor(),
            cursor: clip.pcm.cursor(),
            region_frames: 0,
            remaining: 0,
            current: None,
            next: None,
            step_whole: 0,
            step_fraction: 0,
            fraction: 0,
            gain: 0,
            note: 0,
            held: false,
            envelope: FULL_GAIN,
            release_step: 0,
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::arithmetic_side_effects,
        reason = "Playback speed is nonnegative, fixed-point fractions are less than one and MIDI intervals fit eleven octaves."
    )]
    fn update_step(
        &mut self,
        clip: ChannelClip<'_, CHANNELS>,
        output_hz: u32,
        period: f32,
        bpm: u16,
    ) {
        let key = if self.active.mode == PlaybackMode::Slice {
            clip.root
        } else {
            self.note
        };
        if clip.native_bpm == 0 {
            let step = clip.step(key, output_hz);
            self.step_whole = step >> FRAC_BITS;
            self.step_fraction = step << (32 - FRAC_BITS);
        } else {
            let interval = i32::from(key) - i32::from(clip.root);
            let index = usize::try_from(interval.rem_euclid(12)).expect("semitone");
            let octave = interval.div_euclid(12);
            let pitch =
                ((SEMITONES[index] << octave.max(0)) as f32) / ((ONE << (-octave).max(0)) as f32);
            let bpm = if bpm == 0 { clip.native_bpm } else { bpm };
            let speed = (clip.source_hz as f32 * period)
                * (f32::from(bpm) / f32::from(clip.native_bpm))
                * pitch;
            self.step_whole = speed as u32;
            self.step_fraction = ((speed - self.step_whole as f32) * 4_294_967_296.0) as u32;
        }
    }

    fn release(&mut self, output_hz: u32) {
        self.held = false;
        if matches!(
            self.active.mode,
            PlaybackMode::OneShot | PlaybackMode::Slice
        ) {
            return;
        }
        self.tone.release();
        if self.tone.uses_playback_release() {
            let frames = match self.active.release_ms {
                0 => 64,
                ms => u64::from(output_hz)
                    .saturating_mul(u64::from(ms))
                    .div_ceil(1000),
            };
            self.release_step = FULL_GAIN.div_ceil(frames.try_into().unwrap_or(u32::MAX));
        } else if self.tone.finished() {
            self.current = None;
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Valid trim percentages bound both offsets by the u32 source length."
    )]
    fn strike(
        &mut self,
        clip: ChannelClip<'a, CHANNELS>,
        note: Note,
        playback: Playback,
        program: Timbre,
        period: f32,
        region: core::ops::Range<u32>,
    ) {
        self.note = note.number;
        self.held = true;
        self.tone.strike(program, note, clip.root, period);
        self.gain = (i32::from(note.velocity.min(127)) << FRAC_BITS) / 127;
        self.release_step = 0;
        self.envelope = FULL_GAIN;
        self.fraction = 0;
        self.active = playback;
        let begin = region.start;
        self.region_frames = region.end - begin;
        self.start = clip.pcm.cursor();
        if begin != 0 {
            self.start.nth(begin - 1);
        }
        self.cursor = self.start.clone();
        self.remaining = self.region_frames;
        self.current = self.read(0);
        self.next = self.read(0);
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "A nonempty loop wraps before subtraction; skip then fits the remaining region."
    )]
    fn read(&mut self, mut skip: u32) -> Option<[i16; CHANNELS]> {
        if skip >= self.remaining {
            if self.active.mode != PlaybackMode::Loop || self.region_frames == 0 {
                self.remaining = 0;
                return None;
            }
            skip = (skip - self.remaining) % self.region_frames;
            self.remaining = self.region_frames;
            self.cursor = self.start.clone();
        }
        self.remaining -= skip + 1;
        self.cursor.nth(skip)
    }

    // The FM-1 would otherwise pass the window through a stack slot on
    // every sample. Keep its three fields local to the fused frame.
    #[inline(always)]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Only a step of at least two frames skips past both cached samples."
    )]
    fn playhead(&mut self) -> Window<CHANNELS> {
        // Snapshot before moving. At the last frame of a chop, read()
        // supplied the loop start or None. Interpolate toward silence at
        // a one-shot boundary, never into the following chop.
        let window = Window {
            first: self.current.unwrap_or([0; CHANNELS]),
            next: self.next.unwrap_or([0; CHANNELS]),
            fraction: self.fraction,
        };

        // A carry out of the Q32 fraction adds one whole source frame.
        // A unit step reuses the lookahead. For larger steps the decoder
        // is already two frames ahead of the sample we just captured.
        let (phase, carry) = self.fraction.overflowing_add(self.step_fraction);
        let advance = self.step_whole.saturating_add(u32::from(carry));
        self.fraction = phase;
        if advance != 0 {
            self.current = if advance == 1 {
                self.next
            } else {
                self.read(advance - 2)
            };
            self.next = self.read(0);
        }
        window
    }

    fn velocity(&self, frame: [i16; CHANNELS]) -> [i16; CHANNELS] {
        scale(frame, self.gain)
    }

    fn fade(&mut self, frame: [i16; CHANNELS]) -> [i16; CHANNELS] {
        if self.release_step == 0 {
            return frame;
        }

        // Convert Q24 to Q15 before subtracting the step. The first
        // released frame still gets the full gain of the held note.
        let gain = (self.envelope >> (24 - FRAC_BITS)).cast_signed();
        self.envelope = self.envelope.saturating_sub(self.release_step);
        if self.envelope == 0 {
            self.current = None;
        }
        scale(frame, gain)
    }

    fn next_frame(&mut self) -> [i16; CHANNELS] {
        // The last window may retire the playhead. Finish that frame,
        // then leave the decoder, envelopes, and filter idle together.
        if self.current.is_none() {
            return [0; CHANNELS];
        }
        let out = include!(concat!(env!("OUT_DIR"), "/voice.rs"));
        if self.tone.finished() {
            self.current = None;
        }
        out
    }
}

impl<S: FromSample<i16>, const CHANNELS: usize> Process<PitchedMessage, S>
    for ChannelSampler<'_, CHANNELS>
{
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; CHANNELS]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, PitchedMessage, S>) {
        let outputs = cx
            .outputs
            .first_chunk_mut::<CHANNELS>()
            .expect("sampler signal outlets");
        let mut start = 0;
        for event in cx.events {
            self.render(outputs, start..event.frame);
            self.apply(event.message);
            start = event.frame;
        }
        self.render(outputs, start..cx.frames);
    }
}

//! Predominant major or minor key of a stereo recording.
//!
//! The detector folds spectral peaks across octaves. Each tonal window has a
//! bounded vote to limit the influence of loud kicks and percussive intros.
//! The same fixed workspace serves a file decoder and a live PCM source.

mod spectrum;

use crate::{Analyzer, FRAME_BYTES, SAMPLE_RATE};
use spectrum::Spectrum;

/// Tonal mode represented on the Camelot wheel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Major (outer ring, B).
    Major,
    /// Minor (inner ring, A).
    Minor,
}

/// Display notation for a key, independent of how a track was tagged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum KeyType {
    /// Camelot wheel number and ring, e.g. `4A`.
    #[default]
    Camelot,
    /// Pitch name with an `m` suffix for minor, e.g. `Fm`.
    Standard,
}

impl KeyType {
    /// Format a musical key in the selected notation.
    #[must_use]
    pub const fn label(self, key: Key) -> &'static str {
        match self {
            Self::Camelot => key.camelot(),
            Self::Standard => key.traditional(),
        }
    }
}

/// A chromatic tonic and a mode, independent of display notation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key {
    tonic: u8,
    mode: Mode,
}

impl Key {
    /// Construct a key from a pitch class (C = 0 through B = 11) and mode.
    #[must_use]
    pub const fn new(tonic: u8, mode: Mode) -> Option<Self> {
        if tonic < 12 {
            Some(Self { tonic, mode })
        } else {
            None
        }
    }

    /// Chromatic pitch class, counting semitones from C.
    #[must_use]
    pub const fn tonic(self) -> u8 {
        self.tonic
    }

    /// Major or minor.
    #[must_use]
    pub const fn mode(self) -> Mode {
        self.mode
    }

    /// Read a Camelot or Open Key label, or a major/minor note name, from a catalog or file tag.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Pitch classes and wheel positions are bounded to 0 through 11."
    )]
    pub fn from_label(label: &str) -> Option<Self> {
        let label = label.trim();
        if label.starts_with(|c: char| c.is_ascii_digit()) {
            let (number, ring) = label.split_at_checked(label.len().checked_sub(1)?)?;
            let position = number
                .parse::<u8>()
                .ok()?
                .checked_sub(1)
                .filter(|n| *n < 12)?;
            // Both wheels advance a perfect fifth per step. Their first keys differ.
            let (first, mode) = match ring.as_bytes() {
                b"A" | b"a" => (8, Mode::Minor),
                b"B" | b"b" => (11, Mode::Major),
                b"m" | b"M" => (9, Mode::Minor),
                b"d" | b"D" => (0, Mode::Major),
                _ => return None,
            };
            return Self::new((first + position * 7) % 12, mode);
        }
        let mut chars = label.chars();
        let tonic: u8 = match chars.next()?.to_ascii_uppercase() {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let rest = chars.as_str();
        let (tonic, suffix) = if let Some(s) = rest.strip_prefix(['#', '♯']) {
            ((tonic + 1) % 12, s)
        } else if let Some(s) = rest.strip_prefix(['b', '♭']) {
            ((tonic + 11) % 12, s)
        } else {
            (tonic, rest)
        };
        let suffix = suffix.trim();
        let mode = if suffix == "m"
            || suffix.eq_ignore_ascii_case("min")
            || suffix.eq_ignore_ascii_case("minor")
        {
            Mode::Minor
        } else if suffix.is_empty()
            || suffix == "M"
            || suffix.eq_ignore_ascii_case("maj")
            || suffix.eq_ignore_ascii_case("major")
        {
            Mode::Major
        } else {
            return None;
        };
        Some(Self { tonic, mode })
    }

    /// Zero-based position in Camelot order: 1A, 1B, 2A, 2B, through 12B.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The tonic is a pitch class in 0..12."
    )]
    pub const fn camelot_index(self) -> usize {
        // A perfect fifth advances one sector. C minor is 5A and C major is 8B.
        let (offset, ring) = match self.mode {
            Mode::Minor => (4, 0),
            Mode::Major => (7, 1),
        };
        2 * ((7 * self.tonic as usize + offset) % 12) + ring
    }

    /// Camelot label in static storage, e.g. `8A` for A minor.
    #[must_use]
    pub const fn camelot(self) -> &'static str {
        const LABELS: [&str; 24] = [
            "1A", "1B", "2A", "2B", "3A", "3B", "4A", "4B", "5A", "5B", "6A", "6B", "7A", "7B",
            "8A", "8B", "9A", "9B", "10A", "10B", "11A", "11B", "12A", "12B",
        ];
        LABELS[self.camelot_index()]
    }

    /// Traditional pitch name with an `m` suffix for minor, e.g. `Am` or `Eb`.
    #[must_use]
    pub const fn traditional(self) -> &'static str {
        const MAJOR: [&str; 12] = [
            "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
        ];
        const MINOR: [&str; 12] = [
            "Cm", "C#m", "Dm", "D#m", "Em", "Fm", "F#m", "Gm", "G#m", "Am", "Bbm", "Bm",
        ];
        match self.mode {
            Mode::Major => MAJOR[self.tonic as usize],
            Mode::Minor => MINOR[self.tonic as usize],
        }
    }
}

// Three bins per semitone allow a recording slightly sharp or flat of A440
// to establish its own tuning. Bass contributes a separate vote for tonic.
#[derive(Debug)]
struct Chroma {
    notes: [u64; 36],
    bass: [u64; 36],
}

impl Chroma {
    const EMPTY: Self = Self {
        notes: [0; 36],
        bass: [0; 36],
    };
}

/// Streaming key analysis of consecutive stereo PCM16 frames. Storage is
/// inline and independent of clip duration. Keep one instance per recording.
#[derive(Debug)]
pub struct KeyDetector {
    spectrum: Spectrum,
    chroma: Chroma,
    windows: u64,
    estimate: Option<Key>,
}

impl Default for KeyDetector {
    fn default() -> Self {
        Self::new(SAMPLE_RATE).expect("supported desktop PCM rate")
    }
}

impl KeyDetector {
    /// Start at the actual PCM rate, from 8 through 192 kHz inclusive.
    #[must_use]
    pub const fn new(rate: u32) -> Option<Self> {
        if rate < 8_000 || rate > 192_000 {
            return None;
        }
        Some(Self {
            spectrum: Spectrum::new(rate),
            chroma: Chroma::EMPTY,
            windows: 0,
            estimate: None,
        })
    }

    /// Predominant key over the analyzed prefix. Insufficient or ambiguous
    /// pitch evidence yields `None`, including at the end of the recording.
    #[must_use]
    pub const fn estimate(&self) -> Option<Key> {
        self.estimate
    }

    /// Consume one frame at the configured rate, preserving both channels.
    pub fn push_frame(&mut self, frame: [i16; 2]) {
        if self.spectrum.push(frame) {
            self.collect();
        }
    }

    fn collect(&mut self) {
        if self.spectrum.accumulate(&mut self.chroma) {
            self.windows = self.windows.saturating_add(1);
            if self.windows.is_multiple_of(8) {
                self.estimate = self.score();
            }
        }
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_precision_loss,
        reason = "Tuning votes and three-bin sums stay below the Q16 total for any supported clip. Only relative pitch weights need f32 precision."
    )]
    fn score(&self) -> Option<Key> {
        if self.windows < 8 {
            return None;
        }
        let mut tuning = [0u64; 3];
        for note in self.chroma.notes.as_chunks::<3>().0 {
            for (sum, v) in tuning.iter_mut().zip(note) {
                *sum += v;
            }
        }
        let offset = if tuning[1] > tuning[0] && tuning[1] > tuning[2] {
            1
        } else if tuning[2] > tuning[0] {
            35
        } else {
            0
        };
        let fold = |bins: &[u64; 36]| -> [f32; 12] {
            core::array::from_fn(|i| {
                let center = 3 * i + offset;
                (bins[(center + 35) % 36] + bins[center % 36] + bins[(center + 1) % 36]) as f32
            })
        };
        let notes = fold(&self.chroma.notes);
        let bass = fold(&self.chroma.bass);
        Key::from_chroma(&notes, &bass)
    }
}

impl Key {
    /// Score pitch-class weights from a host's own spectral analyzer.
    /// Both arrays run from C through B and use the same nonnegative
    /// units. Each `notes` weight includes the corresponding `bass`
    /// contribution. Invalid or ambiguous profiles return `None`.
    #[must_use]
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "Pitch indices wrap within the chroma. Nonnegative window shares fit Q24, and their integer square roots fit exactly in f32."
    )]
    pub fn from_chroma(notes: &[f32; 12], bass: &[f32; 12]) -> Option<Self> {
        let total: f32 = notes.iter().sum();
        if total <= 0.
            || !total.is_finite()
            || !notes.iter().zip(bass).all(|(&n, &b)| b >= 0. && b <= n)
        {
            return None;
        }

        // A club mix often puts most of its energy into a kick and bassline.
        // Give bass its own say about the tonic. Compress the remaining pitch
        // evidence so quieter chord tones can distinguish major from minor.
        let harmony: [f32; 12] = core::array::from_fn(|i| {
            let share = (notes[i] - 0.9 * bass[i]).max(0.) / total;
            ((share * 16_777_216.) as u32).isqrt() as f32
        });
        let mass: f32 = harmony.iter().sum();
        let floor = harmony.iter().copied().fold(f32::INFINITY, f32::min);
        let contrast = mass - 12. * floor;
        // Tonic, third and fifth identify the tonic triad. Other diatonic
        // notes support the mode with less weight. Both profiles have the
        // same total weight, so uniform chroma gives every key the same score.
        const MAJOR: [f32; 12] = [1., 0., 0.25, 0., 0.65, 0.4, 0., 0.75, 0., 0.25, 0., 0.2];
        const MINOR: [f32; 12] = [1., 0., 0.25, 0.65, 0., 0.4, 0., 0.75, 0.2, 0., 0.25, 0.];
        let mut best = 0.;
        let mut runner_up = 0.;
        let mut winner = None;
        for tonic in 0..12u8 {
            let root = usize::from(tonic);
            for (mode, profile) in [(Mode::Major, &MAJOR), (Mode::Minor, &MINOR)] {
                let mut score = 0.30 * mass * (bass[root] / total);
                for (interval, weight) in profile.iter().enumerate() {
                    score += weight * harmony[(root + interval) % 12];
                }
                if score > best {
                    runner_up = best;
                    best = score;
                    winner = Some(Key { tonic, mode });
                } else if score > runner_up {
                    runner_up = score;
                }
            }
        }
        // A drone or open fifth fits both modes. Broadband percussion fits
        // many tonics. Neither should be given a wheel position by a tie-break.
        // The uniform profile scores 3.5 / 12. Require an additional 0.09
        // of the window mass and a clear winner relative to the tonal contrast.
        winner.filter(|_| best > (3.5 / 12. + 0.09) * mass && best - runner_up > 0.004 * contrast)
    }
}

impl Analyzer for KeyDetector {
    fn process(&mut self, pcm: &[u8]) {
        let (frames, tail) = pcm.as_chunks::<FRAME_BYTES>();
        debug_assert!(tail.is_empty(), "analysis requires complete stereo frames");
        for &[a, b, c, d] in frames {
            self.push_frame([i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]);
        }
    }

    fn finish(&mut self) {
        if self.spectrum.pad_tail() {
            self.collect();
        }
        self.estimate = self.score();
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, KeyType, Mode};

    #[test]
    fn both_notations_round_trip_every_key_and_default_to_camelot() {
        assert_eq!(KeyType::default(), KeyType::Camelot);
        let fm = Key::from_label("Fm").expect("F minor");
        assert_eq!(KeyType::default().label(fm), "4A");
        assert_eq!(KeyType::Standard.label(fm), "Fm");
        for tonic in 0..12 {
            for mode in [Mode::Major, Mode::Minor] {
                let key = Key::new(tonic, mode).expect("pitch class");
                for notation in [KeyType::Camelot, KeyType::Standard] {
                    assert_eq!(Key::from_label(notation.label(key)), Some(key));
                }
            }
        }
    }

    #[test]
    fn chroma_requires_finite_weights_and_bass_contained_in_notes() {
        let mut notes = [0.; 12];
        let mut bass = [0.; 12];
        assert!(Key::from_chroma(&notes, &bass).is_none());

        for i in [0, 4, 7] {
            notes[i] = 1.;
        }
        assert_eq!(
            Key::from_chroma(&notes, &bass).map(Key::traditional),
            Some("C")
        );
        for invalid in [f32::NAN, f32::INFINITY, -1., 2.] {
            bass[0] = invalid;
            assert!(Key::from_chroma(&notes, &bass).is_none());
        }
        bass[0] = 0.;
        for invalid in [f32::NAN, f32::INFINITY, -1.] {
            notes[1] = invalid;
            assert!(Key::from_chroma(&notes, &bass).is_none());
        }
    }
}

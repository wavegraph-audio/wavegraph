//! Audition an entire slot before promoting it to ordinary session edits.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Patterns have at most 64 steps; scale and MIDI arithmetic is bounded below."
)]
use super::{
    edit::{Address, Edits},
    pattern::{Clip, STEPS},
};
use crate::{instrument::Part, panel::Channel};
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use wavegraph_909::Voice;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Scale,
    Approach,
    Rhythm,
    Mutate,
    Free,
}

impl Mode {
    const MELODIC: &[Self] = &[
        Self::Scale,
        Self::Approach,
        Self::Rhythm,
        Self::Mutate,
        Self::Free,
    ];
    const DRUM: &[Self] = &[Self::Scale, Self::Mutate, Self::Free];

    pub(crate) fn name(self, part: Part) -> &'static str {
        match self {
            Self::Free => "FREE",
            Self::Mutate => "MUTATE",
            _ if part.is_kit() => "GROOVE",
            Self::Scale => "IN KEY",
            Self::Approach => "CHROMATIC",
            Self::Rhythm => "SAME RHYTHM",
        }
    }
}

const SCALES: &[(&str, &[u8])] = &[
    ("MINOR", &[0, 2, 3, 5, 7, 8, 10]),
    ("MAJOR", &[0, 2, 4, 5, 7, 9, 11]),
    ("DORIAN", &[0, 2, 3, 5, 7, 9, 10]),
    ("PHRYGIAN", &[0, 1, 3, 5, 7, 8, 10]),
    ("MIN PENT", &[0, 3, 5, 7, 10]),
    ("HARM MIN", &[0, 2, 3, 5, 7, 8, 11]),
];
const ROOTS: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Options {
    pub(crate) mode: Mode,
    root: u8,
    scale: u8,
    pub(crate) density: u8,
}

fn turn(index: u8, delta: i8, count: usize) -> u8 {
    u8::try_from(
        (i16::from(index) + i16::from(delta)).rem_euclid(i16::try_from(count).expect("short list")),
    )
    .expect("wrapped index")
}

impl Options {
    pub(crate) const INITIAL: Self = Self {
        mode: Mode::Scale,
        root: 2,
        scale: 0,
        density: 65,
    };

    pub(crate) fn pitched(self, part: Part) -> bool {
        !part.is_kit() && self.mode != Mode::Free
    }

    pub(crate) fn set_root(&mut self, pitch: u8) {
        self.root = pitch % 12;
    }
    pub(crate) fn is_root(self, pitch: u8) -> bool {
        self.root == pitch % 12
    }

    pub(crate) fn root_name(self) -> &'static str {
        ROOTS[usize::from(self.root)]
    }
    pub(crate) fn scale_name(self) -> &'static str {
        SCALES[usize::from(self.scale)].0
    }

    pub(crate) fn turn(&mut self, part: Part, [mode, root, scale, density]: [i8; 4]) {
        if [mode, root, scale, density] == [0; 4]
            && !(part.is_kit() && matches!(self.mode, Mode::Approach | Mode::Rhythm))
        {
            return;
        }
        let modes = if part.is_kit() {
            Mode::DRUM
        } else {
            Mode::MELODIC
        };
        let index = modes.iter().position(|&m| m == self.mode).unwrap_or(0);
        self.mode = modes[usize::from(turn(
            u8::try_from(index).expect("five modes"),
            mode,
            modes.len(),
        ))];
        if self.pitched(part) {
            self.root = turn(self.root, root, ROOTS.len());
            self.scale = turn(self.scale, scale, SCALES.len());
        }
        if self.mode != Mode::Rhythm {
            self.density = self
                .density
                .saturating_add_signed(density.saturating_mul(5))
                .min(100);
        }
    }
}

/// In a kit, the low byte is a voice mask. In a melody it is a MIDI pitch.
/// Velocity zero is a written rest; the high bit requests a 303 slide.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Packed(pub(super) u16);
impl Packed {
    // A rest cannot hold its gate. Reserve that combination for an untouched step.
    const INHERIT: Self = Self(0x0080);
    const REST: Self = Self(0);

    fn note(pitch: u8, velocity: u8, slide: bool) -> Self {
        Self(u16::from_le_bytes([
            pitch,
            velocity | (u8::from(slide) << 7),
        ]))
    }

    pub(super) fn replacement(self) -> Option<Self> {
        (self != Self::INHERIT).then_some(self)
    }

    fn sounds(self) -> bool {
        self != Self::INHERIT && self.0 >> 8 != 0
    }
}

/// Only the panel writes. The player and display may read across a publish or
/// cancellation, so the stamp also distinguishes reuse of the same buffer.
pub(super) struct Preview {
    stamp: AtomicU32,
    banks: [[AtomicU16; STEPS]; 2],
}

impl Preview {
    // The low word holds the address of bar zero with bit 0 selecting the
    // preview buffer. Bit 2 distinguishes slots 15 and 16 in the bank.
    const SLOT_MASK: u32 = 0xfffe;

    fn slot_id(at: Address) -> u16 {
        Address { bar: 0, ..at }.bar_id()
    }

    pub(super) const fn new() -> Self {
        Self {
            stamp: AtomicU32::new(0),
            banks: [const { [const { AtomicU16::new(0) }; STEPS] }; 2],
        }
    }

    fn publish(&self, target: u16) {
        let old = self.stamp.load(Ordering::Relaxed);
        self.stamp.store(
            (old.wrapping_add(1 << 16) & 0xffff_0000) | u32::from(target),
            Ordering::Release,
        );
    }

    pub(super) fn clear(&self) {
        let stamp = self.stamp.load(Ordering::Relaxed);
        if stamp & Self::SLOT_MASK != 0 {
            self.publish(u16::from(stamp & 1 != 0));
        }
    }

    fn active(&self, stamp: u32, at: Address) -> Option<&[AtomicU16; STEPS]> {
        (stamp & Self::SLOT_MASK == u32::from(Self::slot_id(at)))
            .then(|| &self.banks[(stamp & 1) as usize])
    }

    /// The panel is the sole writer and keeps this bank selected throughout a keep.
    pub(super) fn current(&self, at: Address) -> Option<&[AtomicU16; STEPS]> {
        self.active(self.stamp.load(Ordering::Acquire), at)
    }

    pub(super) fn get(&self, at: Address) -> Option<Packed> {
        let index = usize::from(at.bar) * 16 + usize::from(at.step);
        let stamp = self.stamp.load(Ordering::Acquire);
        let packed = self.active(stamp, at)?[index].load(Ordering::Relaxed);
        let latest = self.stamp.load(Ordering::Acquire);
        if latest == stamp {
            Packed(packed).replacement()
        } else {
            Packed(self.active(latest, at)?[index].load(Ordering::Relaxed)).replacement()
        }
    }
}

struct Random(u32);

impl Random {
    // A roll draws from several distributions. Share the PRNG in application flash.
    #[inline(never)]
    fn below(&mut self, bound: u8) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        // Scale the high sixteen bits with a native-width multiply.
        u8::try_from(((self.0 >> 16) * u32::from(bound)) >> 16).expect("scaled below bound")
    }

    fn chance(&mut self, percent: u8) -> bool {
        self.below(100) < percent
    }
}

/// Build one sixteenth per completed panel sweep, outside the audio worker.
/// All four bars switch to the finished audition with one release store.
pub(crate) struct Roll {
    options: Options,
    rng: Random,
    motif: [u8; 4],
    clip: Clip,
    at: Address,
    bank: u8,
    index: u8,
    pub(crate) keep: bool,
}

impl Roll {
    pub(crate) fn new(options: Options, seed: u32, at: Address, clip: Clip, edits: &Edits) -> Self {
        let mut rng = Random(seed.max(1));
        let degrees = SCALES[usize::from(options.scale)].1;
        let motif =
            core::array::from_fn(|_| rng.below(u8::try_from(degrees.len()).expect("scale length")));
        let bank = u8::from(edits.preview.stamp.load(Ordering::Relaxed) & 1 == 0);
        Self {
            options,
            rng,
            motif,
            clip,
            at,
            bank,
            index: 0,
            keep: false,
        }
    }

    pub(crate) fn bars(&self) -> u8 {
        self.clip.bars
    }

    fn melody(&mut self, edits: &Edits, at: Address) -> Packed {
        let options = self.options;
        let on = if options.mode == Mode::Rhythm {
            edits.has_hit(&self.clip, at, None)
        } else {
            self.rng.chance(options.density)
        };
        if !on {
            return Packed::REST;
        }
        if options.mode == Mode::Free {
            return Packed::note(
                self.rng.below(128),
                1 + self.rng.below(127),
                at.part == Part::Bass && self.index != 0 && self.rng.chance(50),
            );
        }
        let scale = SCALES[usize::from(options.scale)].1;
        let base = match (at.part, at.channel) {
            (Part::Bass, Channel::Two) => 48,
            (Part::Bass | Part::Mono, _) => 36,
            _ => 60,
        } + options.root;
        // Reprise the four-step motif with occasional substitutions. Beat one
        // returns to the tonic; the other beats can lean on the fifth.
        let phase = usize::from(at.step % 4);
        let interval = if at.step == 0 {
            0
        } else if phase == 0 && self.rng.chance(65) {
            7
        } else if self.rng.chance(25) {
            scale[usize::from(
                self.rng
                    .below(u8::try_from(scale.len()).expect("scale length")),
            )]
        } else {
            scale[usize::from(self.motif[phase])]
        };
        let octave = if at.step != 0 && self.rng.chance(18) {
            12
        } else {
            0
        };
        let accent = self.rng.chance(if phase == 0 { 75 } else { 22 });
        let velocity = (if accent { 103 } else { 65 }) + self.rng.below(24);
        Packed::note(
            base + interval + octave,
            velocity,
            at.part == Part::Bass && at.step != 0 && self.rng.chance(22),
        )
    }

    fn drums(&mut self, at: Address) -> Packed {
        let mut mask = 0;
        for &voice in at.part.pads() {
            let beat = at.step % 4;
            let weight = match voice {
                Voice::Kick if beat == 0 => 100,
                Voice::Snare | Voice::Clap if at.step % 8 == 4 => 100,
                Voice::ClosedHat if beat == 2 => 100,
                Voice::ClosedHat if beat == 0 => 65,
                Voice::OpenHat if beat == 2 => 32,
                Voice::Ride if beat == 0 => 25,
                _ => 12,
            };
            let density = self.options.density;
            let chance = if self.options.mode == Mode::Free {
                density
            } else if weight == 100 {
                density.saturating_mul(2).min(100)
            } else {
                u8::try_from((u16::from(density) * weight) / 100).expect("percentage")
            };
            if self.rng.chance(chance) {
                mask |= 1 << voice as usize;
            }
        }
        if self.options.mode != Mode::Free && mask & (1 << Voice::OpenHat as usize) != 0 {
            mask &= !(1 << Voice::ClosedHat as usize);
        }
        if mask == 0 {
            return Packed::REST;
        }
        let velocity = if self.options.mode == Mode::Free {
            1 + self.rng.below(127)
        } else if at.step.is_multiple_of(4) {
            103 + self.rng.below(25)
        } else {
            66 + self.rng.below(38)
        };
        Packed::note(mask, velocity, false)
    }

    pub(crate) fn advance(&mut self, edits: &Edits) -> bool {
        let at = Address {
            bar: self.index / 16,
            step: self.index % 16,
            ..self.at
        };
        let keep = self.options.mode == Mode::Mutate && !self.rng.chance(25);
        let packed = if keep {
            edits.preview.get(at).unwrap_or(Packed::INHERIT)
        } else if at.part.is_kit() {
            self.drums(at)
        } else {
            self.melody(edits, at)
        };
        let bank = &edits.preview.banks[usize::from(self.bank)];
        let mut packed = packed;
        if self.index != 0 && at.part == Part::Bass && !keep && packed.0 & 0x8000 != 0 {
            let previous = &bank[usize::from(self.index - 1)];
            let last = Packed(previous.load(Ordering::Relaxed));
            if last.sounds() {
                previous.store(last.0 | 0x80, Ordering::Relaxed);
            } else {
                packed.0 &= 0x7fff;
            }
        }
        if self.options.mode == Mode::Approach
            && !at.part.is_kit()
            && packed.sounds()
            && self.index != 0
            && at.step.is_multiple_of(4)
            && self.rng.chance(75)
        {
            let previous = &bank[usize::from(self.index - 1)];
            let last = Packed(previous.load(Ordering::Relaxed));
            if last.sounds() {
                let [dest, _] = packed.0.to_le_bytes();
                let [flags, velocity] = last.0.to_le_bytes();
                let lower = dest - 1;
                let scale = SCALES[usize::from(self.options.scale)].1;
                let pitch = if scale.contains(&((lower - self.options.root) % 12)) {
                    dest + 1
                } else {
                    lower
                };
                previous.store(
                    u16::from_le_bytes([pitch | (flags & 0x80), velocity]),
                    Ordering::Relaxed,
                );
            }
        }
        bank[usize::from(self.index)].store(packed.0, Ordering::Relaxed);
        self.index += 1;
        if self.index != self.clip.bars * 16 {
            return false;
        }
        edits
            .preview
            .publish(Preview::slot_id(self.at) | u16::from(self.bank));
        true
    }
}

#[cfg(test)]
mod tests;

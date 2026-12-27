//! Independent Mono and Poly programs per strip. The faders, encoder rings,
//! and audio voice all read the same detents. Selecting the filter source
//! changes the edit target without copying one envelope over the other.

use core::fmt::Write as _;
use heapless::String;
use wavegraph_monosynth::{
    Adsr, FilterEnvelopeSource, PwmRate, Waveform,
    controls::{CUTOFF_HZ, INITIAL_AMP, MAX_CUTOFF_STEP, Stage, WAVEFORMS},
};
use wavegraph_polysynth::{Message, Polysynth};
use wavegraph_voices::SubtractiveVoice;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Page {
    Tone,
    Amp,
    Filter,
}

impl Page {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Tone => Self::Amp,
            Self::Amp => Self::Filter,
            Self::Filter => Self::Tone,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Patch {
    wave: u8,
    cutoff: u8,
    depth: u8,
    shape: u8,
    rate: PwmRate,
    amp: Adsr,
    filter: Adsr,
    pub(crate) shared: bool,
}

pub(crate) fn envelope_value(env: Adsr, i: usize) -> String<12> {
    let mut out = String::new();
    let time = |s: &mut String<12>, us: u32| {
        if us.is_multiple_of(1000) {
            write!(s, "{} ms", us / 1000)
        } else {
            write!(s, "{}.{} ms", us / 1000, (us % 1000) / 100)
        }
    };
    match Stage::ALL[i] {
        Stage::Attack => time(&mut out, env.attack_us),
        Stage::Decay => time(&mut out, env.decay_us),
        Stage::Sustain => write!(out, "{}%", env.sustain_percent),
        Stage::Release => time(&mut out, env.release_us),
    }
    .expect("at most eight display characters");
    out
}

impl Patch {
    pub(crate) fn initial() -> Self {
        Self {
            wave: 3,
            cutoff: 42,
            depth: 35,
            shape: 72,
            rate: PwmRate::from_tenths_hz(16),
            amp: INITIAL_AMP,
            filter: Adsr {
                attack_us: 25_000,
                decay_us: 400_000,
                sustain_percent: 28,
                release_us: 200_000,
            },
            shared: false,
        }
    }

    /// Start with a gently closing saw and a release long enough for
    /// successive keys on the factory sequence to ring into one another.
    pub(crate) fn poly() -> Self {
        Self {
            wave: 2,
            cutoff: 38,
            depth: 48,
            shape: 18,
            amp: Adsr {
                attack_us: 12_000,
                decay_us: 320_000,
                sustain_percent: 65,
                release_us: 500_000,
            },
            filter: Adsr {
                attack_us: 5_000,
                decay_us: 500_000,
                sustain_percent: 24,
                release_us: 400_000,
            },
            ..Self::initial()
        }
    }

    pub(crate) fn wave_name(self) -> &'static str {
        WAVEFORMS[usize::from(self.wave)].1.trim_end_matches(' ')
    }

    fn waveform(self) -> Waveform {
        WAVEFORMS[usize::from(self.wave)].0
    }

    fn cutoff_hz(self) -> u16 {
        CUTOFF_HZ[usize::from(self.cutoff)]
    }

    pub(crate) fn envelope(self, page: Page) -> Adsr {
        if page == Page::Filter && !self.shared {
            self.filter
        } else {
            self.amp
        }
    }

    pub(crate) fn selector(self, page: Page) -> (u8, u8) {
        if page == Page::Filter {
            (u8::from(!self.shared), 1)
        } else {
            (self.wave, 3)
        }
    }

    pub(crate) fn select(&mut self, page: Page, index: u8) {
        if page == Page::Filter {
            self.shared = index == 0;
        } else {
            self.wave = index.min(3);
        }
    }

    /// A disabled PWM control retains its last setting until square returns.
    pub(crate) fn position(self, page: Page, i: usize) -> Option<(u8, u8)> {
        if page != Page::Tone {
            return Some(Stage::ALL[i].position(self.envelope(page)));
        }
        match i {
            0 => Some((self.cutoff, MAX_CUTOFF_STEP)),
            1 => Some((self.depth, 100)),
            2 => Some((self.shape, 100)),
            3 if self.waveform() == Waveform::Square => {
                Some((self.rate.index(), PwmRate::MAX_INDEX))
            }
            _ => None,
        }
    }

    pub(crate) fn set(&mut self, page: Page, i: usize, value: u8) {
        if page == Page::Tone {
            match i {
                0 => self.cutoff = value.min(MAX_CUTOFF_STEP),
                1 => self.depth = value.min(100),
                2 => self.shape = value.min(100),
                3 if self.waveform() == Waveform::Square => {
                    let steps = i8::try_from(value.min(PwmRate::MAX_INDEX)).expect("PWM detent");
                    self.rate = PwmRate::OFF.turn(steps);
                }
                _ => {}
            }
        } else {
            let env = if page == Page::Filter && !self.shared {
                &mut self.filter
            } else {
                &mut self.amp
            };
            Stage::ALL[i].set(env, value);
        }
    }

    pub(crate) fn label(self, page: Page, i: usize) -> &'static str {
        if page != Page::Tone {
            return ["ATTACK", "DECAY", "SUSTAIN", "RELEASE"][i];
        }
        let moving = self.waveform() == Waveform::Square && self.rate != PwmRate::OFF;
        [
            "CUTOFF",
            "VCF ENV",
            if moving { "PWM AMT" } else { "SHAPE" },
            "PWM RATE",
        ][i]
    }

    pub(crate) fn value(self, page: Page, i: usize) -> String<12> {
        let mut out = String::new();
        if page == Page::Tone {
            match i {
                0 => write!(out, "{} Hz", self.cutoff_hz()),
                1 => write!(out, "{}%", self.depth),
                2 => write!(out, "{}%", self.shape),
                _ if self.waveform() != Waveform::Square => out.write_str("SQR ONLY"),
                _ if self.rate == PwmRate::OFF => out.write_str("OFF"),
                _ => {
                    let rate = self.rate.tenths_hz();
                    write!(out, "{}.{} Hz", rate / 10, rate % 10)
                }
            }
        } else {
            return envelope_value(self.envelope(page), i);
        }
        .expect("at most eight display characters");
        out
    }

    pub(crate) fn apply(self, voice: &mut SubtractiveVoice<'_>) {
        self.update(None, |message| voice.apply(message));
    }

    pub(crate) fn apply_changes(self, before: Self, voice: &mut SubtractiveVoice<'_>) {
        self.update(Some(before), |message| voice.apply(message));
    }

    pub(crate) fn apply_poly(
        self,
        before: Option<Self>,
        voice: &mut Polysynth<'_, { crate::poly::VOICES }>,
    ) {
        self.update(before, |message| voice.apply(message));
    }

    // Reasserting an envelope retimes its current stage. Keep an unrelated
    // edit (including changing sources) from disturbing either contour.
    fn update(self, prev: Option<Self>, mut send: impl FnMut(Message)) {
        if prev.is_none_or(|p| p.wave != self.wave) {
            send(Message::Waveform(self.waveform()));
        }
        if prev.is_none_or(|p| p.cutoff != self.cutoff) {
            send(Message::CutoffHz(self.cutoff_hz()));
        }
        if prev.is_none_or(|p| p.depth != self.depth) {
            send(Message::FilterEnvelopeDepth(self.depth));
        }
        if prev.is_none_or(|p| p.shape != self.shape) {
            send(Message::OscillatorShape(self.shape));
        }
        if prev.is_none_or(|p| p.rate != self.rate) {
            send(Message::PwmRate(self.rate));
        }
        if prev.is_none_or(|p| p.amp != self.amp) {
            send(Message::VcaEnvelope(self.amp));
        }
        if prev.is_none_or(|p| p.filter != self.filter) {
            send(Message::FilterEnvelope(self.filter));
        }
        if prev.is_none_or(|p| p.shared != self.shared) {
            send(Message::FilterEnvelopeSource(if self.shared {
                FilterEnvelopeSource::Amp
            } else {
                FilterEnvelopeSource::Filter
            }));
        }
    }
}

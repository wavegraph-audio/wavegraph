//! SuperSaw tone controls use the same frequency and envelope detents
//! as the subtractive panels. Keep a separate program for each strip.
use crate::synth::{Page, envelope_value};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_monosynth::controls::{CUTOFF_HZ, MAX_CUTOFF_STEP, Stage};
use wavegraph_supersaw::{
    Adsr, DEFAULT_AMP_ENVELOPE, DEFAULT_CUTOFF_HZ, DEFAULT_DETUNE, DEFAULT_FILTER_ENVELOPE,
    DEFAULT_MIX, Message, SupersawVoices,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Patch {
    tone: [u8; 4],
    amp: Adsr,
    filter: Adsr,
}

// The panel has six steps per octave. Two octaves below 20 kHz is 5 kHz.
const OPEN: u8 = MAX_CUTOFF_STEP - 12;
const _: () = assert!(CUTOFF_HZ[OPEN as usize] == DEFAULT_CUTOFF_HZ);

impl Patch {
    pub(crate) const INITIAL: Self = Self {
        tone: [DEFAULT_DETUNE, DEFAULT_MIX, OPEN, 24],
        amp: DEFAULT_AMP_ENVELOPE,
        filter: DEFAULT_FILTER_ENVELOPE,
    };

    pub(crate) const PRESETS: [(&'static str, Self); 3] = [
        ("SUPER SAW", Self::INITIAL),
        (
            "WIDE PAD",
            Self {
                tone: [98, 115, 43, 18],
                amp: Adsr {
                    attack_us: 125_000,
                    decay_us: 500_000,
                    sustain_percent: 72,
                    release_us: 800_000,
                },
                filter: DEFAULT_FILTER_ENVELOPE,
            },
        ),
        (
            "PLUCK",
            Self {
                tone: [52, 78, 38, 61],
                amp: Adsr {
                    attack_us: 2_000,
                    decay_us: 250_000,
                    sustain_percent: 15,
                    release_us: 125_000,
                },
                filter: Adsr {
                    attack_us: 2_000,
                    decay_us: 160_000,
                    sustain_percent: 5,
                    release_us: 80_000,
                },
            },
        ),
    ];

    pub(crate) fn last_preset() -> u8 {
        u8::try_from(Self::PRESETS.len().saturating_sub(1)).expect("SuperSaw presets")
    }

    pub(crate) fn envelope(self, page: Page) -> Adsr {
        if page == Page::Filter {
            self.filter
        } else {
            self.amp
        }
    }

    pub(crate) fn position(self, page: Page, i: usize) -> (u8, u8) {
        if page == Page::Tone {
            (self.tone[i], [127, 127, MAX_CUTOFF_STEP, 127][i])
        } else {
            Stage::ALL[i].position(self.envelope(page))
        }
    }

    pub(crate) fn set(&mut self, page: Page, i: usize, value: u8) {
        let value = value.min(self.position(page, i).1);
        match page {
            Page::Tone => self.tone[i] = value,
            Page::Amp => Stage::ALL[i].set(&mut self.amp, value),
            Page::Filter => Stage::ALL[i].set(&mut self.filter, value),
        }
    }

    fn cutoff(self) -> u16 {
        CUTOFF_HZ[usize::from(self.tone[2])]
    }

    pub(crate) fn value(self, page: Page, i: usize) -> String<12> {
        if page != Page::Tone {
            return envelope_value(self.envelope(page), i);
        }
        let mut out = String::new();
        if i == 2 {
            write!(out, "{} Hz", self.cutoff())
        } else {
            write!(out, "{}", self.tone[i])
        }
        .expect("eight characters");
        out
    }

    pub(crate) fn program<const N: usize>(
        self,
        old: Option<Self>,
        bank: &mut SupersawVoices<'_, N>,
    ) {
        // Retime an envelope only when that contour changed. Moving a
        // detune slider during a sustained note must leave its gate alone.
        let messages = |p: Self| {
            [
                Message::Detune(p.tone[0]),
                Message::Mix(p.tone[1]),
                Message::CutoffHz(p.cutoff()),
                Message::Resonance(p.tone[3]),
                Message::AmpEnvelope(p.amp),
                Message::FilterEnvelope(p.filter),
            ]
        };
        let previous = old.map(messages);
        for (i, message) in messages(self).into_iter().enumerate() {
            if previous.is_none_or(|p| p[i] != message) {
                bank.apply(message);
            }
        }
    }
}

//! Ten banks above four shared instrument faders. The scope on the
//! silver bass panel opens a separate, fixed-time contour editor.
use super::{Frame, scheme, synth};
use crate::{
    instrument::Instrument,
    performance::{Bank, Performance},
};
use core::fmt::Write as _;
use heapless::String;
use wavegraph_303::{
    Parameter, Program,
    ui::{preview, touch},
};
use wavegraph_ui::{lettering::HEADING, palette::rack};

pub(crate) const CONTOUR: [Parameter; 4] = [
    Parameter::EnvMod,
    Parameter::Decay,
    Parameter::Accent,
    Parameter::Attack,
];

pub(crate) enum Hit {
    Tab(Bank),
    Bypass,
    Hold,
    Solo,
    Reset,
    Fader(usize),
}

pub(crate) fn fader_hit(x: i32, y: i32) -> Option<usize> {
    synth::fader_hit(x, y)
}

pub(crate) fn hit(x: i32, y: i32) -> Option<Hit> {
    if !(0..480).contains(&x) {
        return None;
    }
    if (34..98).contains(&y) && (y - 34) % 32 < 30 && (2..94).contains(&(x % 96)) {
        let i = (y - 34) / 32 * 5 + x / 96;
        return Some(Hit::Tab(Bank::ALL[usize::try_from(i).expect("bank")]));
    }
    if (101..133).contains(&y) && (2..118).contains(&(x % 120)) {
        return Some(match x / 120 {
            0 => Hit::Bypass,
            1 => Hit::Hold,
            2 => Hit::Solo,
            _ => Hit::Reset,
        });
    }
    fader_hit(x, y).map(Hit::Fader)
}

const CYAN: u32 = 0x63E7D2;
const GOLD: u32 = 0xFFB45C;
const BERRY: u32 = 0xFF7483;
const NAVY: u32 = 0x161E29;
const DIM: u32 = 0x374653;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) bank: Bank,
    pub(super) channel: usize,
    pub(super) melodic: bool,
    pub(super) guitar: bool,
    pub(super) patch: Performance,
}

impl View {
    pub(super) fn draw(self, f: &mut Frame<'_>, old: Option<Self>) {
        let Self {
            bank,
            channel,
            melodic,
            guitar,
            patch,
        } = self;
        let visible = melodic || bank != Bank::Arp;
        let strip = patch.get(channel, bank);
        let accent = if bank.global() { GOLD } else { CYAN };
        let same = old.filter(|v| v.bank == bank && v.channel == channel && v.melodic == melodic);
        if same.is_none() {
            f.fill(0, 32, 480, 250, rack::BACK);
        }
        for (i, tab) in Bank::ALL.into_iter().enumerate() {
            let selected = tab == bank;
            let enabled = patch.get(channel, tab).on && (melodic || tab != Bank::Arp);
            if same.is_some_and(|v| v.patch.get(channel, tab).on == patch.get(channel, tab).on) {
                continue;
            }
            let x = synth::num(i % 5) * 96;
            let y = 34 + synth::num(i / 5) * 32;
            let color = if tab.global() { GOLD } else { CYAN };
            let (bg, fg) = if selected {
                (color, NAVY)
            } else {
                (NAVY, rack::TEXT)
            };
            f.fill(x + 2, y, 92, 30, bg);
            f.center(x + 48, y + 9, tab.name(), HEADING, bg, fg);
            if enabled {
                f.fill(x + 7, y + 12, 4, 6, if selected { NAVY } else { color });
            }
        }
        let hold = bank == Bank::Arp && melodic;
        let actions = [
            (
                if !visible {
                    "N/A"
                } else if strip.on {
                    "ON"
                } else {
                    "OFF"
                },
                visible && strip.on,
            ),
            if hold {
                ("LATCH", patch.latch[channel])
            } else if bank.global() {
                ("MASTER", false)
            } else if guitar {
                ("GTR COMP", patch.guitar_comp[channel])
            } else {
                ("STRIP", false)
            },
            ("SOLO", patch.solo == Some(channel)),
            ("RESET", false),
        ];
        for (i, (name, lit)) in actions.into_iter().enumerate() {
            let x = synth::num(i) * 120;
            let bg = if lit {
                if i == 2 { BERRY } else { accent }
            } else {
                DIM
            };
            f.fill(x + 2, 101, 116, 32, bg);
            f.center(
                x + 60,
                111,
                name,
                HEADING,
                bg,
                if lit { NAVY } else { rack::TEXT },
            );
        }
        let hint = match bank {
            Bank::Arp if !melodic => "ARP NEEDS A MELODIC STRIP",
            Bank::Arp => "HOLD KEYS   K3 LATCH   F5 ON/OFF",
            Bank::Lfo => "STRIP MOTION   VOLUME OR STEREO PAN",
            Bank::Eq | Bank::Drive | Bank::Phase => "STRIP   EQ > DRIVE > PHASER > SEND",
            Bank::Send => "POST-FADER SENDS   GOLD TABS EDIT THE RETURN AND BUS",
            Bank::Echo => "SHARED ECHO   BEATS FOLLOW TEMPO   SET LEVEL IN SEND",
            Bank::Room => "SHARED ROOM   SET EACH STRIP LEVEL IN SEND",
            Bank::Master | Bank::Glue => "STEREO MASTER   DRY + RETURNS > BUS EQ > GLUE",
        };
        f.center(240, 145, hint, HEADING, rack::BACK, accent);
        for (i, max) in bank.limits().into_iter().enumerate() {
            if same.is_some_and(|v| v.patch.get(channel, bank).values[i] == strip.values[i]) {
                continue;
            }
            if max == 0 || !visible {
                continue;
            }
            let value = strip.values[i];
            synth::draw_fader(
                f,
                i,
                synth::POLY,
                accent,
                DIM,
                bank.labels()[i],
                Some((value, max)),
                &bank.readout(i, value),
            );
        }
    }
}

pub(super) fn contours(f: &mut Frame<'_>, program: Program) {
    let theme = scheme(Instrument::Tb303);
    f.fill(0, 32, 480, 250, rack::BACK);
    let traces = preview::traces(program);
    for (i, (name, color)) in [("VCF", CYAN), ("ACC", GOLD), ("VCA", BERRY)]
        .into_iter()
        .enumerate()
    {
        let top = 36 + synth::num(i) * (i32::from(preview::HEIGHT) + 4);
        f.fill(2, top, 476, i32::from(preview::HEIGHT), NAVY);
        f.center(42, top + 13, name, HEADING, NAVY, color);
        let x = |col| 84 + 2 * synth::num(col);
        for strike in preview::STRIKES {
            f.fill(x(strike), top, 1, i32::from(preview::HEIGHT), DIM);
        }
        for (col, pair) in traces[i].windows(2).enumerate() {
            f.stroke(
                x(col),
                top + i32::from(pair[0]),
                x(col + 1),
                top + i32::from(pair[1]),
                color,
            );
        }
    }
    for (i, p) in CONTOUR.into_iter().enumerate() {
        let mut text = String::<12>::new();
        let (amount, unit) = touch::readout(program.message(p)).expect("envelope units");
        write!(text, "{amount}{unit}").expect("303 readout");
        synth::draw_fader(
            f,
            i,
            theme,
            theme.accent,
            theme.muted,
            ["ENV MOD", "DECAY", "ACCENT", "ATTACK"][i],
            Some((program.midi_value(p), 127)),
            &text,
        );
    }
}

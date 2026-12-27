//! One set of detents for the encoder rings, touch faders and audio controls.
//! Local banks follow the mixer strip. The last four banks are shared.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Bank indices and bounded fader offsets fit the intermediate types"
)]
use core::fmt::Write as _;
use heapless::String;
use wavegraph_arp::{Config, Division, Mode};
use wavegraph_fx::BeatDivision;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Bank {
    Arp,
    Lfo,
    Eq,
    Drive,
    Phase,
    Send,
    Echo,
    Room,
    Master,
    Glue,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Strip {
    pub(crate) on: bool,
    pub(crate) values: [u8; 4],
}

impl Bank {
    pub(crate) const ALL: [Self; 10] = [
        Self::Arp,
        Self::Lfo,
        Self::Eq,
        Self::Drive,
        Self::Phase,
        Self::Send,
        Self::Echo,
        Self::Room,
        Self::Master,
        Self::Glue,
    ];

    pub(crate) fn name(self) -> &'static str {
        [
            "ARP", "LFO", "EQ", "DRIVE", "PHASER", "SEND", "ECHO", "ROOM", "BUS EQ", "GLUE",
        ][self as usize]
    }

    pub(crate) fn global(self) -> bool {
        matches!(self, Self::Echo | Self::Room | Self::Master | Self::Glue)
    }

    pub(crate) fn turn(self, delta: i32) -> Self {
        let index = i32::from(self as u8) + delta;
        Self::ALL[usize::try_from(index.rem_euclid(10)).expect("bank index")]
    }

    pub(crate) fn labels(self) -> [&'static str; 4] {
        match self {
            Self::Arp => ["ORDER", "RATE", "OCTAVES", "GATE"],
            Self::Lfo => ["SHAPE", "RATE", "DEPTH", "TARGET"],
            Self::Eq | Self::Master => ["LOW", "MID", "HIGH", ""],
            Self::Drive => ["DRIVE", "MIX", "LEVEL", "SHAPE"],
            Self::Phase => ["RATE", "DEPTH", "FEEDBACK", "MIX"],
            Self::Send => ["ROOM", "ECHO", "PAN", "TRIM"],
            Self::Echo => ["BEATS", "FEEDBACK", "RETURN", "MODE"],
            Self::Room => ["DECAY", "RETURN", "", ""],
            Self::Glue => ["THRESH", "RATIO", "MAKEUP", "CEILING"],
        }
    }

    pub(crate) fn limits(self) -> [u8; 4] {
        match self {
            Self::Arp => [4, 5, 3, 99],
            Self::Lfo => [3, 119, 100, 1],
            Self::Eq | Self::Master => [24, 24, 24, 0],
            Self::Drive | Self::Phase | Self::Send => [128; 4],
            Self::Echo => [8, 95, 128, 1],
            Self::Room => [127, 128, 0, 0],
            Self::Glue => [36, 14, 12, 12],
        }
    }

    fn initial(self) -> Strip {
        let values = match self {
            Self::Arp => [0, 3, 0, 59],
            Self::Lfo => [0, 19, 60, 0],
            Self::Eq | Self::Master => [12, 12, 12, 0],
            Self::Drive => [32, 128, 96, 0],
            Self::Phase => [14, 112, 48, 64],
            Self::Send => [0, 0, 64, 128],
            Self::Echo => [7, 43, 76, 0],
            Self::Room => [90, 104, 0, 0],
            Self::Glue => [26, 2, 1, 9],
        };
        Strip {
            on: matches!(self, Self::Send | Self::Room | Self::Echo),
            values,
        }
    }

    pub(crate) fn readout(self, i: usize, value: u8) -> String<12> {
        let mut out = String::new();
        let n = usize::from(value);
        match (self, i) {
            (Self::Arp, 0) => write!(out, "{}", ["UP", "DOWN", "UP/DOWN", "PLAYED", "RANDOM"][n]),
            (Self::Arp, 1) => write!(
                out,
                "{}",
                ["1/4", "1/8", "1/8T", "1/16", "1/16T", "1/32"][n]
            ),
            (Self::Arp, 2) => write!(out, "{}", value + 1),
            (Self::Arp, 3) => write!(out, "{}%", value + 1),
            (Self::Lfo, 0) => write!(out, "{}", ["SINE", "TRI", "SAW", "SQUARE"][n]),
            (Self::Lfo, 1) => write!(out, "{}.{}HZ", (value + 1) / 10, (value + 1) % 10),
            (Self::Lfo, 2) | (Self::Echo, 1) => write!(out, "{value}%"),
            (Self::Lfo, 3) => write!(out, "{}", ["VOLUME", "PAN"][n]),
            (Self::Eq | Self::Master, _) | (Self::Glue, 3) => {
                write!(out, "{:+}DB", i16::from(value) - 12)
            }
            (Self::Send, 2) if value == 64 => write!(out, "CENTER"),
            (Self::Send, 2) => write!(
                out,
                "{}{}",
                if value < 64 { "L" } else { "R" },
                value.abs_diff(64)
            ),
            (Self::Echo, 0) => write!(out, "{}", beats(value).label()),
            (Self::Echo, 3) => write!(out, "{}", ["ECHO", "SPIRAL"][n]),
            (Self::Glue, 0) => write!(out, "{}DB", i16::from(value) - 36),
            (Self::Glue, 1) => write!(out, "{}.{}X", 1 + value / 2, 5 * (value % 2)),
            (Self::Glue, 2) => write!(out, "+{value}DB"),
            _ => write!(out, "{value}"),
        }
        .expect("compact readout");
        out
    }
}

pub(crate) fn beats(value: u8) -> BeatDivision {
    BeatDivision::from_index(value).expect("echo division")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Performance {
    channels: [[Strip; 6]; 4],
    master: [Strip; 4],
    pub(crate) latch: [bool; 4],
    pub(crate) guitar_comp: [bool; 4],
    pub(crate) reset: [u16; 4],
    pub(crate) solo: Option<usize>,
}

impl Performance {
    pub(crate) fn new() -> Self {
        Self {
            channels: [core::array::from_fn(|i| Bank::ALL[i].initial()); 4],
            master: core::array::from_fn(|i| Bank::ALL[6 + i].initial()),
            latch: [false; 4],
            guitar_comp: [true; 4],
            reset: [0; 4],
            solo: None,
        }
    }

    pub(crate) fn get(&self, ch: usize, bank: Bank) -> Strip {
        if bank.global() {
            self.master[bank as usize - 6]
        } else {
            self.channels[ch][bank as usize]
        }
    }

    pub(crate) fn edit(&mut self, ch: usize, bank: Bank) -> &mut Strip {
        if bank.global() {
            &mut self.master[bank as usize - 6]
        } else {
            &mut self.channels[ch][bank as usize]
        }
    }

    pub(crate) fn restore(&mut self, ch: usize, bank: Bank) {
        *self.edit(ch, bank) = bank.initial();
        if bank == Bank::Arp {
            self.latch[ch] = false;
            self.release(ch);
        }
    }

    pub(crate) fn release(&mut self, ch: usize) {
        self.reset[ch] = self.reset[ch].wrapping_add(1);
    }

    pub(crate) fn arp(&self, ch: usize) -> Option<Config> {
        let strip = self.get(ch, Bank::Arp);
        let [order, rate, octave, gate] = strip.values;
        strip.on.then(|| Config {
            mode: [
                Mode::Up,
                Mode::Down,
                Mode::UpDown,
                Mode::AsPlayed,
                Mode::Random,
            ][usize::from(order)],
            division: [
                Division::Quarter,
                Division::Eighth,
                Division::EighthTriplet,
                Division::Sixteenth,
                Division::SixteenthTriplet,
                Division::ThirtySecond,
            ][usize::from(rate)],
            octaves: octave + 1,
            gate: gate + 1,
            latch: self.latch[ch],
        })
    }
}

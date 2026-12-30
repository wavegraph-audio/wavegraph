//! Beat FX on the sixteen white keys. The Slicer DSP always reads sixteen
//! cells per cycle. Shorter loops use a prefix of the player's pattern,
//! spreading each visible key over an equal group of DSP cells.

use super::{Bank, Beat, BeatFx, Controls};
use fm1_controls::{Leds, PianoKey, Scan};
use wavegraph_fx::{Slicer, StepPattern};

/// At four beats (division 5), one key is a sixteenth note. Each shorter
/// interval doubles the cells per key. Keep at least two keys for a pass
/// and a rest. Long Flanger sweeps use all sixteen keys over the full turn.
#[derive(Clone, Copy)]
struct Grid {
    shift: u8,
}

impl Grid {
    fn new(division: u8) -> Self {
        Self {
            shift: 5_u8.saturating_sub(division).min(3),
        }
    }

    fn len(self) -> u8 {
        16 >> self.shift
    }

    fn key(self, cell: u8) -> u8 {
        cell >> self.shift
    }

    // Before the first edit, repeat the half-open pulse at the chosen
    // length to fill the bar. Editing one step changes only that step.
    fn initial(self) -> StepPattern {
        StepPattern::from_bits(match self.len() {
            2 => 0x5555,
            4 => 0x3333,
            8 => 0x0f0f,
            _ => StepPattern::FIRST_HALF.bits(),
        })
    }
}

impl BeatFx {
    /// Convert one Q0.32 cycle position with the same cell boundaries as
    /// the audio gate. A fitted delay can be shorter than the knob setting.
    pub(crate) fn step_at(phase: u32, division: u8) -> u8 {
        Grid::new(division).key(Slicer::step_at(phase))
    }

    pub(crate) fn gate_pattern(self) -> StepPattern {
        let Some(pattern) = self.pattern else {
            return StepPattern::FIRST_HALF;
        };
        let grid = Grid::new(self.division);
        if grid.len() == 16 {
            return pattern;
        }
        let mut bits = 0;
        for cell in 0..16 {
            if pattern.active(grid.key(cell)) {
                bits |= 1 << cell;
            }
        }
        StepPattern::from_bits(bits)
    }

    pub(super) fn edit_steps(&mut self, scan: &Scan) {
        let grid = Grid::new(self.division);
        for step in 0..grid.len() {
            if scan.pressed(PianoKey::WHITE[usize::from(step)]) {
                self.pattern
                    .get_or_insert_with(|| grid.initial())
                    .toggle(step);
            }
        }
    }

    pub(super) fn light_steps(self, leds: &mut Leds, head: Option<u8>, dim: bool) {
        if self.beat == Beat::Slicer {
            let grid = Grid::new(self.division);
            let pattern = self.pattern.unwrap_or_else(|| grid.initial());
            for step in 0..grid.len() {
                let key = PianoKey::WHITE[usize::from(step)];
                leds.set(key, head == Some(step) || (dim && pattern.active(step)));
            }
        } else if let Some(step) = head {
            leds.set(PianoKey::WHITE[usize::from(step)], true);
        }
    }
}

impl Controls {
    pub(super) fn piano_fx(&self) -> Option<BeatFx> {
        #[cfg(feature = "browser")]
        if self.browser.open {
            return None;
        }
        (self.bank == Bank::Fx).then(|| self.edited_fx())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{PanelLights, Route};
    use fm1_controls::{Button, Encoder, Switch};

    fn slicer() -> Controls {
        let mut c = Controls::new();
        c.apply(
            |b| b == Button::Fx,
            |_| false,
            |e| match e {
                Encoder::Algorithm => -1,
                Encoder::Knob4 => 2,
                _ => 0,
            },
        );
        assert_eq!(c.edited_fx().beat, Beat::Slicer);
        c
    }

    #[test]
    fn the_gate_and_cursor_use_the_same_prefix_at_every_length() {
        for (division, keys) in (0..=7).zip([2, 2, 2, 4, 8, 16, 16, 16]) {
            let mut fx = BeatFx {
                division,
                beat: Beat::Slicer,
                ..BeatFx::new()
            };
            let grid = Grid::new(division);
            assert_eq!(grid.len(), keys);
            assert_eq!(fx.gate_pattern(), StepPattern::FIRST_HALF);
            let pattern = StepPattern::from_bits(0x5ba9);
            fx.pattern = Some(pattern);
            for cell in 0_u8..16 {
                let step = (cell * keys) / 16;
                let start = u32::from(cell) << 28;
                for phase in [start, start | 0x0fff_ffff] {
                    assert_eq!(BeatFx::step_at(phase, division), step);
                }
                assert_eq!(grid.initial().active(step), cell < 8);
                assert_eq!(fx.gate_pattern().active(cell), pattern.active(step));
            }
        }
    }

    #[test]
    fn short_loops_hide_the_tail_and_held_steps_never_become_scratches() {
        let mut c = slicer();
        let keys =
            [PianoKey::WHITE[0], PianoKey::WHITE[15], PianoKey::BLACK[10]].map(Switch::Piano);
        c.scan(&Scan::from_switches(&[], &keys));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x80fe);
        assert_eq!(c.decks.map(|d| d.scrub), [0; 2]);
        assert_eq!(c.decks[1].nudge, 1);
        c.scan(&Scan::from_switches(&keys, &keys));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x80fe);
        c.scan(&Scan::default());
        let tail = [keys[1]];
        c.route(&Scan::from_switches(&[], &tail), |e| {
            if e == Encoder::Knob4 { -2 } else { 0 }
        });
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xfff0);
        let step = [Switch::Piano(PianoKey::WHITE[2])];
        c.scan(&Scan::from_switches(&tail, &step));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xf0f0);
        c.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Knob4 { 2 } else { 0 },
        );
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x80fa);
        for route in [Route::B, Route::Master] {
            c.apply(
                |_| false,
                |_| false,
                |e| match e {
                    Encoder::Presets => 1,
                    Encoder::Algorithm => -1,
                    _ => 0,
                },
            );
            assert_eq!(c.editor, route);
            assert_eq!(c.edited_fx().pattern, None);
        }
        c.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Presets { -2 } else { 0 },
        );
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x80fa);
        c.scan(&Scan::from_switches(&[], &tail));
        let exit = [keys[1], Switch::Button(Button::Fx)];
        c.scan(&Scan::from_switches(&tail, &exit));
        assert_eq!(c.bank, Bank::Mix);
        c.scan(&Scan::from_switches(&exit, &tail));
        assert_eq!(c.decks[1].scrub, 0);
        c.scan(&Scan::default());
        c.scan(&Scan::from_switches(&[], &tail));
        assert_eq!(c.decks[1].scrub, 1);
    }

    #[test]
    fn only_slicer_claims_the_white_keys_and_shows_dim_open_steps() {
        let mut c = slicer();
        let mut lights = PanelLights {
            steps: [Some(10), Some(2), None],
            ..PanelLights::default()
        };
        for beat in [Beat::Slicer, Beat::Echo, Beat::Spiral, Beat::Flanger] {
            c.fx.unit_mut(Route::A).set_beat(beat);
            let mut duty = [0; 16];
            for tick in 0..6 {
                let leds = c.leds(&mut lights, tick);
                for (i, key) in PianoKey::WHITE.iter().enumerate() {
                    duty[i] += u8::from(leds.is_on(*key));
                }
            }
            assert_eq!(duty[10], 6);
            if beat == Beat::Slicer {
                assert_eq!(duty[..8], [1; 8]);
                assert_eq!((duty[8], duty[15]), (0, 0));
            } else {
                assert_eq!((duty[0], duty[2], duty[15]), (1, 0, 1));
                let keys = [Switch::Piano(PianoKey::WHITE[0])];
                c.scan(&Scan::from_switches(&[], &keys));
                assert_eq!(c.decks[0].scrub, -1);
                assert_eq!(c.edited_fx().pattern, None);
                c.scan(&Scan::default());
            }
        }
    }
}

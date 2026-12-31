//! Beat FX on the sixteen white keys. The Slicer DSP always reads sixteen
//! cells per cycle. Shorter loops use a prefix of the player's pattern,
//! spreading each visible key over an equal group of DSP cells.

use super::{Beat, BeatFx, Layer};
use fm1_controls::{Leds, PianoKey, layers::Input};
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
}

impl BeatFx {
    /// Convert one Q0.32 cycle position with the same cell boundaries as
    /// the audio gate. A fitted delay can be shorter than the knob setting.
    pub(crate) fn step_at(phase: u32, division: u8) -> u8 {
        Grid::new(division).key(Slicer::step_at(phase))
    }

    pub(crate) fn gate_pattern(self) -> StepPattern {
        let grid = Grid::new(self.division);
        if grid.len() == 16 {
            return self.pattern;
        }
        let mut bits = 0;
        for cell in 0..16 {
            if self.pattern.active(grid.key(cell)) {
                bits |= 1 << cell;
            }
        }
        StepPattern::from_bits(bits)
    }

    pub(super) fn edit_steps(&mut self, scan: Input<'_, Layer>) {
        let grid = Grid::new(self.division);
        for step in 0..grid.len() {
            if scan.pressed(PianoKey::WHITE[usize::from(step)]) {
                self.pattern.toggle(step);
            }
        }
    }

    pub(super) fn light_steps(self, leds: &mut Leds, head: Option<u8>, dim: bool, half: bool) {
        if self.beat == Beat::Slicer {
            let grid = Grid::new(self.division);
            for step in 0..grid.len() {
                let key = PianoKey::WHITE[usize::from(step)];
                // Reserve darkness for keys outside the loop. A rest is
                // editable even if the entire visible prefix is silent.
                let lit = if self.pattern.active(step) { half } else { dim };
                leds.set(key, head == Some(step) || lit);
            }
        } else if let Some(step) = head {
            leds.set(PianoKey::WHITE[usize::from(step)], true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{Bank, Controls, PanelLights, Route};
    use fm1_controls::{Button, Encoder, Scan, Switch};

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
            let initial = fx.gate_pattern();
            let pattern = StepPattern::from_bits(0x5ba9);
            fx.pattern = pattern;
            for cell in 0_u8..16 {
                let step = (cell * keys) / 16;
                let start = u32::from(cell) << 28;
                for phase in [start, start | 0x0fff_ffff] {
                    assert_eq!(BeatFx::step_at(phase, division), step);
                }
                assert_eq!(initial.active(cell), step % 2 == 0);
                assert_eq!(fx.gate_pattern().active(cell), pattern.active(step));
            }
        }
    }

    #[test]
    fn short_loops_hide_the_tail_and_held_steps_never_become_scratches() {
        let mut router = crate::controls::PanelRouter::new();
        let mut c = slicer();
        let keys =
            [PianoKey::WHITE[0], PianoKey::WHITE[15], PianoKey::BLACK[10]].map(Switch::Piano);
        c.scan(&mut router, &Scan::from_switches(&[], &keys));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xd554);
        assert_eq!(c.decks.map(|d| d.scrub), [0; 2]);
        assert_eq!(c.decks.map(|d| d.nudge), [0; 2]);
        c.scan(&mut router, &Scan::from_switches(&keys, &keys));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xd554);
        c.scan(&mut router, &Scan::default());
        let tail = [keys[1]];
        c.route(&mut router, &Scan::from_switches(&[], &tail), |e| {
            if e == Encoder::Knob4 { -2 } else { 0 }
        });
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x0f00);
        let step = [Switch::Piano(PianoKey::WHITE[2])];
        c.scan(&mut router, &Scan::from_switches(&tail, &step));
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0);
        c.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Knob4 { 2 } else { 0 },
        );
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xd550);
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
            assert_eq!(c.edited_fx().pattern.bits(), 0x5555);
        }
        c.apply(
            |_| false,
            |_| false,
            |e| if e == Encoder::Presets { -2 } else { 0 },
        );
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0xd550);
        c.scan(&mut router, &Scan::from_switches(&[], &tail));
        let exit = [keys[1], Switch::Button(Button::Fx)];
        c.scan(&mut router, &Scan::from_switches(&tail, &exit));
        assert_eq!(c.bank, Bank::Mix);
        c.scan(&mut router, &Scan::from_switches(&exit, &tail));
        assert_eq!(c.decks[1].scrub, 0);
        c.scan(&mut router, &Scan::default());
        c.scan(&mut router, &Scan::from_switches(&[], &tail));
        assert_eq!(c.decks[1].scrub, 1);
    }

    fn duty(c: &Controls, head: Option<u8>) -> [u8; 16] {
        let mut lights = PanelLights {
            steps: [head, Some(2), None],
            ..PanelLights::default()
        };
        let mut lit = [0_u8; 16];
        // Two complete dim cycles and five half-bright cycles.
        for tick in 0..10 {
            let leds = c.leds(&mut lights, tick);
            for (i, key) in PianoKey::WHITE.iter().enumerate() {
                lit[i] = lit[i].saturating_add(u8::from(leds.is_on(*key)));
            }
            assert!(PianoKey::BLACK.iter().all(|&key| !leds.is_on(key)));
        }
        lit
    }

    #[test]
    fn k4_reveals_the_whole_bar_even_after_editing_a_short_loop() {
        let mut router = crate::controls::PanelRouter::new();
        let mut c = slicer();
        let turn = |c: &mut Controls, ticks| {
            c.apply(
                |_| false,
                |_| false,
                |e| if e == Encoder::Knob4 { ticks } else { 0 },
            );
        };
        turn(&mut c, -5);
        // Close the only pass at the shortest length. The hidden
        // sixteenth key cannot toggle, or become a platter gesture.
        let keys = [PianoKey::WHITE[0], PianoKey::WHITE[15]].map(Switch::Piano);
        c.scan(&mut router, &Scan::from_switches(&[], &keys));
        c.scan(&mut router, &Scan::from_switches(&keys, &[]));
        for (division, len) in [2, 2, 2, 4, 8, 16].into_iter().enumerate() {
            assert_eq!(usize::from(c.edited_fx().division), division);
            assert_eq!(c.edited_fx().pattern.bits(), 0x5554);
            for (step, lit) in duty(&c, None).into_iter().enumerate() {
                let expected = if step >= len {
                    0
                } else if step != 0 && step % 2 == 0 {
                    5
                } else {
                    2
                };
                assert_eq!(lit, expected, "division {division}, step {step}");
            }
            // A late playhead from the previous block must not light a
            // hidden step after shortening the loop.
            assert_eq!(duty(&c, Some(15))[15], if len == 16 { 10 } else { 0 });
            turn(&mut c, 1);
        }
        assert_eq!(c.edited_fx().gate_pattern().bits(), 0x5554);
    }

    #[test]
    fn fx_owns_both_colors_and_releases_them_only_after_key_up() {
        let mut router = crate::controls::PanelRouter::new();
        for beat in [Beat::Echo, Beat::Spiral, Beat::Flanger, Beat::Slicer] {
            let mut c = slicer();
            c.fx.unit_mut(Route::A).set_beat(beat);
            let keys = [PianoKey::WHITE[0], PianoKey::BLACK[10]].map(Switch::Piano);
            c.scan(&mut router, &Scan::from_switches(&[], &keys));
            assert_eq!(c.decks.map(|d| (d.scrub, d.nudge)), [(0, 0); 2]);
            let lit = duty(&c, Some(10));
            assert_eq!(lit[10], 10);
            if beat == Beat::Slicer {
                assert_eq!((lit[0], lit[1], lit[2]), (2, 2, 5));
            } else {
                assert_eq!(lit.iter().filter(|&&level| level != 0).count(), 1);
                assert_eq!(c.edited_fx().pattern.bits(), 0x5555);
            }
            let exit = [keys[0], keys[1], Switch::Button(Button::Fx)];
            c.scan(&mut router, &Scan::from_switches(&keys, &exit));
            c.scan(&mut router, &Scan::from_switches(&exit, &keys));
            assert_eq!(c.bank, Bank::Mix);
            assert_eq!(c.decks.map(|d| (d.scrub, d.nudge)), [(0, 0); 2]);
            c.scan(&mut router, &Scan::from_switches(&keys, &[]));
            c.scan(&mut router, &Scan::from_switches(&[], &keys));
            assert_eq!((c.decks[0].scrub, c.decks[1].nudge), (-1, 1));
        }
    }
}

//! Compare the controller to a retained reference. Redraw the moving
//! pad row and counters independently of the static knob legend.

use super::*;
use crate::led_lab::{METHODS, WRITES};

impl Screen {
    pub(super) fn lab(
        &mut self,
        canvas: &mut Canvas<'_, impl Stored>,
        controls: &Controls,
        status: Status,
    ) -> [Option<Area>; 6] {
        let lab = controls.lab;
        let r = status.lab;
        let old = self.previous.replace((*controls, status));
        let redraw = old.is_none_or(|(c, _)| c.lab != lab);
        let mut dirty = [None; 6];
        if !redraw && old.is_some_and(|(_, s)| s.lab == r) {
            return dirty;
        }
        if redraw {
            canvas.0.fill(INK.into());
            canvas.rect(0, 0, 240, 24, PLATE);
            canvas.bold(120, 5, "MIX ULTRA  /  PAD TEST", WHITE);
            for (x, y, label, value) in [
                (60, 93, "K1  Message", METHODS[usize::from(lab.method)]),
                (
                    180,
                    93,
                    "K2  Send gap",
                    match lab.gap() {
                        0 => "Burst",
                        1 => "10 ms",
                        2 => "20 ms",
                        _ => "40 ms",
                    },
                ),
                (60, 130, "K3  Writes", WRITES[usize::from(lab.writes)]),
                (
                    180,
                    130,
                    "K4  Dwell",
                    match lab.hold() {
                        0 => "Manual",
                        25 => "250 ms",
                        50 => "500 ms",
                        _ => "1000 ms",
                    },
                ),
            ] {
                canvas.rect(x - 57, y, 114, 34, PLATE);
                canvas.small(x, y + 4, label, MUTED);
                canvas.bold(x, y + 16, value, WHITE);
            }
            canvas.small(120, 171, "FX bank    SEL step    REC reset", WHITE);
            canvas.small(
                120,
                187,
                if lab.fast {
                    "GLO  Live repair / Changed pads first"
                } else {
                    "GLO  Live repair / Normal sweep"
                },
                MINT,
            );
            canvas.rect(0, 205, 240, 35, PLATE);
            canvas.bold(120, 209, "HOME  Exit test", WHITE);
            canvas.small(120, 225, "Controller input paused in test", APRICOT);
            dirty[0] = Some(Area::new(0, 0, 240, 240));
        } else {
            canvas.rect(0, 24, 240, 68, INK);
            dirty[0] = Some(Area::new(0, 24, 240, 68));
        }

        let bank = if !r.active {
            "Connect a DJControl Mix Ultra"
        } else if lab.fx {
            "Select FX on both decks"
        } else {
            "Select HOT CUE on both decks"
        };
        canvas.small(120, 29, bank, WHITE);
        for (left, color, deck) in [(0, MINT, "A"), (120, APRICOT, "B")] {
            canvas.bold(left + 10, 50, deck, color);
            for (i, name) in ["1", "2", "3", "4"].iter().enumerate() {
                let x = left + 20 + 25 * u16::try_from(i).expect("four pads");
                let on = r.active && i == usize::from(r.pad);
                canvas.rect(x, 44, 22, 25, if on { color } else { SELECTED_PLATE });
                canvas.bold(x + 11, 50, name, if on { BLACK } else { MUTED });
            }
        }
        let mut line = heapless::String::<40>::new();
        let _ = write!(
            line,
            "Step {}  Queued {}  Busy {}",
            r.step, r.queued, r.busy
        );
        canvas.small(120, 76, &line, if r.busy == 0 { MUTED } else { APRICOT });
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expected_lamp_is_retained_and_exit_restores_every_pixel() {
        let mut screen = Screen::new();
        let mut pixels = blank();
        let mut controls = Controls::boot();
        let mut status = Status::default();
        screen.draw(&mut pixels, &controls, status);
        let waiting = pixels;
        controls.lab.open = true;
        status.lab.active = true;
        screen.draw(&mut pixels, &controls, status);
        assert_eq!(pixels[46 * WIDTH + 21], MINT);
        assert!(
            screen
                .draw(&mut pixels, &controls, status)
                .iter()
                .all(Option::is_none)
        );
        status.lab.pad = 3;
        assert_eq!(
            screen.draw(&mut pixels, &controls, status)[0]
                .expect("new step")
                .h,
            68
        );
        assert_eq!(pixels[46 * WIDTH + 21], SELECTED_PLATE);
        assert_eq!(pixels[46 * WIDTH + 216], APRICOT);
        controls.lab.open = false;
        screen.draw(&mut pixels, &controls, status);
        assert!(pixels == waiting);
    }
}

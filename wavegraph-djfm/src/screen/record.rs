//! Paint only the analysis attached to a loaded USB recording. An ANLZ
//! column gives unsigned height and intensity, so mirror it about the
//! center line. It cannot recover the signed extrema of the original PCM.
use super::*;
use crate::browser::Visual;

/// Map a whole PWAV overview onto a display axis. For n input columns
/// and w pixels, pixel x owns [floor(x*n/w), floor((x+1)*n/w)).
/// Keep the loudest attack in that interval. For a short preview where
/// adjacent boundaries coincide, repeat one column instead of a gap.
fn peak(bytes: &[u8], x: usize, w: usize) -> u8 {
    if bytes.is_empty() {
        return 0;
    }
    let start = x * bytes.len() / w;
    let end = ((x + 1) * bytes.len() / w).max(start + 1);
    loudest(&bytes[start..end])
}

fn loudest(bytes: &[u8]) -> u8 {
    bytes.iter().copied().max_by_key(|b| b & 31).unwrap_or(0)
}

/// Scale the deck tint from half to full brightness with the three
/// high bits. Use the same scale on each RGB565 channel.
fn tint(i: usize, column: u8) -> Rgb565 {
    let c = DECK[i];
    let intensity = 7 + u16::from(column >> 5);
    let scale = |v| u8::try_from(u16::from(v) * intensity / 14).expect("attenuation");
    Rgb565::new(scale(c.r()), scale(c.g()), scale(c.b()))
}

impl Canvas<'_> {
    pub(super) fn usb_overview(&mut self, i: usize, y: u16, track: &Visual) {
        self.rect(0, y, 240, 10, Rgb565::BLACK);
        for x in 0_u16..234 {
            let column = peak(&track.overview, usize::from(x), 234);
            let level = u16::from(column & 31);
            if level != 0 {
                let half = (4 * level + 15) / 31;
                self.rect(3 + x, y + 4 - half, 1, 1 + 2 * half, tint(i, column));
            }
        }
    }

    pub(super) fn usb_lane(&mut self, i: usize, top: u16, track: &Visual) {
        let x = [RAIL, 120][i];
        let axis = [83, 156][i];
        let rail = [0, 240 - RAIL][i];
        let center = rail + RAIL / 2;
        let ink = DECK[i];
        self.rect(rail, top, RAIL, 240 - top, BACK);
        self.bold(center, top + 4, "USB", ink);
        let mut bpm = heapless::String::<8>::new();
        if (1..100_000).contains(&track.bpm) {
            let _ = write!(bpm, "{}.{:02}", track.bpm / 100, track.bpm % 100);
        } else {
            let _ = bpm.push_str("--");
        }
        self.small(center, 138, &bpm, WHITE);
        self.small(center, 150, "BPM", MUTED);
        self.small(center, 205, "NO PLAY", APRICOT);

        // Only a detail stream has a time base. If DAT is all we have,
        // show the entire overview down the lane and label its scale.
        let detail = !track.detail.is_empty();
        self.rect(x, HEAD, 72, 1, WHITE);
        if !detail && track.overview.is_empty() {
            let hint = if track.pending { "READING" } else { "NO ANLZ" };
            self.small(axis, 172, hint, MUTED);
            return;
        }
        self.small(center, 183, if detail { "DETAIL" } else { "WHOLE" }, ink);
        for row in 0..240 - HEAD {
            let n = usize::from(row);
            let column = if detail {
                let start = n * 2;
                if start >= track.detail.len() {
                    break;
                }
                loudest(&track.detail[start..(start + 2).min(track.detail.len())])
            } else {
                peak(&track.overview, n, usize::from(240 - HEAD))
            };
            // Five bits map 0..31 to a radius of 0..34 pixels. Add 15
            // before division for nearest rounding. Keep the head white.
            let radius = (34 * u16::from(column & 31) + 15) / 31;
            if row != 0 && radius != 0 {
                self.rect(
                    axis - radius,
                    HEAD + row,
                    1 + 2 * radius,
                    1,
                    tint(i, column),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_selection_uses_height_and_preserves_the_winning_intensity() {
        assert_eq!(peak(&[0xe1, 0x5f, 0x0a, 0x01], 0, 2), 0x5f);
        assert_eq!(peak(&[0xe1, 0x5f, 0x0a, 0x01], 1, 2), 0x0a);
        assert_eq!(peak(&[0x17], 233, 234), 0x17);
        assert_eq!(peak(&[], 0, 122), 0);
    }
}

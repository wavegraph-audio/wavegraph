//! Paint the export's analysis or the live PCM envelope. An ANLZ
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
    pub(super) fn usb_overview(&mut self, i: usize, y: u16, overview: &[u8]) {
        self.rect(0, y, 240, 10, Rgb565::BLACK);
        for x in 0_u16..234 {
            let column = peak(overview, usize::from(x), 234);
            let level = u16::from(column & 31);
            if level != 0 {
                let half = (4 * level + 15) / 31;
                self.rect(3 + x, y + 4 - half, 1, 1 + 2 * half, tint(i, column));
            }
        }
    }

    pub(super) fn live_lane(&mut self, i: usize, top: u16, trace: &crate::stream::Trace) {
        // The LCD shows past samples above the fixed head and the
        // decoded part of the future below. Leave the divider intact.
        let axis = [83, 156][i];
        self.rect(axis - 35, top, 71, 240 - top, Rgb565::BLACK);
        for y in top..240 {
            if y == HEAD {
                self.rect([RAIL, 120][i], y, 72, 1, WHITE);
            } else {
                let column = trace.column(i32::from(y) - i32::from(HEAD));
                self.usb_column(i, axis, y, column);
            }
        }
    }

    fn usb_column(&mut self, i: usize, axis: u16, y: u16, column: u8) {
        // Five bits map 0..31 to a radius of 0..34 pixels. Add 15
        // before division for nearest rounding.
        let radius = (34 * u16::from(column & 31) + 15) / 31;
        if radius != 0 {
            self.rect(axis - radius, y, 1 + 2 * radius, 1, tint(i, column));
        }
    }

    pub(super) fn usb_transport(&mut self, i: usize, d: Settings, seconds: u32) -> Area {
        use crate::stream::State;
        let x = [0, 240 - RAIL][i];
        let center = x + RAIL / 2;
        self.rect(x, 197, RAIL, 43, BACK);
        if let Some(reason) = d.usb_audio.issue() {
            self.small(center, 197, reason, APRICOT);
            self.small(center, 210, "NO PLAY", MUTED);
            return Area::new(x, 197, RAIL, 43);
        }
        let (label, color) = match d.usb_audio {
            State::Ready if d.playing => ("PLAY", DECK[i]),
            State::Ready => ("READY", WHITE),
            State::Loading => ("READING", MUTED),
            _ => ("EMPTY", MUTED),
        };
        self.small(center, 197, label, color);
        if d.usb_audio == State::Ready {
            let mut line = heapless::String::<12>::new();
            let _ = write!(line, "{}:{:02}", seconds / 60, seconds % 60);
            self.small(center, 210, &line, WHITE);
            line.clear();
            let pitch = d.pitch.unsigned_abs();
            let sign = if d.pitch < 0 { '-' } else { '+' };
            let _ = write!(line, "{sign}{}.{}%", pitch / 10, pitch % 10);
            self.small(center, 223, &line, MUTED);
        }
        Area::new(x, 197, RAIL, 43)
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

        // Only a detail stream has a time base. If DAT is all we have,
        // show the entire overview down the lane and label its scale.
        let detail = !track.detail.is_empty();
        self.rect(x, HEAD, 72, 1, WHITE);
        if !detail && track.overview.is_empty() {
            if track.pending {
                self.small(axis, 172, "READING", MUTED);
            } else {
                self.small(center, 183, "LIVE", ink);
            }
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
            if row != 0 {
                self.usb_column(i, axis, HEAD + row, column);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_peaks_cross_the_head_and_leave_the_neighbor_untouched() {
        let mut trace = crate::stream::Trace::EMPTY;
        trace.record(64, 0, 255);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let head = usize::from(HEAD) * WIDTH;
        frame[head + 156] = APRICOT;
        Canvas(&mut frame).live_lane(0, 68, &trace);
        assert_eq!(frame[head + 83 + WIDTH], MINT);
        trace.head = 2;
        Canvas(&mut frame).live_lane(0, 68, &trace);
        assert_eq!(frame[head + 83 - WIDTH], MINT);
        assert_eq!(frame[head + 83], WHITE);
        assert_eq!(frame[head + 83 + WIDTH], Rgb565::BLACK);
        assert_eq!(frame[head + 156], APRICOT);
    }

    #[test]
    fn peak_selection_uses_height_and_preserves_the_winning_intensity() {
        assert_eq!(peak(&[0xe1, 0x5f, 0x0a, 0x01], 0, 2), 0x5f);
        assert_eq!(peak(&[0xe1, 0x5f, 0x0a, 0x01], 1, 2), 0x0a);
        assert_eq!(peak(&[0x17], 233, 234), 0x17);
        assert_eq!(peak(&[], 0, 122), 0);
    }
}

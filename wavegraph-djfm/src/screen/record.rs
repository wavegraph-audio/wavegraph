//! Paint the export's analysis or the live PCM envelope. An ANLZ
//! column gives unsigned height and intensity, so mirror it about the
//! center line. It cannot recover the signed extrema of the original PCM.
use super::*;
use crate::{browser::Visual, stream::Trace};

/// The LCD only needs the positions and labels from its last update.
/// Keep both waveform buffers in the player instead of copying them
/// into the retained display state.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stamp {
    pub window: (bool, u32, u32),
    pub cursor: u8,
    pub bpm: u32,
    pub key: &'static str,
    pub overview_end: u32,
}

impl Stamp {
    pub const EMPTY: Self = Self {
        window: (false, 0, 0),
        cursor: 0,
        bpm: 0,
        key: "",
        overview_end: 0,
    };
    pub fn from_trace(trace: &Trace) -> Self {
        Self {
            window: trace.window(),
            cursor: trace.cursor(),
            bpm: trace.bpm,
            key: trace.key,
            overview_end: trace.end,
        }
    }
}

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
    pub(super) fn usb_overview(&mut self, i: usize, y: u16, overview: &[u8], cursor: u8) {
        self.rect(0, y, 240, 10, Rgb565::BLACK);
        for x in 0_u16..234 {
            let column = peak(overview, usize::from(x), 234);
            let level = u16::from(column & 31);
            if level != 0 {
                let half = (4 * level + 15) / 31;
                let color = tint(i, column);
                let ink = if x < u16::from(cursor) {
                    Rgb565::new(color.r() / 2, color.g() / 2, color.b() / 2)
                } else {
                    color
                };
                self.rect(3 + x, y + 4 - half, 1, 1 + 2 * half, ink);
            }
        }
        self.rect(3 + u16::from(cursor), y, 1, 10, WHITE);
    }

    pub(super) fn live_lane(&mut self, i: usize, top: u16, trace: &Trace) {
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

    pub(super) fn usb_info(&mut self, i: usize, top: u16, track: &Visual, live: Stamp) {
        let rail = [0, 240 - RAIL][i];
        let center = rail + RAIL / 2;
        let ink = DECK[i];
        self.rect(rail, top, RAIL, 197 - top, BACK);
        self.bold(center, top + 4, "USB", ink);
        // Preserve each supplied field independently. A tilde marks
        // a local estimate, whose resolution is one tenth of a BPM.
        let mut bpm = heapless::String::<8>::new();
        if (1..100_000).contains(&track.bpm) {
            let _ = write!(bpm, "{}.{:02}", track.bpm / 100, track.bpm % 100);
        } else if live.bpm > 0 {
            let _ = write!(bpm, "~{}.{}", live.bpm / 100, live.bpm / 10 % 10);
        } else {
            let _ = bpm.push_str("--");
        }
        self.small(center, 134, &bpm, WHITE);
        self.small(center, 146, "BPM", MUTED);
        let mut key = heapless::String::<7>::new();
        if !track.key.is_empty() {
            key = crate::browser::label(&track.key);
        } else if !live.key.is_empty() {
            let _ = write!(key, "~{}", live.key);
        } else {
            let _ = key.push_str("--");
        }
        self.small(center, 164, &key, WHITE);
        let source = if live.window.0 {
            "DETAIL"
        } else if track.pending {
            "READING"
        } else {
            "LIVE"
        };
        self.small(center, 183, source, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_detail_and_preview_only_both_scroll_on_the_retained_lcd() {
        use crate::{browser::View, stream::State};
        let mut page = View::default();
        let mut controls = Controls::new();
        let mut traces = [Trace::EMPTY; 2];
        let mut screen = Screen::new();
        let mut buffer = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut lcd = buffer;
        let mut fresh = buffer;
        for i in 0..2 {
            let mut track = Visual::default();
            track.overview.push(255).expect("PWAV");
            if i == 0 {
                track.bpm = 12800;
                track.key = "Cm".try_into().expect("key");
            }
            page.loaded[i] = Some(track);
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            controls.decks[i].playing = true;
        }
        let mut exported = [0; 256];
        exported[3] = 255;
        traces[0].detail.append(&exported, 256);
        traces[1].record(3 * 64, 0, 255);
        screen.set_page(page.clone());
        for step in 0..6 {
            match step {
                1 => {
                    traces[0].detail.head = 5;
                    traces[1].head = 4;
                    traces[1].progress = 9;
                }
                2 => {
                    for t in &mut traces {
                        t.bpm = 12750;
                        t.key = "F#m";
                    }
                }
                3 => controls.overview = false,
                4 => controls.bank = Bank::Fx,
                5 => {
                    controls.overview = true;
                    traces[0].detail.head = 0;
                    traces[1].head = 0;
                }
                _ => {}
            }
            let updates = screen.content(
                &mut Canvas(&mut buffer),
                &controls,
                Status::default(),
                |i| traces[i],
            );
            if step == 2 {
                assert!(updates[2].is_none(), "catalog tags win over estimates");
                assert!(updates[3].is_some(), "missing estimates now visible");
            }
            for area in updates.into_iter().flatten() {
                for y in area.y..area.y + area.h {
                    let left = usize::from(y) * WIDTH + usize::from(area.x);
                    let span = left..left + usize::from(area.w);
                    lcd[span.clone()].copy_from_slice(&buffer[span]);
                }
            }
            let mut clean = Screen::new();
            clean.set_page(page.clone());
            clean.content(&mut Canvas(&mut fresh), &controls, Status::default(), |i| {
                traces[i]
            });
            assert!(lcd == fresh, "stale SPI rectangle in step {step}");
            let head = usize::from(HEAD) * WIDTH;
            if step == 0 {
                assert_eq!(lcd[head + 3 * WIDTH + 83], MINT);
                assert_eq!(lcd[head + 3 * WIDTH + 156], APRICOT);
            } else if step == 1 {
                assert_eq!(lcd[head - 2 * WIDTH + 83], MINT);
                assert_eq!(lcd[head - WIDTH + 156], APRICOT);
                assert_eq!(lcd[head + 3 * WIDTH + 83], Rgb565::BLACK);
                assert_eq!(lcd[head + 3 * WIDTH + 156], Rgb565::BLACK);
            }
            assert_eq!(
                screen.content(
                    &mut Canvas(&mut buffer),
                    &controls,
                    Status::default(),
                    |i| traces[i]
                ),
                [None; 6]
            );
        }
    }

    #[test]
    fn live_peaks_cross_the_head_and_leave_the_neighbor_untouched() {
        let mut trace = Trace::EMPTY;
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

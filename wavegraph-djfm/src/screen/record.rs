//! Paint the export's analysis or the live PCM envelope. An ANLZ
//! column gives unsigned height and intensity, so mirror it about the
//! center line. It cannot recover the signed extrema of the original PCM.
use super::*;
use crate::{
    browser::Visual,
    stream::{State, Trace},
};

const CLOCKS: u16 = 197;

/// The 26-pixel digits and the BPM caption need 42 rows. Divide the
/// space from there to the clocks between the pitch and key readouts,
/// leaving a gap before, between, and after their two 13-row cells.
pub(super) fn pitch_y(top: u16) -> u16 {
    let first = top + 42;
    first + (CLOCKS - first - 2 * 13) / 3
}

/// A decoded row covers 64 source frames, while a PWV3 row covers 1/75 s.
/// At 48 kHz that is a tenfold change of scale. Choose the initial scale
/// once per load or cue, independently of the overview and audio clocks.
#[derive(Clone, Copy, Debug)]
enum Reveal {
    New,
    Waiting(u32),
    Pcm,
    Export,
}

/// The LCD only needs the positions and labels from its last update.
/// Keep both waveform buffers in the player instead of copying them
/// into the retained display state.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stamp {
    cue: u8,
    reveal: Reveal,
    pub window: (bool, u32, u32),
    pub cursor: u8,
    pub bpm: u32,
    pub estimated: bool,
    pub key: &'static str,
    pub remaining: Option<u32>,
    pub overview_end: u32,
}

impl Stamp {
    pub const EMPTY: Self = Self {
        cue: 0,
        reveal: Reveal::New,
        window: (false, 0, 0),
        cursor: 0,
        bpm: 0,
        estimated: false,
        key: "",
        remaining: None,
        overview_end: 0,
    };
    pub fn from_trace(trace: &Trace, track: &Visual) -> Self {
        // The catalog and detector both use hundredths. Keep their full
        // precision upstream, and cache only the integer visible on the
        // LCD. Rounding 999.99 must still fit the three-digit rail.
        let supplied = (1..100_000).contains(&track.bpm);
        let bpm = match if supplied { track.bpm } else { trace.bpm } {
            n @ 1..=99_999 => ((n + 50) / 100).clamp(1, 999),
            _ => 0,
        };
        Self {
            cue: 0,
            reveal: Reveal::New,
            window: trace.window(),
            cursor: trace.cursor(),
            bpm,
            estimated: !supplied && bpm != 0,
            key: trace.key.unwrap_or_default(),
            remaining: trace.remaining(),
            overview_end: trace.end,
        }
    }

    /// Keep the decoder's queue untouched. Snapshot the overview, timing,
    /// and labels first, then restrict only this draw's vertical lane.
    pub(super) fn next(
        &self,
        trace: &mut Trace,
        track: &Visual,
        deck: &Settings,
        now: u32,
    ) -> Self {
        let mut live = Self::from_trace(trace, track);
        live.cue = deck.cue;
        if deck.usb_audio != State::Ready {
            return live;
        }

        // A replacement can have the same title and arrive between LCD
        // frames. Use the transport revision even when no loading frame
        // was visible. Layout changes alone preserve the decision.
        let prior = if self.cue == deck.cue {
            self.reveal
        } else {
            Reveal::New
        };
        live.reveal = match prior {
            Reveal::Pcm | Reveal::Export => prior,
            _ if trace.detail.ready() => Reveal::Export,
            _ if !track.expects_detail
                || deck.playing
                || deck.seek != 0
                || deck.jog != 0
                || deck.scrub != 0
                || trace.head != 0 =>
            {
                Reveal::Pcm
            }
            // A paused decoder stops at a full ring (under 0.66 seconds).
            // Bound the wait by half a second on the 100 Hz display clock
            // even if the drive is busy and no more samples arrive.
            Reveal::Waiting(start) if now.wrapping_sub(start) >= fm1::time::Timers::TICK_HZ / 2 => {
                Reveal::Pcm
            }
            Reveal::Waiting(_) => prior,
            Reveal::New => Reveal::Waiting(now),
        };
        match live.reveal {
            // Empty the visible interval while retaining the axis and
            // playhead. Once PCM wins, a late export cannot zoom the lane.
            Reveal::Waiting(_) => trace.end = 0,
            Reveal::Pcm => trace.detail.total = 0,
            Reveal::Export | Reveal::New => {}
        }
        live.window = trace.window();
        live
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

impl<P: Stored> Canvas<'_, P> {
    pub(super) fn usb_overview(&mut self, i: usize, y: u16, overview: &[u8], cursor: u8) {
        self.rect(0, y, 240, 10, BLACK);
        for x in 0_u16..234 {
            let column = peak(overview, usize::from(x), 234);
            let level = u16::from(column & 31);
            if level != 0 {
                let half = (4 * level + 15) / 31;
                let ink = Ink::tint(i, column, x < u16::from(cursor));
                self.rect(3 + x, y + 4 - half, 1, 1 + 2 * half, ink);
            }
        }
        self.rect(3 + u16::from(cursor), y, 1, 10, WHITE);
    }

    pub(super) fn live_lane(&mut self, i: usize, top: u16, trace: &Trace) {
        // The LCD shows past samples above the fixed head and the
        // decoded part of the future below. Leave the divider intact.
        let axis = [83, 156][i];
        self.rect(axis - 35, top, 71, 240 - top, BLACK);
        for y in top..240 {
            if y == HEAD {
                self.rect([RAIL, 120][i], y, 72, 1, WHITE);
            } else {
                let column = trace.column(i32::from(y) - i32::from(HEAD));
                self.usb_column(i, axis, y, column);
                self.0[usize::from(y) * WIDTH + usize::from(axis)] = AXIS.into();
            }
        }
    }

    fn usb_column(&mut self, i: usize, axis: u16, y: u16, column: u8) {
        // Five bits map 0..31 to a radius of 0..34 pixels. Add 15
        // before division for nearest rounding.
        let radius = (34 * u16::from(column & 31) + 15) / 31;
        if radius != 0 {
            self.rect(
                axis - radius,
                y,
                1 + 2 * radius,
                1,
                Ink::tint(i, column, false),
            );
        }
    }

    pub(super) fn usb_transport(
        &mut self,
        i: usize,
        state: State,
        seconds: u32,
        remaining: Option<u32>,
    ) -> Area {
        let x = [0, 240 - RAIL][i];
        let center = x + RAIL / 2;
        self.rect(x, CLOCKS, RAIL, 240 - CLOCKS, BACK);
        if let Some(reason) = state.issue() {
            self.small(center, CLOCKS, reason, APRICOT);
            self.small(center, CLOCKS + 13, "NO PLAY", MUTED);
        } else if state == State::Loading {
            self.small(center, CLOCKS, "READING", MUTED);
        } else if state == State::Ready {
            self.usb_clock(center, CLOCKS, "", seconds);
            if let Some(left) = remaining {
                self.usb_clock(center, CLOCKS + 20, "-", left);
            }
        }
        Area::new(x, CLOCKS, RAIL, 240 - CLOCKS)
    }

    fn usb_clock(&mut self, center: u16, y: u16, sign: &str, seconds: u32) {
        // Up to six bold cells fit across a rail. A long mix can need
        // four minute digits and a minus sign, or eight small cells.
        let mut line = heapless::String::<8>::new();
        let _ = write!(line, "{sign}{}:{:02}", seconds / 60, seconds % 60);
        if line.len() <= 6 {
            self.bold(center, y, &line, WHITE);
        } else {
            self.small(center, y, &line, WHITE);
        }
    }

    pub(super) fn usb_info(&mut self, i: usize, top: u16, track: &Visual, live: Stamp) {
        let rail = [0, 240 - RAIL][i];
        let center = rail + RAIL / 2;
        self.rect(rail, top, RAIL, CLOCKS - top, BACK);
        self.tempo(center, top + 4, live.bpm);
        self.small(
            center,
            top + 30,
            if live.estimated { "~BPM" } else { "BPM" },
            MUTED,
        );

        // The key can be estimated even when the tempo is supplied.
        let mut key = heapless::String::<6>::new();
        if !track.key.is_empty() {
            key = crate::browser::label(&track.key);
        } else if !live.key.is_empty() {
            let _ = write!(key, "~{}", live.key);
        }
        self.bold(center, pitch_y(top).midpoint(CLOCKS), &key, WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_digit_display_rounds_without_changing_the_catalog_or_detector() {
        let mut trace = Trace::EMPTY;
        trace.bpm = 12_749;
        let mut track = Visual::default();
        let estimate = Stamp::from_trace(&trace, &track);
        assert_eq!((estimate.bpm, estimate.estimated), (127, true));
        for (value, expected) in [(9_950, 100), (12_350, 124), (99_999, 999)] {
            track.bpm = value;
            let stamp = Stamp::from_trace(&trace, &track);
            assert_eq!((stamp.bpm, stamp.estimated), (expected, false));
        }
        track.bpm = 0;
        trace.bpm = 0;
        let unknown = Stamp::from_trace(&trace, &track);
        assert_eq!((unknown.bpm, unknown.estimated), (0, false));
    }

    #[test]
    fn remaining_uses_the_frame_rate_or_export_and_never_the_byte_cursor() {
        let mut trace = Trace::EMPTY;
        trace.progress = 191;
        assert_eq!(trace.remaining(), None);
        trace.detail.total = 751;
        trace.detail.head = 75;
        assert_eq!(trace.remaining(), Some(10));
        trace.detail.head = 752;
        assert_eq!(trace.remaining(), Some(0));
        trace.head = 10;
        for (is_48k, rate) in [(true, 48_000), (false, 44_100)] {
            trace.rate48 = is_48k;
            trace.frames = 10 * 64 + rate * 120;
            assert_eq!(trace.remaining(), Some(120));
            trace.frames += 1;
            assert_eq!(trace.remaining(), Some(121));
        }
    }

    #[test]
    fn only_the_pending_export_lane_waits_for_its_first_window() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        let mut traces = [Trace::EMPTY; 2];
        for (i, trace) in traces.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            let mut track = Visual {
                expects_detail: i == 0,
                ..Default::default()
            };
            track.overview.push(255).expect("preview");
            page.loaded[i] = Some(track);
            trace.record(8 * 64, 5, 255);
            trace.frames = 44_100;
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let row = |y: usize| (usize::from(HEAD) + y) * WIDTH;
        screen.content(&mut Canvas(&mut frame), &controls, Status::default(), |i| {
            traces[i]
        });
        assert_eq!(frame[22 * WIDTH + 10], MINT, "preview is immediate");
        assert_eq!(screen.live[0].remaining, Some(1));
        assert_eq!(frame[row(8) + 83], AXIS);
        assert_eq!(frame[row(8) + 84], Rgb565::BLACK, "no PCM flash");
        assert_eq!(frame[row(8) + 157], APRICOT, "raw file is immediate");

        let mut rows = [0; 256];
        rows[2] = 255;
        traces[0].detail.append(&rows, 256);
        let updates = screen.content(&mut Canvas(&mut frame), &controls, Status::default(), |i| {
            traces[i]
        });
        assert_eq!(updates[0], Some(Area::new(RAIL, 86, 72, 154)));
        assert_eq!(frame[row(2) + 84], MINT);
        assert_eq!(frame[row(8) + 84], Rgb565::BLACK);
    }

    #[test]
    fn early_transport_missing_detail_and_timeout_keep_pcm_until_replacement() {
        let mut controls = Controls::new();
        assert!(controls.load_usb(0));
        let mut deck = controls.decks[0];
        deck.usb_audio = State::Ready;
        let track = Visual {
            expects_detail: true,
            ..Default::default()
        };
        let mut trace = Trace::EMPTY;
        trace.record(64, 0, 255);
        let start = u32::MAX - 24;
        let mut first = trace;
        let wait = Stamp::EMPTY.next(&mut first, &track, &deck, start);
        let mut before_timeout = trace;
        let wait = wait.next(&mut before_timeout, &track, &deck, 24);
        assert_eq!(wait.window, (false, 0, 0));

        for (playing, seek, expects_detail, tick) in [
            (true, 0, true, 24),
            (false, 1, true, 24),
            (false, 0, false, 24),
            (false, 0, true, 25),
        ] {
            let mut moved = deck;
            moved.playing = playing;
            moved.seek = seek;
            let candidate = Visual {
                expects_detail,
                ..Default::default()
            };
            let mut pcm = trace;
            let shown = wait.next(&mut pcm, &candidate, &moved, tick);
            assert_eq!(shown.window, trace.window());
            assert_eq!(pcm.column(1), 255);
            let mut late = trace;
            late.detail.append(&[0; 256], 256);
            let pinned = shown.next(&mut late, &track, &deck, 26);
            assert_eq!(pinned.window, trace.window());
            assert_eq!(late.column(1), 255);
            assert_eq!(pinned.remaining, Some(4), "ANLZ can still supply time");

            let mut replacement = deck;
            replacement.cue = replacement.cue.wrapping_add(1);
            let mut next = trace;
            let fresh = pinned.next(&mut next, &track, &replacement, 27);
            assert_eq!(fresh.window, (false, 0, 0));
            assert_eq!(next.column(1), 0);
        }
    }

    #[test]
    fn exported_detail_and_preview_only_both_scroll_on_the_retained_lcd() {
        use crate::browser::View;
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
        for step in 0..10 {
            match step {
                1 => {
                    traces[0].detail.head = 5;
                    traces[1].head = 4;
                    traces[1].progress = 9;
                }
                2 => {
                    for t in &mut traces {
                        t.bpm = 12750;
                        t.key = Some("F#m");
                    }
                }
                3 => controls.overview = false,
                4 => controls.bank = Bank::Fx,
                5 => {
                    controls.overview = true;
                    traces[0].detail.head = 0;
                    traces[1].head = 0;
                }
                6 => {
                    traces[1].bpm = 12_840;
                    controls.decks[0].pitch = 19;
                    controls.decks[1].playing = false;
                }
                7 => traces[1].frames = 44_100 * 200,
                8 => {
                    traces[1].head = 690;
                    controls.decks[1].pitch = -80;
                }
                9 => traces[1].frames = 0,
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
            } else if step == 6 {
                assert_eq!(updates[2], Some(Area::new(0, pitch_y(106), RAIL, 13)));
                assert!(updates[3].is_none(), "same rounded BPM and paused clock");
            } else if step == 7 || step == 9 {
                assert_eq!(updates[3], Some(Area::new(192, CLOCKS, RAIL, 240 - CLOCKS)));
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
                assert_eq!(lcd[head + 3 * WIDTH + 84], MINT);
                assert_eq!(lcd[head + 3 * WIDTH + 157], APRICOT);
            } else if step == 1 {
                assert_eq!(lcd[head - 2 * WIDTH + 84], MINT);
                assert_eq!(lcd[head - WIDTH + 157], APRICOT);
                assert_eq!(lcd[head + 3 * WIDTH + 84], Rgb565::BLACK);
                assert_eq!(lcd[head + 3 * WIDTH + 157], Rgb565::BLACK);
            }
            for axis in [83, 156] {
                for y in 106..WIDTH {
                    let ink = if y == usize::from(HEAD) { WHITE } else { AXIS };
                    assert_eq!(lcd[y * WIDTH + axis], ink);
                }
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
        frame[head + 156] = APRICOT.into();
        Canvas(&mut frame).live_lane(0, 68, &trace);
        assert_eq!(frame[head + 84 + WIDTH], MINT);
        trace.head = 2;
        Canvas(&mut frame).live_lane(0, 68, &trace);
        assert_eq!(frame[head + 84 - WIDTH], MINT);
        assert_eq!(frame[head + 83], WHITE);
        assert_eq!(frame[head + 84 + WIDTH], Rgb565::BLACK);
        assert_eq!(frame[head + 83 + WIDTH], AXIS);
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

//! Exercise the retained one-byte surface and only the RGB565 rows that
//! would actually go to DMA. A correct scratch image alone is insufficient.
use super::*;

fn spectral(hue: u8) -> Rgb565 {
    let mask = u16::from(hue) + 1;
    let [r, g, b] = wavegraph_dj_core::band_color([mask & 1, mask >> 1 & 1, mask >> 2 & 1]);
    Rgb565::new(r >> 3, g >> 2, b >> 3)
}

struct Panel {
    controls: Controls,
    screen: Screen,
    surface: Pixels,
    lcd: [[u8; 2]; WIDTH * WIDTH],
}

impl Panel {
    fn paused() -> Self {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for i in 0..2 {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            assert!(!controls.decks[i].playing);
            page.loaded[i] = Some(Visual {
                expects_detail: true,
                ..Visual::default()
            });
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        Self {
            controls,
            screen,
            surface: blank(),
            lcd: [[0; 2]; WIDTH * WIDTH],
        }
    }

    fn draw(&mut self, traces: &[Trace; 2], ticks: u32) -> Option<Area> {
        let dirty = self.screen.content(
            &mut Canvas(&mut self.surface),
            &self.controls,
            Status {
                ticks,
                ..Status::default()
            },
            |i| traces[i],
        );
        for area in dirty.into_iter().flatten() {
            for y in area.y..area.y + area.h {
                let start = usize::from(y) * WIDTH + usize::from(area.x);
                area.pack_row(
                    &self.surface,
                    y,
                    &mut self.lcd[start..start + usize::from(area.w)],
                );
            }
        }
        dirty[0]
    }

    fn check(&self, x: usize, y: usize, ink: Rgb565) {
        assert_eq!(
            self.lcd[y * WIDTH + x],
            ink.into_storage().to_be_bytes(),
            "LCD ({x}, {y})"
        );
    }
}

#[test]
fn measured_bins_reach_both_sides_of_the_playhead_in_every_layout() {
    // A 256-bin PCM ring cannot hold the whole four-second lane.
    // Exercise each half with its own complete, contiguous interval,
    // crossing the ring seam in both directions. The other deck uses
    // a different phase of the seven-hue palette.
    for rate48 in [false, true] {
        for exported in [false, true] {
            for future in [false, true] {
                let rate = if rate48 { 48_000 } else { 44_100 };
                let stride = if exported { rate / 75 } else { LIVE_FRAMES };
                let head = 512 * stride;
                let bin = head / LIVE_FRAMES;
                let first = if future { bin - 16 } else { bin - 224 };
                let mut traces = [Trace::EMPTY; 2];
                let hue = |b: u32, deck: usize| u8::try_from(b % 7).expect("hue") + [0, 1][deck];
                for (deck, trace) in traces.iter_mut().enumerate() {
                    trace.rate48 = rate48;
                    trace.position(head);
                    if exported {
                        for _ in 0..3 {
                            trace.detail.append(&[0xff; 256], 1024);
                        }
                    }
                    for b in first..first + 256 {
                        trace.record(b * LIVE_FRAMES, 0, (hue(b, deck) % 7) << 5 | 31);
                    }
                }
                let mut panel = Panel::paused();
                for (bank, overview, top) in [
                    (Bank::Mix, true, 86),
                    (Bank::Mix, false, 68),
                    (Bank::Fx, false, 106),
                    (Bank::Master, false, 88),
                    (Bank::Master, true, 106),
                    (Bank::Fx, true, 106),
                ] {
                    panel.controls.overview = overview;
                    panel.controls.bank = bank;
                    panel.draw(&traces, 0);

                    // Independently project every source bin onto its nearest
                    // row. All heights tie, so the first measured bin wins.
                    let mut bins = [None; WIDTH];
                    let half = 2 * rate;
                    let span = 2 * half;
                    for n in 512 - half / stride..=512 + half / stride {
                        let position = n * stride + half - head;
                        let y = top + (position * (240 - top) + half) / span;
                        if y < 240 {
                            bins[usize::try_from(y).expect("row")]
                                .get_or_insert(n * stride / LIVE_FRAMES);
                        }
                    }
                    let top = usize::try_from(top).expect("lane top");
                    let needle = top.midpoint(WIDTH);
                    let rows = if future {
                        needle + 1..WIDTH
                    } else {
                        top..needle
                    };
                    for y in rows {
                        let b = bins[y].expect("at least one bin per row");
                        for (deck, axis) in [83, 156].into_iter().enumerate() {
                            let expected = spectral(hue(b, deck) % 7);
                            panel.check(axis - 1, y, expected);
                            panel.check(axis + 1, y, expected);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_colorless_export_row_cannot_borrow_its_neighbors_cue_color() {
    let mut trace = Trace::EMPTY;
    trace.rate48 = true;
    trace.detail.rgb = true;
    let mut rows = [0; 128];
    rows[0] = 31;
    rows[1] = 0xff;
    trace.detail.append(&rows, 128);
    let mut cue = CuePreview::EMPTY;
    for _ in 0..2 {
        for (frame, offset, expected) in [(0, 0, 31), (640, 1, 0xff)] {
            let peak = trace.display_peak(frame, offset);
            assert_eq!(cue.column(&trace, frame, 640, peak), expected);
        }
    }
}

#[test]
fn a_stopped_jog_keeps_the_same_color_beyond_the_pcm_lead() {
    for rate48 in [false, true] {
        let mut panel = Panel::paused();
        let mut traces = [Trace::EMPTY; 2];
        traces[0].rate48 = rate48;
        let stride = traces[0].rate() / 75;
        let mut export = [0; 128];
        export[64] = (3 << 5) | 31;
        traces[0].detail.rgb = true;
        for chunk in [&[0; 128], &export, &[0; 128]] {
            traces[0].detail.append(chunk, 384);
        }

        // A single treble peak at row 192 starts 1.6 seconds ahead.
        // Even red PCM arriving during the jog cannot recolor it.
        traces[0].position(72 * stride);
        panel.draw(&traces, 0);
        panel.check(84, 225, spectral(3));
        traces[0].record(192 * stride, 0, 31);
        traces[0].position(312 * stride);
        panel.draw(&traces, 1);
        panel.check(84, 101, spectral(3));
        traces[0].position(72 * stride);
        panel.draw(&traces, 2);
        panel.check(84, 225, spectral(3));
        assert_eq!(panel.draw(&traces, 3), None);
    }
}

#[test]
fn paused_first_bin_reveals_color_on_timeout_without_more_audio() {
    let mut panel = Panel::paused();
    let mut traces = [Trace::EMPTY; 2];
    for bin in 0..=18 {
        traces[0].record(bin * LIVE_FRAMES, 0, 31);
    }
    let start = u32::MAX - 24;
    panel.draw(&traces, start);
    panel.check(84, 171, Rgb565::BLACK);
    assert_eq!(panel.draw(&traces, 24), None);
    assert_eq!(panel.draw(&traces, 25), Some(Area::new(RAIL, 86, 72, 154)));
    panel.check(84, 171, spectral(0));
    assert_eq!(panel.draw(&traces, 26), None);
}

#[test]
fn late_spectrum_replaces_green_without_moving_the_playhead_or_queue_end() {
    for rate48 in [false, true] {
        let mut panel = Panel::paused();
        let mut traces = [Trace::EMPTY; 2];
        let mut export = [0; 256];
        export[16] = 0xff;
        let pos = 16 * if rate48 { 640 } else { 588 };
        traces[1].rate48 = rate48;
        traces[1].detail.append(&export, 256);
        traces[1].record(pos, 5, 0);
        panel.draw(&traces, 0);
        panel.check(157, 171, rgb565(wavegraph_dj_core::WAVEFORM_FALLBACK));
        let end = traces[1].end;
        traces[1].record(pos, 5, (3 << 5) | 9);
        assert_eq!(traces[1].end, end);
        assert_eq!(panel.draw(&traces, 1), Some(Area::new(120, 86, 72, 154)));
        panel.check(157, 171, spectral(3));
        panel.check(190, 171, spectral(3));
        assert_eq!(panel.draw(&traces, 2), None);
    }
}

#[test]
fn recalled_hue_survives_pcm_eviction_but_never_crosses_tracks() {
    for rate48 in [false, true] {
        let mut panel = Panel::paused();
        let mut traces = [Trace::EMPTY; 2];
        // Row 128 starts on a live bin boundary at both sample rates.
        // It lands 66 pixels below the playhead in the default layout.
        let mut export = [0; 256];
        export[128] = 31;
        let pos = 128 * if rate48 { 640 } else { 588 };
        traces[0].rate48 = rate48;
        traces[0].detail.append(&export, 256);
        traces[0].record(pos, 0, (4 << 5) | 18);
        panel.draw(&traces, 0);
        panel.check(84, 229, spectral(4));

        // A cue can restore the export before the decoder catches up.
        traces[0].end = 0;
        assert!(panel.draw(&traces, 1).is_some());
        panel.check(84, 229, spectral(4));
        traces[0].generation += 1;
        assert!(panel.draw(&traces, 2).is_some());
        panel.check(84, 229, rgb565(wavegraph_dj_core::WAVEFORM_FALLBACK));
    }
}

#[test]
fn exported_cue_caches_the_hue_of_each_live_bin_under_the_row() {
    for rate48 in [false, true] {
        let mut trace = Trace::EMPTY;
        trace.rate48 = rate48;
        trace.detail.append(&[0xeb; 256], 256);
        for i in 0..=128 {
            let hue = u8::try_from(i % 7).expect("palette");
            trace.record(i * LIVE_FRAMES, 0, (hue << 5) | 22);
        }
        let mut preview = CuePreview::EMPTY;
        Canvas(&mut blank()).live_lane(0, 86, &trace, 0, &Cues::EMPTY, &mut preview);
        for (i, &peak) in preview.peaks[..=128].iter().enumerate() {
            let hue = u8::try_from(i % 7).expect("palette");
            assert_eq!(peak, (hue << 5) | 11, "cue bin {i}");
        }
    }
}

#[test]
fn two_starved_decks_refill_only_the_decoded_part_on_pause() {
    let mut panel = Panel::paused();
    let mut traces = [Trace::EMPTY; 2];
    // A running deck has reached the end of available PCM, with PWV3
    // still covering the lane. Let both rings run into the wrap.
    for (i, trace) in traces.iter_mut().enumerate() {
        trace.rate48 = i == 1;
        trace.position(512 * (trace.rate() / 75));
        for _ in 0..3 {
            trace.detail.append(&[0xff; 256], 1024);
        }
        let bin = trace.head / 8;
        for b in bin - 224..bin {
            trace.record(b * LIVE_FRAMES, 0, 31);
        }
        panel.controls.decks[i].playing = true;
    }
    let fallback = rgb565(wavegraph_dj_core::WAVEFORM_FALLBACK);
    panel.draw(&traces, 0);
    for x in [84, 157] {
        panel.check(x, 159, spectral(0));
        panel.check(x, 167, fallback);
        panel.check(x, 213, fallback);
    }
    for deck in &mut panel.controls.decks {
        deck.playing = false;
    }
    panel.draw(&traces, 1);
    for x in [84, 157] {
        panel.check(x, 167, fallback);
    }
    // Eight 1152-frame packets fit in the standard forward reserve.
    // The near future must repaint even though neither needle moves.
    for (i, trace) in traces.iter_mut().enumerate() {
        let at = trace.head * 64;
        for frame in (at..at + 8 * 1152).step_by(64) {
            trace.record(frame, 0, ([2, 3][i] << 5) | 31);
        }
    }
    panel.draw(&traces, 2);
    for (x, hue) in [(84, 2), (157, 3)] {
        panel.check(x, 159, spectral(0));
        panel.check(x, 167, spectral(hue));
        panel.check(x, 213, fallback);
    }
    assert_eq!(panel.draw(&traces, 3), None);
}

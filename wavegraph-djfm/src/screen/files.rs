//! Keep the two live deck headers above a six-row USB directory. A turn
//! repaints just the old and new selections and the details strip.
use super::*;
use crate::browser::{Icon, View};

const LIST: u16 = 58;
const ROW: u16 = 24;
const DETAILS: u16 = LIST + 6 * ROW;
const CELL: u16 = 6;

fn inset(icon: Icon) -> u16 {
    if icon == Icon::Track { 2 } else { 18 }
}

impl View {
    /// The wall clock runs at 100 Hz, even when audio refills delay a paint.
    /// Hold the opening for a second, move 40 pixels per second, then hold
    /// the final bracket for 1.25 seconds before returning to the title.
    fn scroll(&self, elapsed: u32) -> u16 {
        let Some(row) = self.items.get(self.selected) else {
            return 0;
        };
        let width = u16::try_from(self.line.len()).expect("bounded LCD line") * CELL;
        let travel = width.saturating_sub(240 - inset(row.icon));
        if travel == 0 {
            return 0;
        }
        // Each cell and inset is an even number of pixels. At 2.5 ticks
        // per pixel this gives an integral number of ticks for the trip.
        let period = 100 + u32::from(travel) * 5 / 2 + 125;
        let ticks = (elapsed % period).saturating_sub(100);
        u16::try_from(ticks * 2 / 5)
            .expect("one bounded trip")
            .min(travel)
    }

    /// Move by the smallest displacement that keeps the cursor on screen.
    /// Retain only display labels. All loads, size and metadata still
    /// belong to the absolute selection in the new USB snapshot.
    fn follow(&mut self, old: &Self) {
        if self.location != old.location
            || self.folder != old.folder
            || self.volume != old.volume
            || self.offline.is_some()
            || old.offline.is_some()
            || self.items.is_empty()
            || old.items.is_empty()
        {
            return;
        }
        let width = self.items.capacity();
        let selected = self.offset.saturating_add(self.selected);
        let first = old
            .offset
            .clamp(selected.saturating_sub(width - 1), selected);
        let end = self.offset.saturating_add(self.items.len());
        let prior_end = old.offset.saturating_add(old.items.len());
        let last = end.max(prior_end);
        let mut rows = heapless::Vec::new();
        for index in first..first.saturating_add(width).min(last) {
            let item = index
                .checked_sub(self.offset)
                .and_then(|i| self.items.get(i))
                .or_else(|| old.items.get(index.checked_sub(old.offset)?));
            let Some(item) = item else {
                // A fast spin skipped a whole screen. Show the new
                // snapshot directly instead of filling a gap with guesses.
                return;
            };
            let _ = rows.push(item.clone());
        }
        self.more = last > first.saturating_add(width)
            || if end >= prior_end {
                self.more
            } else {
                old.more
            };
        self.selected = selected.saturating_sub(first);
        self.offset = first;
        self.items = rows;
    }
}

impl Screen {
    /// Use the final LCD rows, which may straddle two USB snapshots.
    pub(crate) fn pages(&self) -> [bool; 2] {
        self.page.as_ref().map_or([false; 2], View::pages)
    }

    pub(crate) fn set_page(&mut self, next: View) {
        self.next = Some(next);
    }

    pub(super) fn track(&self, index: usize) -> Option<&crate::browser::Visual> {
        self.next.as_ref().or(self.page.as_ref())?.loaded[index].as_ref()
    }

    pub(super) fn changed(&self, index: usize) -> bool {
        self.next.as_ref().is_some_and(|page| {
            self.page
                .as_ref()
                .and_then(|old| old.loaded[index].as_ref())
                != page.loaded[index].as_ref()
        })
    }

    pub(super) fn files(
        &mut self,
        canvas: &mut Canvas<'_, impl Stored>,
        controls: &Controls,
        status: Status,
    ) -> [Option<Area>; 6] {
        let mut dirty = [None; 6];
        let fresh = self.previous.is_none_or(|(old, _)| !old.browser.open);
        let (old, prior) = self.previous.unwrap_or((*controls, status));
        self.previous = Some((*controls, status));
        if fresh {
            canvas.0.fill(BLACK.into());
        }

        // LOAD can change the title without moving the cursor. The
        // focused deck and both controller indicators stay independent.
        for i in 0..2 {
            let usb = self
                .track(i)
                .map(|track| track.title.as_str())
                .or(controls.decks[i].usb.then_some("EMPTY"));
            dirty[4 + i] = canvas.header(
                i,
                [0, 19][i],
                usb,
                (controls, &status),
                (!fresh && !self.changed(i)).then_some((&old, &prior)),
            );
        }
        if self.page.is_none() && self.next.is_none() {
            self.next = Some(View::message("Scanning USB", "Looking for a FAT32 drive"));
        }
        if !fresh && let (Some(old), Some(next)) = (&self.page, &mut self.next) {
            next.follow(old);
        }
        let before = self.page.as_ref();
        let page = self.next.as_ref().or(before).expect("initial view");
        // Repeated USB snapshots, PRESETS turns, and background updates
        // for other rows must not rewind a title being read.
        let reset = fresh
            || self.next.is_some()
                && before.is_none_or(|p| {
                    p.location != page.location
                        || p.folder != page.folder
                        || p.volume != page.volume
                        || p.offset.saturating_add(p.selected)
                            != page.offset.saturating_add(page.selected)
                        || p.line != page.line
                });
        let last = before.map_or(0, |p| p.scroll(prior.ticks.wrapping_sub(self.scroll_start)));
        if reset {
            self.scroll_start = status.ticks;
        }
        let shift = page.scroll(status.ticks.wrapping_sub(self.scroll_start));
        let mut destination_changed = controls.focus != old.focus;
        if fresh || self.next.is_some() {
            if fresh
                || before.is_none_or(|p| {
                    p.offline != page.offline
                        || p.folder != page.folder
                        || p.items != page.items
                        || p.offset != page.offset
                        || p.more != page.more
                })
            {
                canvas.directory(page, controls.focus, shift);
                dirty[0] = Some(Area::new(0, 38, 240, 202));
                destination_changed = false;
            } else if let Some(old) = before
                && old != page
            {
                if old.selected != page.selected {
                    for (slot, index) in [old.selected, page.selected].into_iter().enumerate() {
                        dirty[slot] = Some(canvas.row(page, index, shift));
                    }
                }
                canvas.details(page);
                dirty[2] = Some(Area::new(0, DETAILS, 240, 18));
            }
        }
        if dirty[0].is_none() && shift != last && page.items.get(page.selected).is_some() {
            dirty[0] = Some(canvas.row_text(page, page.selected, shift));
        }
        if let Some(page) = self.next.take() {
            self.page = Some(page);
        }
        // PRESETS is local. Redraw the destination even if the USB task
        // is still reading and has not published a new directory.
        if destination_changed && self.page.as_ref().is_some_and(|p| p.offline.is_none()) {
            dirty[3] = Some(canvas.destination(controls.focus));
        }
        if fresh {
            dirty = [None; 6];
            dirty[0] = Some(Area::new(0, 0, 240, 240));
        }
        dirty
    }
}

impl<P: Stored> Canvas<'_, P> {
    fn left(&mut self, x: u16, y: u16, text: &str, color: Ink) {
        self.small(
            x + 3 * u16::try_from(text.len()).expect("LCD cells"),
            y,
            text,
            color,
        );
    }

    fn directory(&mut self, page: &View, focus: usize, shift: u16) {
        self.rect(0, 38, 240, 202, BACK);
        self.rect(0, 38, 240, 20, INK);
        self.rect(4, 41, 28, 14, ICE);
        self.bold(18, 42, "USB", INK);
        self.left(38, 43, &page.folder, WHITE);
        self.rect(0, 220, 240, 20, PLATE);
        if let Some((title, hint)) = page.offline {
            self.bold(120, 114, title, WHITE);
            self.small(120, 134, hint, ICE);
            self.small(120, 225, "HOME  Decks", WHITE);
            return;
        }

        let number = page.offset.saturating_add(1);
        let mut count = heapless::String::<16>::new();
        if number > 9999 {
            let _ = count.push_str("9999+");
        } else {
            let _ = write!(count, "{number:02}");
        }
        self.small(218, 43, &count, ICE);
        if page.items.is_empty() {
            self.small(120, 110, "No music files or folders", MUTED);
        }
        for i in 0..page.items.len() {
            self.row(page, i, shift);
        }
        self.details(page);
        self.left(4, 225, "PRESETS", WHITE);
        self.destination(focus);
        self.left(90, 225, "SEL Open/Load", WHITE);
        self.left(176, 225, "HOME Decks", WHITE);
    }

    fn destination(&mut self, focus: usize) -> Area {
        self.rect(49, 223, 36, 14, PLATE);
        for (i, x) in [51, 70].into_iter().enumerate() {
            self.deck_label(i, x, 225, focus);
        }
        Area::new(49, 223, 36, 14)
    }

    fn row(&mut self, page: &View, index: usize, shift: u16) -> Area {
        let row = &page.items[index];
        let y = LIST + ROW * u16::try_from(index).expect("six rows");
        let selected = index == page.selected;
        let bg = if selected {
            ICE
        } else if page.offset.saturating_add(index).is_multiple_of(2) {
            BACK
        } else {
            PLATE
        };
        self.rect(0, y, 240, ROW, bg);
        if row.icon == Icon::Drive {
            // Only the virtual drive shortcut has a plug. A directory
            // named Files on disk keeps its ordinary folder glyph.
            let ink = if selected { INK } else { MINT };
            self.rect(1, y + 8, 9, 8, ink);
            self.rect(10, y + 9, 5, 6, ink);
            self.rect(9, y + 9, 1, 6, bg);
            self.rect(12, y + 10, 1, 1, bg);
            self.rect(12, y + 13, 1, 1, bg);
            self.rect(3, y + 11, 2, 2, bg);
        } else if row.icon == Icon::Folder {
            let accent = if selected { INK } else { APRICOT };
            self.rect(1, y + 6, 6, 3, accent);
            self.rect(1, y + 8, 12, 9, accent);
            self.rect(2, y + 10, 10, 1, bg);
        }
        self.row_text(page, index, shift);
        Area::new(0, y, 240, ROW)
    }

    fn row_text(&mut self, page: &View, index: usize, shift: u16) -> Area {
        let row = &page.items[index];
        let x = inset(row.icon);
        let y = LIST + ROW * u16::try_from(index).expect("six rows") + 7;
        if index != page.selected {
            self.left(x, y, &row.title, WHITE);
        } else {
            self.rect(x, y, 240 - x, 10, ICE);
            // Drop whole cells before rasterizing and let the canvas clip
            // both partial glyphs. One extra cell covers the right edge.
            let line = if shift == 0 {
                row.title.as_str()
            } else {
                page.line.as_str()
            };
            let start = usize::from(shift / CELL);
            let visible = &line[start..line.len().min(start + 41)];
            let half = u16::try_from(visible.len()).expect("visible cells") * (CELL / 2);
            self.small(x + half - shift % CELL, y, visible, INK);
            // A partial glyph may extend into the left margin. Erase
            // only its overhang, clipped at the edge of the LCD.
            let overhang = (shift % CELL).min(x);
            if overhang != 0 {
                self.rect(x - overhang, y, overhang, 10, ICE);
            }
        }
        Area::new(x, y, 240 - x, 10)
    }

    fn details(&mut self, page: &View) {
        self.rect(0, DETAILS, 240, 18, INK);
        if let Some(note) = page.notice {
            self.left(6, DETAILS + 3, note, WHITE);
            return;
        } else if !page.detail.is_empty() {
            self.left(6, DETAILS + 3, &page.detail, ICE);
            return;
        }
        self.left(6, DETAILS + 3, "ARP to rescan", MUTED);
        if let Some(bytes) = page.bytes {
            let mut size = heapless::String::<20>::new();
            if bytes < 1_000_000 {
                let _ = write!(size, "{bytes} B");
            } else {
                let _ = write!(size, "{}.{} MB", bytes / 1_000_000, bytes / 100_000 % 10);
            }
            self.left(
                234 - 6 * u16::try_from(size.len()).expect("size label"),
                DETAILS + 3,
                &size,
                WHITE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::Item;
    use fm1_controls::Encoder;

    #[test]
    fn long_selection_scrolls_with_a_fixed_two_pixel_left_margin() {
        let page = |selected| {
            let mut p = View {
                selected,
                ..View::default()
            };
            p.push_track(
                "Feeling of the Raindrop (Original Mix)",
                12_700,
                wavegraph_media::key::Key::from_label("Fm"),
                "FLAC",
            );
            p.push_track("Short", 0, None, "MP3");
            p
        };
        let mut controls = Controls::new();
        controls.browser.select();
        let mut screen = Screen::new();
        let mut image = blank();
        let start = u32::MAX - 90;
        let tick = |n| Status {
            ticks: start.wrapping_add(n),
            ..Status::default()
        };
        let line = page(0).line;
        let strip = 65 * WIDTH..75 * WIDTH;
        let mut expected = blank();
        let mut check = |image: &Pixels, left: u16, text: &str| {
            let mut canvas = Canvas(&mut expected);
            canvas.rect(0, 65, 240, 10, ICE);
            canvas.left(left, 65, text, INK);
            canvas.rect(0, 65, 2, 10, ICE);
            assert_eq!(image[strip.clone()], expected[strip.clone()]);
        };
        screen.set_page(page(0));
        screen.draw(&mut image, &controls, tick(0));
        check(&image, 2, &line[..40]);
        let before = image;
        for (elapsed, x) in [(100, 0), (103, 1), (113, 5), (115, 6), (130, 12)] {
            // Incoming snapshots while audio is decoding must not restart the line.
            screen.set_page(page(0));
            let dirty = screen.draw(&mut image, &controls, tick(elapsed));
            assert_eq!(dirty[0], (x != 0).then_some(Area::new(2, 65, 238, 10)));
            assert!(dirty[1..].iter().all(Option::is_none));
            assert_eq!(before[..strip.start], image[..strip.start]);
            assert_eq!(before[strip.end..], image[strip.end..]);
            for y in 65..75 {
                let at = y * WIDTH;
                assert_eq!(image[at..at + 2], before[at..at + 2]);
                assert_eq!(
                    image[at + 2..at + WIDTH - x],
                    before[at + 2 + x..at + WIDTH]
                );
            }
        }
        // Two extra pixels travel in five ticks so the last cell reaches the edge.
        let end = 105 + 15 * u32::try_from(line.len() - 40).expect("short line");
        screen.draw(&mut image, &controls, tick(end));
        check(&image, 0, &line[line.len() - 40..]);
        assert_eq!(
            screen.draw(&mut image, &controls, tick(end + 124)),
            [None; 6]
        );
        screen.draw(&mut image, &controls, tick(end + 125));
        assert_eq!(image, before);
        screen.draw(&mut image, &controls, tick(end + 260));
        screen.set_page(page(1));
        screen.draw(&mut image, &controls, tick(end + 261));
        assert_eq!(
            screen.draw(&mut image, &controls, tick(end + 700)),
            [None; 6]
        );
        screen.set_page(page(0));
        screen.draw(&mut image, &controls, tick(end + 701));
        assert_eq!(image, before);
    }

    #[test]
    fn presets_updates_the_destination_over_metadata_without_a_usb_refresh() {
        let mut controls = Controls::new();
        controls.browser.select();
        let mut page = View {
            detail: "Unit  128.50  5A".try_into().expect("metadata"),
            ..View::default()
        };
        page.items.push(Item::default()).expect("row");
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut image = blank();
        let status = Status::default();
        screen.draw(&mut image, &controls, status);
        let a = image;
        for (turn, focus) in [(1, 1), (-1, 0)] {
            controls.apply(
                |_| false,
                |_| false,
                |e| if e == Encoder::Presets { turn } else { 0 },
            );
            let dirty = screen.draw(&mut image, &controls, status);
            assert_eq!(dirty[3], Some(Area::new(49, 223, 36, 14)));
            assert!(dirty[4].is_some() && dirty[5].is_some());
            assert!(dirty[..3].iter().all(Option::is_none));
            assert_eq!(image[38 * WIDTH..220 * WIDTH], a[38 * WIDTH..220 * WIDTH]);
            for (i, x) in [51, 70].into_iter().enumerate() {
                let color = if focus == i { DECK[i] } else { PLATE };
                assert_eq!(image[223 * WIDTH + x], PLATE);
                assert_eq!(image[230 * WIDTH + x + 8], color);
            }
            assert_eq!(screen.draw(&mut image, &controls, status), [None; 6]);
        }
        assert!(image == a);
    }

    #[test]
    fn mix_fx_and_picker_draw_identical_title_rows() {
        let mut controls = Controls::new();
        let mut page = View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = crate::stream::State::Ready;
            controls.decks[i].playing = true;
            *slot = Some(crate::browser::Visual {
                title: ["Acid Groove", "012345678901234567890123456789"][i]
                    .try_into()
                    .expect("title fits"),
                ..Default::default()
            });
        }
        let status = Status::default();
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = blank();
        screen.draw(&mut frame, &controls, status);
        let mix = frame;

        controls.bank = Bank::Fx;
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[..18 * WIDTH], mix[..18 * WIDTH]);
        assert_eq!(frame[19 * WIDTH..37 * WIDTH], mix[28 * WIDTH..46 * WIDTH]);

        // The picker omits the overview between the two title rows.
        controls.browser.select();
        screen.draw(&mut frame, &controls, status);
        assert_eq!(frame[..18 * WIDTH], mix[..18 * WIDTH]);
        assert_eq!(frame[19 * WIDTH..37 * WIDTH], mix[28 * WIDTH..46 * WIDTH]);
    }

    #[test]
    fn equal_titles_align_and_crossfader_motion_stays_in_its_cell() {
        let mut controls = Controls::boot();
        controls.focus = 1;
        let status = Status::default();
        let mut frame = blank();
        for name in ["EMPTY", "012345678901234567890123456789"] {
            for i in 0..2 {
                Canvas(&mut frame).header(i, [0, 19][i], Some(name), (&controls, &status), None);
            }
            // Both titles keep all thirty cells regardless of focus.
            let mut visible = false;
            for row in 4..14 {
                for x in 18..198 {
                    let a = row * WIDTH + x;
                    let b = a + 19 * WIDTH;
                    visible |= frame[a] == WHITE;
                    assert_eq!(frame[a] == WHITE, frame[b] == WHITE, "{name} at {x},{row}");
                }
            }
            assert!(visible);

            // The triangle stays beside B even for a short name.
            let tip = (19 + 9) * WIDTH + 14;
            let tail = (19 + 5) * WIDTH + 10;
            assert_eq!([frame[tip], frame[tail]], [DECK[1]; 2]);
            let before = controls;
            controls.crossfader = 127 - controls.crossfader;
            let dirty = Canvas(&mut frame).header(
                1,
                19,
                Some(name),
                (&controls, &status),
                Some((&before, &status)),
            );
            assert_eq!(dirty, Some(Area::new(199, 22, 40, 12)));
            assert_eq!([frame[tip], frame[tail]], [DECK[1]; 2]);
        }
    }

    #[test]
    fn late_load_replaces_one_title_and_its_trace_after_home() {
        let mut screen = Screen::new();
        let mut c = Controls::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut status = Status::default();
        let mut page = View::default();
        screen.set_page(page.clone());
        screen.draw(&mut frame, &c, status);
        status.ticks = 200;
        screen.draw(&mut frame, &c, status);
        let demo = frame;

        // The title arrives after the picker has already closed. The
        // next page has identical labels, with analysis now available.
        assert!(c.load_usb(0));
        page.loaded[0] = Some(crate::browser::Visual {
            title: "Warehouse".try_into().expect("title"),
            ..Default::default()
        });
        screen.set_page(page.clone());
        screen.draw(&mut frame, &c, status);
        assert_ne!(frame[..18 * WIDTH], demo[..18 * WIDTH]);
        assert_eq!(frame[28 * WIDTH..56 * WIDTH], demo[28 * WIDTH..56 * WIDTH]);
        let track = page.loaded[0].as_mut().expect("deck A");
        track.overview.push(0xff).expect("one column");
        screen.set_page(page.clone());
        screen.draw(&mut frame, &c, status);
        assert_eq!(
            frame[22 * WIDTH + 4],
            rgb565(wavegraph_dj_core::WAVEFORM_FALLBACK)
        );
        // The static preview belongs in the overview only. Waiting for
        // the decoder must not paint it as time-based PCM.
        assert_eq!(frame[180 * WIDTH + 82], Rgb565::BLACK);
        assert_eq!(frame[180 * WIDTH + 83], AXIS);

        // The reader can finish after the browser has returned to the
        // decks. Invalidate both the title and the rail on format failure.
        c.decks[0].usb_audio = crate::stream::State::Unsupported(crate::stream::Format::Block);
        let dirty = screen.draw(&mut frame, &c, status);
        assert_eq!(dirty[0], Some(Area::new(0, 0, 240, 240)));
        assert_eq!(screen.draw(&mut frame, &c, status), [None; 6]);
        status.ticks = 400;
        screen.draw(&mut frame, &c, status);

        c.clear_usb();
        screen.set_page(View::message("Waiting for USB", "FAT32"));
        screen.draw(&mut frame, &c, status);
        assert!(frame == demo);
    }

    #[test]
    fn scrolling_keeps_the_absolute_selection_across_cached_screens() {
        let page = |offset: usize, selected| {
            let mut page = View {
                offset,
                selected,
                ..View::default()
            };
            for i in offset..offset + 6 {
                page.items
                    .push(Item {
                        title: i.to_string().as_str().try_into().expect("label"),
                        ..Item::default()
                    })
                    .expect("row");
            }
            page
        };
        let mut current = page(0, 5);
        for (offset, selected, first) in [(6, 0, 1), (6, 1, 2), (0, 5, 2), (0, 1, 1)] {
            let mut next = page(offset, selected);
            next.follow(&current);
            assert_eq!(next.offset, first);
            assert_eq!(next.pages(), [true, true]);
            assert_eq!(
                next.items[next.selected].title.as_str(),
                (offset + selected).to_string().as_str()
            );
            current = next;
        }
        let mut different = page(6, 0);
        different.location = 1;
        different.follow(&current);
        assert_eq!(different.offset, 6);
    }

    #[test]
    fn edits_disconnect_and_dialog_expiry_leave_no_stale_rows() {
        let mut c = Controls::new();
        let mut s = Status::default();
        let mut page = View::default();
        page.folder.push('/').expect("root");
        for name in ["Silver Box", "Night Shift"] {
            page.items
                .push(Item {
                    title: name.try_into().expect("title"),
                    icon: Icon::Track,
                })
                .expect("row");
        }
        let mut screen = Screen::new();
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut lcd = frame;
        let mut fresh = frame;
        for step in 0..10 {
            match step {
                0 => {}
                1 | 8 => c.browser.browse(1),
                2 => {
                    page.selected = 1;
                    page.bytes = Some(5_000_000);
                }
                3 => {
                    page.loaded[1] = Some(crate::browser::Visual {
                        title: "Night Shift.mp3".try_into().expect("name"),
                        ..Default::default()
                    });
                    assert!(c.load_usb(1));
                }
                4 => s.ticks = 200,
                5 => {
                    page = View::message("Waiting for USB", "Connect a powered FAT32 stick");
                    c.clear_usb();
                }
                6 | 9 => c.browser.open = false,
                7 => page = View::default(),
                _ => unreachable!(),
            }
            screen.set_page(page.clone());
            for area in screen.draw(&mut frame, &c, s).into_iter().flatten() {
                if step == 2 {
                    assert!(area.h <= ROW);
                }
                for y in area.y..area.y + area.h {
                    let x = usize::from(y) * WIDTH + usize::from(area.x);
                    let span = x..x + usize::from(area.w);
                    lcd[span.clone()].copy_from_slice(&frame[span]);
                }
            }
            let mut full = Screen::new();
            full.set_page(page.clone());
            if step == 4 {
                full.draw(&mut fresh, &c, Status::default());
                full.previous = None;
            }
            full.draw(&mut fresh, &c, s);
            assert!(lcd == fresh, "step {step}");
            assert_eq!(screen.draw(&mut frame, &c, s), [None; 6]);
        }
    }
}

//! Paint the export's analysis or the live PCM envelope. An ANLZ
//! column gives unsigned height and intensity, so mirror it about the
//! center line. It cannot recover the signed extrema of the original PCM.
use super::*;
use crate::{
    browser::Visual,
    stream::{LIVE_FRAMES, State, Trace},
};
use wavegraph_dj_core::Cues;
#[cfg(test)]
use wavegraph_media::key::Key as MusicalKey;

const CLOCKS: u16 = 197;

/// The 26-pixel digits and the BPM caption need 42 rows. Divide the
/// space from there to the clocks between the pitch and key readouts,
/// leaving a gap before, between, and after their two 13-row cells.
pub(super) fn pitch_y(top: u16) -> u16 {
    let first = top + 42;
    first + (CLOCKS - first - 2 * 13) / 3
}

/// Give the exported detail a chance to arrive before showing a shorter
/// decoded preview. Both sources use the same four-second viewport.
#[derive(Clone, Copy, Debug)]
enum Reveal {
    New,
    Waiting(u32),
    Visible,
}

/// The LCD only needs the positions and labels from its last update.
/// Keep both waveform buffers in the player instead of copying them
/// into the retained display state.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stamp {
    pub generation: u32,
    reveal: Reveal,
    pub spinner: Option<u8>,
    pub window: crate::stream::PeakWindow,
    pub cursor: Option<u8>,
    pub bpm_tenths: u32,
    pub estimated: bool,
    pub key: &'static str,
    pub remaining: Option<u32>,
    pub overview: (u32, u32),
    pub end_frame: u32,
}

impl Stamp {
    pub const EMPTY: Self = Self {
        generation: 0,
        reveal: Reveal::New,
        spinner: None,
        window: crate::stream::PeakWindow::EMPTY,
        cursor: Some(0),
        bpm_tenths: 0,
        estimated: false,
        key: "",
        remaining: None,
        overview: (0, 0),
        end_frame: 0,
    };
    fn from_trace(trace: &Trace, track: &Visual, deck: &Settings) -> Self {
        // Both sources report hundredths of the recording's BPM. Let the
        // transport apply the same tempo as the audio before rounding.
        let supplied = (1..100_000).contains(&track.bpm);
        let bpm_tenths = deck.bpm_tenths(if supplied { track.bpm } else { trace.bpm });
        Self {
            generation: trace.generation,
            reveal: Reveal::New,
            spinner: None,
            window: trace.window(),
            // A byte offset from a decoder scanning a VBR file says
            // nothing about the requested position. Wait for a time base.
            cursor: (deck.usb_audio != State::Seeking
                || deck.seek == 0
                || trace.frames != 0
                || trace.detail.head < trace.detail.total)
                .then(|| trace.cursor()),
            bpm_tenths,
            estimated: !supplied && bpm_tenths != 0,
            key: trace.key.unwrap_or_default(),
            remaining: trace.remaining(),
            overview: (trace.end, trace.revision),
            // The export can supply the end before its first full window
            // arrives. A zero length means the end is still unknown.
            end_frame: if trace.frames != 0 {
                trace.frames
            } else {
                trace
                    .detail
                    .total
                    .saturating_mul(if trace.rate48 { 640 } else { 588 })
            },
        }
    }

    /// Sample the real window before the reveal policy masks any peaks.
    /// The live preview can appear while an export is still in flight.
    /// Once the first window arrives, later refills never restart the dots.
    pub(super) fn spinner(
        &self,
        trace: &Trace,
        track: &Visual,
        deck: &Settings,
        now: u32,
    ) -> Option<u8> {
        let initial = self.generation != trace.generation
            || matches!(self.reveal, Reveal::New)
            || self.spinner.is_some();
        let pending = deck.usb_audio == State::Loading
            || (initial
                && deck.usb_audio == State::Ready
                && track.expects_detail
                && !trace.detail.ready());
        (pending && !deck.playing && deck.seek == 0 && trace.head == 0).then(|| {
            let step = now / (fm1::time::Timers::TICK_HZ / 10);
            u8::try_from(step % 8).expect("eight spinner positions")
        })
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
        let mut live = Self::from_trace(trace, track, deck);
        if !deck.loaded() {
            return live;
        }

        // Wait only on first load. CUE changes the transport revision,
        // including on a buffered return to zero between LCD frames.
        let prior = if self.generation == trace.generation {
            self.reveal
        } else {
            Reveal::New
        };
        live.reveal = match prior {
            Reveal::Visible => prior,
            _ if trace.detail.ready()
                || deck.usb_audio == State::Seeking
                || !track.expects_detail
                || deck.playing
                || deck.seek != 0
                || deck.jog != 0
                || deck.scrub != 0
                || trace.head != 0 =>
            {
                Reveal::Visible
            }
            // A paused decoder stops at a full ring (under 0.66 seconds).
            // Bound the wait by half a second on the 100 Hz display clock
            // even if the drive is busy and no more samples arrive.
            Reveal::Waiting(start) if now.wrapping_sub(start) >= fm1::time::Timers::TICK_HZ / 2 => {
                Reveal::Visible
            }
            Reveal::Waiting(_) => prior,
            Reveal::New => Reveal::Waiting(now),
        };
        // Empty only the pending interval. After release, use a complete
        // export whenever it arrives, including after a long cue jump.
        if let Reveal::Waiting(_) = live.reveal {
            trace.end = 0;
            trace.detail.total = 0;
            live.window = trace.window();
        }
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

/// Map source frames to display rows. The same projection places the
/// waveform, file limits, and cues, even when FX takes up extra space.
struct Lane {
    top: u16,
    height: u32,
    head: u16,
    frame: u32,
    span: u32,
    bin: u32,
}

impl Lane {
    fn new(top: u16, trace: &Trace) -> Self {
        // The display tracks the bin under the needle. One export bin
        // lasts 1/75 s. The live bins each contain 512 source frames.
        let rate = trace.rate();
        let (bin, frame) = if trace.detail.covers_forward() {
            (rate / 75, trace.detail.head * (rate / 75))
        } else {
            (LIVE_FRAMES, trace.head / (LIVE_FRAMES / 64) * LIVE_FRAMES)
        };
        Self {
            top,
            height: u32::from(240 - top),
            head: top.midpoint(240),
            frame,
            span: 4 * rate,
            bin,
        }
    }

    /// Round the displacement from the needle to the nearest pixel.
    /// Clip the distance before multiplication so long tracks fit u32.
    fn row(&self, frame: u32) -> u16 {
        let delta = frame.abs_diff(self.frame).min(self.span / 2);
        // The raster scan rounds exact ties down the screen, so a
        // half-pixel in the past rounds toward the head.
        let half = self.span / 2 - u32::from(frame < self.frame);
        let rows = (delta * self.height + half) / self.span;
        let rows = u16::try_from(rows).expect("half a lane");
        if frame < self.frame {
            self.head - rows
        } else {
            self.head + rows
        }
    }

    fn marker(&self, frame: Option<u64>) -> Option<u16> {
        let at = u32::try_from(frame?).ok()?;
        if at.abs_diff(self.frame) > self.span / 2 {
            return None;
        }
        // Keep a cue and the bin it marks on exactly the same row.
        let y = self.row(at / self.bin * self.bin);
        (y < 240).then_some(y)
    }
}

const PAD: [Ink; 8] = [RED, AMBER, LEMON, LIVE, AQUA, BLUE, VIOLET, MODEL];

// Two seconds on either side of the cue at the higher supported sample
// rate, plus the column containing the cue. Each byte holds height and hue.
// Recalling a picture must never make a PCM sample available to the DAC.
const SIDE: u32 = 96_000_u32.div_ceil(LIVE_FRAMES);

#[derive(Debug)]
pub(super) struct CuePreview {
    first: u32,
    peaks: [u8; (2 * SIDE + 1) as usize],
    /// The retained LCD holds a valid projection of this track.
    pub painted: bool,
}

impl CuePreview {
    pub const EMPTY: Self = Self {
        first: 0,
        peaks: [0; (2 * SIDE + 1) as usize],
        painted: false,
    };

    pub fn clear(&mut self) {
        self.peaks.fill(0);
        self.painted = false;
    }

    /// Default CUE returns to frame zero. Moving a marker changes the
    /// range of absolute bins, so discard the previous projection.
    fn anchor(&mut self, cues: &Cues) {
        let frame = u32::try_from(cues.master().unwrap_or(0)).unwrap_or_default();
        let first = (frame / LIVE_FRAMES).saturating_sub(SIDE);
        if self.first != first {
            // Moving the cue invalidates its cache, not the LCD.
            self.peaks.fill(0);
            self.first = first;
        }
    }

    /// Pin peaks as they pass through the visible lane. A fresh decoder
    /// window may be empty for several frames after a long CUE jump.
    /// Only fill holes inside this track's saved interval.
    fn column(&mut self, trace: &Trace, frame: u32, span: u32, value: Option<u8>) -> u8 {
        // A 588- or 640-frame export row covers one or two 512-frame bin
        // starts. Match Trace::peak by solving frame <= 512*i < frame+span
        // for i. Rounding both limits up avoids holes or a shifted attack
        // when a cue jump switches the display back to the live grid.
        let start = frame.div_ceil(LIVE_FRAMES);
        let end = frame.saturating_add(span).div_ceil(LIVE_FRAMES);
        let Some(value) = value else {
            return self
                .peaks
                .get(start.wrapping_sub(self.first) as usize)
                .copied()
                .unwrap_or(0);
        };

        // The screen samples the live bin containing the row's first
        // frame. The cue stores each bin whose *start* falls inside it.
        // For example, [0, 640) covers starts 0 and 512. They share an
        // export height, but copying hue 0 into bin 1 shifts the color.
        let current = frame / LIVE_FRAMES;
        // PWV5 owns the color of the whole row. At frame 640, live
        // bin 1 starts in the previous export row. Its saved color
        // cannot fill a missing hue in this row, whose first bin is 2.
        let lookup = if trace.detail.rgb { start } else { current };
        let shown = self
            .peaks
            .get(lookup.wrapping_sub(self.first) as usize)
            .map_or(value, |&saved| Self::remember(saved, value));
        for i in start..end {
            let Some(saved) = self.peaks.get_mut(i.wrapping_sub(self.first) as usize) else {
                continue;
            };
            *saved = if i == current {
                shown
            } else {
                Self::remember(*saved, trace.color_at(i.saturating_mul(LIVE_FRAMES), value))
            };
        }
        shown
    }

    /// A fresh height may arrive before the matching spectrum on CUE.
    /// Only reuse color from this exact bin. Real silence clears it.
    fn remember(saved: u8, value: u8) -> u8 {
        if value >> 5 == 7 && value & 31 != 0 && saved & 31 != 0 {
            (value & 31) | (saved & 0xe0)
        } else {
            value
        }
    }
}

impl<P: Stored> Canvas<'_, P> {
    /// Before the first gesture the upper half is empty preroll. Keep
    /// both the head and its fading trail inside the outer 13x13 corner.
    pub(super) fn spinner(&mut self, i: usize, top: u16, phase: Option<u8>) -> Area {
        let area = Area::new([RAIL + 4, 240 - RAIL - 4 - 13][i], top + 4, 13, 13);
        self.rect(area.x, area.y, area.w, area.h, BLACK);
        if let Some(head) = phase {
            let dots = [
                (5, 0),
                (9, 1),
                (10, 5),
                (9, 9),
                (5, 10),
                (1, 9),
                (0, 5),
                (1, 1),
            ];
            for (age, ink) in [DECK[i], MUTED, EDGE, PLATE].into_iter().enumerate() {
                let (x, y) = dots[(usize::from(head) + dots.len() - age) % dots.len()];
                self.rect(area.x + x, area.y + y, 3, 3, ink);
            }
        }
        area
    }

    pub(super) fn usb_overview(
        &mut self,
        y: u16,
        overview: &[u8],
        cursor: Option<u8>,
        decoded: bool,
    ) {
        self.rect(0, y, 240, 10, BLACK);
        for x in 0_u16..234 {
            let column = peak(overview, usize::from(x), 234);
            let level = u16::from(column & 31);
            if level != 0 {
                let half = (4 * level + 15) / 31;
                let dim = cursor.is_some_and(|at| x < u16::from(at));
                let ink = if decoded {
                    Ink::analyzed(column, dim)
                } else {
                    Ink::tint(column, dim)
                };
                self.rect(3 + x, y + 4 - half, 1, 1 + 2 * half, ink);
            }
        }
        if let Some(at) = cursor {
            self.rect(3 + u16::from(at), y, 1, 10, WHITE);
        }
    }

    pub(super) fn live_lane(
        &mut self,
        i: usize,
        top: u16,
        trace: &Trace,
        end_frame: u32,
        cues: &Cues,
        preview: &mut CuePreview,
    ) -> bool {
        let lane = Lane::new(top, trace);
        let axis = [83, 156][i];
        // The queue end moves on every refill. Only a known track end
        // can stop the centerline before the bottom of the lane.
        let begin = lane.row(0);
        let end = if end_frame == 0 {
            240
        } else {
            lane.row(end_frame)
        };
        // Stage one byte per row before touching the retained pixels.
        // During preroll a missing sample is different from a decoded
        // zero. Only an actual sample or a saved cue can replace the lane.
        let mut rows = [0_u8; 240];
        let mut available = false;

        // A bin lies (frame - needle) * height / span pixels from the
        // playhead. Start at the first bin within the past two seconds.
        // Keep positions in units of 1/span pixel and add half a pixel
        // for nearest-row rounding, avoiding division inside the scan.
        let past = lane.span / 2;
        let mut offset = -i32::try_from(past / lane.bin).expect("two seconds");
        preview.anchor(cues);
        // Bins before the beginning wrap well above the last valid bin.
        // They cannot hit the cache and the outside region is masked.
        let mut frame = lane.frame.wrapping_sub((past / lane.bin) * lane.bin);
        let mut pixel = (past % lane.bin) * lane.height + past;
        let mut edge = lane.span;
        for row in &mut rows[usize::from(top)..] {
            // A narrow transient can be shorter than one pixel. Retain
            // the tallest bin and its own intensity within each row.
            let mut column = 0;
            while pixel < edge {
                let peak = trace.display_peak(frame, offset);
                let value = preview.column(trace, frame, lane.bin, peak);
                available |= peak.is_some() || value & 31 != 0;
                frame = frame.wrapping_add(lane.bin);
                if crate::stream::prefer_peak(column, value) {
                    column = value;
                }
                pixel += lane.bin * lane.height;
                offset += 1;
            }
            edge += lane.span;
            *row = column;
        }
        if !available && preview.painted {
            return false;
        }
        preview.painted = available;
        self.rect(axis - 35, top, 71, 240 - top, BLACK);
        for y in begin..end {
            self.usb_column(axis, y, rows[usize::from(y)]);
            self.0[usize::from(y) * WIDTH + usize::from(axis)] = AXIS.into();
        }
        // Cap the centerline just outside the playable rows. At zero the
        // start rule sits above the green playhead, leaving both visible.
        if begin > top {
            self.rect(axis - 35, begin - 1, 71, 1, AXIS);
        }
        if end > top && end < 240 {
            self.rect(axis - 35, end, 71, 1, AXIS);
        }
        self.rect([RAIL, 120][i], lane.head, 72, 1, LOGO_EDGE);

        // White enters from the left, colored pads from the right.
        // Assign only overlapping pads extra horizontal space. Eight
        // seven-pixel triangles and the master fit in a 71-pixel lane.
        if let Some(row) = lane.marker(cues.master()) {
            self.triangle(axis - 35, row, lane.top, true, PURE_WHITE);
        }
        let mut placed = [(0_u16, 0_u16); 8];
        for (slot, ink) in PAD.into_iter().enumerate() {
            let id = u8::try_from(slot).expect("eight pads");
            if let Some(row) = lane.marker(cues.hot(id)) {
                let mut occupied = 0_u8;
                for &(y, column) in &placed[..slot] {
                    if row.abs_diff(y) < 11 {
                        occupied |= 1 << column;
                    }
                }
                let column = u16::try_from(occupied.trailing_ones()).expect("eight pads");
                placed[slot] = (row, column);
                self.triangle(axis + 35 - column * 7, row, lane.top, false, ink);
            }
        }
        true
    }

    fn triangle(&mut self, edge: u16, row: u16, top: u16, right: bool, ink: Ink) {
        // A one-pixel black keyline separates the flag from loud peaks.
        // Clip at the lane boundaries so the mixer never needs repainting.
        for y in (row - 5).max(top)..=(row + 5).min(239) {
            let width = 7 - y.abs_diff(row);
            let x = if right { edge } else { edge + 1 - width };
            self.rect(x, y, width, 1, BLACK);
            if width > 2 {
                self.rect(x + 1, y, width - 2, 1, ink);
            }
        }
    }

    fn usb_column(&mut self, axis: u16, y: u16, column: u8) {
        // Five bits map 0..31 to a radius of 0..34 pixels. Add 15
        // before division for nearest rounding.
        let radius = (34 * u16::from(column & 31) + 15) / 31;
        if radius != 0 {
            self.rect(
                axis - radius,
                y,
                1 + 2 * radius,
                1,
                Ink::analyzed(column, false),
            );
        }
    }

    pub(super) fn usb_transport(
        &mut self,
        i: usize,
        state: State,
        seconds: u32,
        remaining: Option<u32>,
        loop_pad: Option<u8>,
    ) -> Area {
        let x = [0, 240 - RAIL][i];
        let center = x + RAIL / 2;
        self.rect(x, CLOCKS, RAIL, 240 - CLOCKS, BLACK);
        if let Some(reason) = state.issue() {
            self.small(center, CLOCKS, reason, APRICOT);
            self.small(center, CLOCKS + 13, "NO PLAY", MUTED);
        } else if state == State::Loading {
            self.small(center, CLOCKS, "READING", MUTED);
        } else if state == State::Seeking {
            self.usb_clock(center, CLOCKS, "", seconds);
            self.small(center, CLOCKS + 20, "SEEK", MUTED);
        } else if state == State::Ready {
            self.usb_clock(center, CLOCKS, "", seconds);
            if let Some(pad) = loop_pad {
                let mut label = heapless::String::<5>::new();
                let _ = write!(label, "L {}", crate::division_label(pad));
                self.bold(center, CLOCKS + 20, &label, DECK[i]);
            } else if let Some(left) = remaining {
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

    pub(super) fn tempo_caption(
        &mut self,
        i: usize,
        top: u16,
        estimated: bool,
        synced: bool,
    ) -> Area {
        let x = [0, 240 - RAIL][i];
        let y = top + 30;
        let caption = if synced {
            ["SYNC", "~SYNC"]
        } else {
            ["BPM", "~BPM"]
        };
        self.rect(x, y, RAIL, 10, BLACK);
        self.small(
            x + RAIL / 2,
            y,
            caption[usize::from(estimated)],
            if synced { MINT } else { MUTED },
        );
        Area::new(x, y, RAIL, 10)
    }

    pub(super) fn usb_info(
        &mut self,
        i: usize,
        top: u16,
        track: &Visual,
        live: Stamp,
        shift: Option<i8>,
    ) {
        let rail = [0, 240 - RAIL][i];
        let center = rail + RAIL / 2;
        self.rect(rail, top, RAIL, CLOCKS - top, BLACK);
        // The three large cells take 39 pixels. Allow two pixels for
        // the decimal point and a six-pixel cell for the tenths digit.
        let tempo = live.bpm_tenths;
        let color = DECK[i];
        if tempo == 0 {
            self.tempo(center, top + 4, 0, color);
        } else {
            let right = self.tempo(center - 4, top + 4, tempo / 10, color);
            self.rect(right, top + 24, 2, 2, color);
            let mut tenth = heapless::String::<1>::new();
            let _ = write!(tenth, "{}", tempo % 10);
            self.small(right + 5, top + 17, &tenth, color);
        }

        // Catalog keys outrank decoder estimates. Both use the picker's
        // notation, and only a valid estimate gets the leading tilde.
        let source = track.source_key(live.key);
        let source = match (source, shift) {
            (Some(key), Some(offset)) => Some(crate::controls::key_sync::transpose(key, offset)),
            _ => source,
        };
        let mut key = heapless::String::<4>::new();
        if track.key.is_none() && source.is_some() {
            key.push('~').expect("one estimate marker");
        }
        key.push_str(crate::browser::key_label(source))
            .expect("at most three key cells");
        let row = pitch_y(top).midpoint(CLOCKS);
        let (center, row) = if let Some(semitones) = shift {
            // Center a nine-pixel lock, a three-pixel gap, and the key
            // as a group. Even "~12A" uses just 12 + 4 x 7 = 40 pixels.
            // While waiting for analysis show the lock by itself.
            let width = u16::try_from(key.len()).expect("four cells") * 7;
            let gap = if width == 0 { 9 } else { 12 };
            let x = center - (width + gap) / 2;
            let y = row + 7;
            self.rect(x + 2, y, 5, 4, color);
            self.rect(x + 3, y + 1, 3, 3, BLACK);
            self.rect(x, y + 4, 9, 6, color);
            self.rect(x + 4, y + 5, 1, 3, BLACK);
            let mut offset = heapless::String::<2>::new();
            let _ = write!(offset, "{semitones:+}");
            self.small(center, row - 6, &offset, color);
            (center + gap / 2, row + 6)
        } else {
            (center, row)
        };
        self.bold(center, row, &key, WHITE);
    }
}

#[cfg(test)]
mod colors;
#[cfg(test)]
mod tests {
    use super::*;

    const FALLBACK: Rgb565 = rgb565(wavegraph_dj_core::WAVEFORM_FALLBACK);

    #[test]
    fn mixer_keeps_each_tempo_in_its_deck_color_on_black() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            *slot = Some(Visual {
                bpm: 12_250,
                ..Default::default()
            });
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut image = blank();
        screen.content(
            &mut Canvas(&mut image),
            &controls,
            Status::default(),
            |_| Trace::EMPTY,
        );

        // The black meter background continues behind and between both gain knobs.
        let strip = &image[58 * WIDTH..59 * WIDTH];
        assert!(strip.iter().all(|&pixel| pixel == BLACK));
        assert_eq!(image[70 * WIDTH + 119], BLACK);
        for (i, x) in [0, WIDTH - usize::from(RAIL)].into_iter().enumerate() {
            // Check the three large digits, decimal point, and tenth separately.
            for part in [0..39, 39..41, 41..usize::from(RAIL)] {
                let mut lit = false;
                for y in 90..116 {
                    let left = y * WIDTH + x;
                    let row = &image[left + part.start..left + part.end];
                    assert!(row.iter().all(|&pixel| pixel == BLACK || pixel == DECK[i]));
                    lit |= row.contains(&DECK[i]);
                }
                assert!(lit);
            }
        }
    }

    #[test]
    fn deck_rails_show_camelot_for_both_tags_and_estimates() {
        let mut image = blank();
        let mut reference = blank();
        let top = 106;
        let row = pitch_y(top).midpoint(CLOCKS);
        for (deck, tag, estimate, expected) in [
            (0, "Fm", "C", "4A"),
            (1, "1m", "", "8A"),
            (0, "", "F#m", "~11A"),
            (1, "", "Cm", "~5A"),
            (0, "", "unknown", ""),
        ] {
            let track = Visual {
                key: MusicalKey::from_label(tag),
                ..Visual::default()
            };
            let live = Stamp {
                key: estimate,
                ..Stamp::EMPTY
            };
            Canvas(&mut image).usb_info(deck, top, &track, live, None);
            let x = [0, 240 - RAIL][deck];
            let mut target = Canvas(&mut reference);
            target.rect(x, row, RAIL, 13, BLACK);
            target.bold(x + RAIL / 2, row, expected, WHITE);
            for y in row..row + 13 {
                let start = usize::from(y) * WIDTH + usize::from(x);
                let span = start..start + usize::from(RAIL);
                assert_eq!(image[span.clone()], reference[span], "{expected}");
            }
        }
    }

    #[test]
    fn key_rail_transposes_the_tag_without_overwriting_the_recording() {
        let mut track = Visual {
            key: MusicalKey::from_label("8B"),
            ..Visual::default()
        };
        let live = Stamp {
            key: "5A",
            ..Stamp::EMPTY
        };
        let mut image = blank();
        Canvas(&mut image).usb_info(0, 86, &track, live, Some(2));
        assert_eq!(track.source_key(live.key), MusicalKey::from_label("8B"));
        track.key = MusicalKey::from_label("10B");
        let mut reference = blank();
        Canvas(&mut reference).usb_info(0, 86, &track, live, Some(0));
        let y = pitch_y(86).midpoint(CLOCKS) + 6;
        for row in y..y + 13 {
            let start = usize::from(row) * WIDTH;
            let span = start..start + usize::from(RAIL);
            assert_eq!(image[span.clone()], reference[span]);
        }
        track.key = None;
        assert_eq!(track.source_key(live.key), MusicalKey::from_label("5A"));
    }

    #[test]
    fn loop_pads_replace_and_restore_only_their_decks_remaining_time() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            controls.decks[i].playing = true;
            *slot = Some(Visual::default());
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut trace = Trace::EMPTY;
        trace.frames = 44_100 * 120;
        let status = Status::default();
        let mut image = blank();
        screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
        let original = image;

        // The clocks stay still throughout, so only a pad change can
        // invalidate the field. A second press exits the loop.
        for (i, x) in [0, 240 - RAIL].into_iter().enumerate() {
            for (pad, text) in [(0, "L 1/8"), (7, "L 16"), (7, "-2:00")] {
                controls.decks[i].toggle_loop(pad, 0, false);
                let dirty = screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
                assert_eq!(dirty[2 + i], Some(Area::new(x, CLOCKS, RAIL, 240 - CLOCKS)));
                assert!(dirty[3 - i].is_none());
                assert!(dirty[0].is_none());
                let mut expected = original;
                let mut target = Canvas(&mut expected);
                target.rect(x, CLOCKS + 20, RAIL, 13, BLACK);
                let color = if text.starts_with('L') {
                    DECK[i]
                } else {
                    WHITE
                };
                target.bold(x + RAIL / 2, CLOCKS + 20, text, color);
                assert!(image == expected, "deck {i}, {text}");
            }
        }
    }

    #[test]
    fn lock_badges_redraw_only_the_changed_rail_and_clear_on_fft_fault() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            controls.decks[i].key_lock = false;
            *slot = Some(Visual {
                key: MusicalKey::from_label("Abm"),
                ..Default::default()
            });
        }
        controls.bank = Bank::Fx;
        controls.diagnostics = true;
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut image = blank();
        let mut status = Status::default();
        screen.content(&mut Canvas(&mut image), &controls, status, |_| Trace::EMPTY);
        let bypass = image;
        let top = 106;
        let badge = usize::from(pitch_y(top).midpoint(CLOCKS) - 6);
        for (i, x) in [0, WIDTH - usize::from(RAIL)].into_iter().enumerate() {
            controls.decks[i].key_lock = true;
            let dirty =
                screen.content(&mut Canvas(&mut image), &controls, status, |_| Trace::EMPTY);
            assert!(dirty[2 + i].is_some());
            assert!(dirty[3 - i].is_none());
            assert!(dirty[0].is_none(), "the waveform did not move");
            assert_eq!(image[(badge + 17) * WIDTH + x + 11], DECK[i]);
            let zero = image;
            controls.decks[i].semitones = [-2, 2][i];
            let dirty =
                screen.content(&mut Canvas(&mut image), &controls, status, |_| Trace::EMPTY);
            assert!(dirty[2 + i].is_some());
            assert!(dirty[3 - i].is_none());
            assert_ne!(
                image[badge * WIDTH..(badge + 10) * WIDTH],
                zero[badge * WIDTH..(badge + 10) * WIDTH]
            );
        }
        status.key_fault = true;
        let dirty = screen.content(&mut Canvas(&mut image), &controls, status, |_| Trace::EMPTY);
        assert!(dirty[4].is_some(), "HOME reports the fault");
        assert_ne!(image[..56 * WIDTH], bypass[..56 * WIDTH]);
        assert!(image[56 * WIDTH..] == bypass[56 * WIDTH..]);
    }

    #[test]
    fn focus_accents_follow_the_deck_without_invalidating_either_waveform() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            *slot = Some(Visual {
                title: ["Acid Groove (Dub)", "After Hours"][i]
                    .try_into()
                    .expect("test title fits"),
                ..Default::default()
            });
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut image = blank();
        for i in [0, 1, 0] {
            controls.focus = i;
            let dirty = screen.content(
                &mut Canvas(&mut image),
                &controls,
                Status::default(),
                |_| Trace::EMPTY,
            );
            for (j, x) in [0, WIDTH - 1].into_iter().enumerate() {
                let ink = if i == j { DECK[j] } else { BLACK };
                for y in [86, 239] {
                    assert_eq!(image[y * WIDTH + x], ink);
                }
                // Only the meter has a badge in MIX. The solid fill
                // follows focus even when neither level changes.
                let badge = [3, 220][j];
                assert_eq!(image[64 * WIDTH + badge], DECK[j]);
                assert_eq!(image[65 * WIDTH + badge + 1], ink);
                let title = 28 * j * WIDTH;
                assert!(
                    image[title + 2 * WIDTH..title + 3 * WIDTH]
                        .iter()
                        .all(|&pixel| pixel == BLACK)
                );
                // The triangle follows focus even with both decks paused.
                for (x, y) in [(10, 5), (14, 9), (10, 13)] {
                    assert_eq!(image[title + y * WIDTH + x], ink);
                }
            }
            if i == 1 {
                assert!(dirty[0].is_none());
                assert_eq!(dirty[1], Some(Area::new(0, 64, 240, 14)));
            }
        }
    }

    #[test]
    fn matching_tempos_still_redraw_both_sync_captions_and_clear_together() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            *slot = Some(Visual {
                bpm: if i == 0 { 12_800 } else { 0 },
                ..Default::default()
            });
        }
        let mut trace = Trace::EMPTY;
        trace.bpm = 12_800;
        controls.set_bpm(0, 12_800);
        controls.estimate_bpm(1, trace.bpm);
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut image = blank();
        let status = Status::default();
        screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
        let before = image;
        controls.toggle_sync(1);
        let dirty = screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
        assert_eq!(dirty[2], Some(Area::new(0, 116, RAIL, 10)));
        assert_eq!(dirty[3], Some(Area::new(240 - RAIL, 116, RAIL, 10)));
        assert!(dirty[0].is_none());
        // Both overview rows and the mix strip use the first 86 pixels.
        // A reports metadata and B keeps the estimate marker.
        let mut expected = before;
        for (center, text) in [(24, "SYNC"), (216, "~SYNC")] {
            Canvas(&mut expected).rect(center - RAIL / 2, 116, RAIL, 10, BLACK);
            Canvas(&mut expected).small(center, 116, text, MINT);
        }
        assert!(image == expected);
        controls.toggle_sync(0);
        screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
        assert!(image == before);
    }

    #[test]
    fn displayed_tempo_tracks_the_fader_without_changing_the_catalog_or_detector() {
        let mut trace = Trace::EMPTY;
        trace.bpm = 12_749;
        let mut track = Visual::default();
        let mut deck = Controls::new().decks[0];
        let estimate = Stamp::from_trace(&trace, &track, &deck);
        assert_eq!((estimate.bpm_tenths, estimate.estimated), (1275, true));
        deck.pitch = 10;
        assert_eq!(Stamp::from_trace(&trace, &track, &deck).bpm_tenths, 1288);
        track.bpm = 12_800;
        for (pitch, expected) in [(-80, 1178), (-1, 1279), (0, 1280), (1, 1281), (80, 1382)] {
            deck.pitch = pitch;
            deck.playing = pitch > 0;
            deck.bend = 37;
            let stamp = Stamp::from_trace(&trace, &track, &deck);
            assert_eq!((stamp.bpm_tenths, stamp.estimated), (expected, false));
        }
        assert_eq!((trace.bpm, track.bpm), (12_749, 12_800));
        track.bpm = 99_999;
        assert_eq!(Stamp::from_trace(&trace, &track, &deck).bpm_tenths, 9999);
        track.bpm = 0;
        trace.bpm = 0;
        let unknown = Stamp::from_trace(&trace, &track, &deck);
        assert_eq!((unknown.bpm_tenths, unknown.estimated), (0, false));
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
    fn cold_cue_and_retarget_show_the_requested_time_before_audio_arrives() {
        for rate in [44_100_u32, 48_000] {
            let mut controls = Controls::new();
            assert!(controls.load_usb(0));
            controls.decks[0].usb_audio = State::Ready;
            let mut page = crate::browser::View::default();
            page.loaded[0] = Some(Visual::default());
            let mut screen = Screen::new();
            screen.set_page(page);
            let mut image = blank();
            let status = Status::default();
            let mut trace = Trace::EMPTY;
            trace.rate48 = rate == 48_000;
            let bin = if trace.rate48 { 19 } else { 18 };
            trace.record(bin * LIVE_FRAMES, 0, 255);
            screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
            let row = (86_usize.midpoint(240) + 8) * WIDTH;
            assert_ne!(image[row + 84], BLACK);

            // Leave both the DAC clock and the decoder at the start.
            for second in [128, 64] {
                controls.decks[0].jump(u64::from(rate * second));
                let dirty = screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
                assert!(dirty[0].is_some() && dirty[2].is_some());
                assert_eq!(image[row + 84], BLACK);
                assert_eq!(image[row + 83], AXIS);
                assert_eq!(screen.live[0].cursor, None);

                let mut expected = blank();
                let mut reference = Canvas(&mut expected);
                reference.rect(0, CLOCKS, RAIL, 20, BLACK);
                reference.usb_clock(RAIL / 2, CLOCKS, "", second);
                for y in CLOCKS..CLOCKS + 20 {
                    let left = usize::from(y) * WIDTH;
                    let span = left..left + usize::from(RAIL);
                    assert_eq!(image[span.clone()], expected[span]);
                }
            }

            // A remote packet must not repaint a stationary seek. Once
            // the length is known, show the target on the overview too.
            trace.record(44 * LIVE_FRAMES, 0, 255);
            let dirty = screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
            assert!(dirty[0].is_none());
            trace.frames = 128 * rate;
            screen.content(&mut Canvas(&mut image), &controls, status, |_| trace);
            assert_eq!(screen.live[0].cursor, Some(117));
        }
    }

    #[test]
    fn missing_windows_leave_the_retained_lane_and_its_dma_slot_alone() {
        for playing in [false, true] {
            let mut controls = Controls::new();
            assert!(controls.load_usb(0));
            controls.decks[0].playing = playing;
            controls.decks[0].usb_audio = State::Ready;
            let mut page = crate::browser::View::default();
            page.loaded[0] = Some(Visual::default());
            let mut screen = Screen::new();
            screen.set_page(page);
            let mut frame = blank();
            let mut draw = |frame: &mut Pixels, trace: Trace| {
                screen.content(&mut Canvas(frame), &controls, Status::default(), |_| trace)[0]
            };
            let mut trace = Trace::EMPTY;
            trace.generation = 7;
            trace.record(18 * LIVE_FRAMES, 0, 255);
            assert!(draw(&mut frame, trace).is_some());
            let saved = frame;

            // Move far outside both the decoder history and the saved cue.
            // No frame, even between two USB callbacks, may flash blank.
            for second in (10..20).rev() {
                trace.head = second * 44_100 / 64;
                assert_eq!(draw(&mut frame, trace), None);
                for y in 86..240 {
                    let lane = y * WIDTH + 48..y * WIDTH + 120;
                    assert_eq!(frame[lane.clone()], saved[lane]);
                }
                trace.end = 0;
            }
            trace.record(trace.head * 64, 3, 0);
            assert_eq!(draw(&mut frame, trace), Some(Area::new(48, 86, 72, 154)));
            let peak = (86_usize.midpoint(240) + 8) * WIDTH + 84;
            assert_eq!(Rgb565::from(saved[peak]), FALLBACK);
            assert_eq!(frame[peak], BLACK, "a silent recording is valid data");
        }
    }

    #[test]
    fn master_preview_survives_preroll_but_never_replaces_silence_or_a_new_track() {
        use wavegraph_dj_core::Key;

        for origin in [0, 512_000] {
            let mut controls = Controls::new();
            assert!(controls.load_usb(0));
            controls.decks[0].usb_audio = State::Ready;
            if origin != 0 {
                assert_eq!(controls.cues[0].press(Key::Master, false, origin), None);
                assert_eq!(controls.cues[0].release(Key::Master), None);
            }
            let mut page = crate::browser::View::default();
            page.loaded[0] = Some(Visual::default());
            let mut screen = Screen::new();
            screen.set_page(page);
            let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
            let mut draw = |controls: &Controls, trace: Trace| {
                screen.content(&mut Canvas(&mut frame), controls, Status::default(), |_| {
                    trace
                });
                frame[(86_usize.midpoint(240) + 8) * WIDTH + 84]
            };
            let mut trace = Trace::EMPTY;
            trace.generation = 1;
            let center = u32::try_from(origin).expect("test position");
            trace.head = center / 64;
            let peak = center + 18 * LIVE_FRAMES;
            trace.record(peak, 5, 255);
            assert_eq!(draw(&controls, trace), FALLBACK);

            // The rolling trace has long since evicted this cue.
            let mut empty = Trace::EMPTY;
            empty.generation = 1;
            empty.head = (center + 441_000) / 64;
            assert_eq!(draw(&controls, empty), FALLBACK, "wait for a replacement");
            empty.record(center + 441_000, 90, 0);
            assert_eq!(draw(&controls, empty), Rgb565::BLACK, "real silence");
            empty.end = 0;
            controls.decks[0].jump(origin);
            assert_eq!(draw(&controls, empty), FALLBACK, "during decoder restart");
            empty.head = center / 64;
            controls.decks[0].usb_audio = State::Ready;
            empty.record(center, 0, 0);
            assert_eq!(draw(&controls, empty), FALLBACK, "short preroll");

            empty.record(peak + 64, 5, 0);
            assert_eq!(draw(&controls, empty), Rgb565::BLACK, "decoded silence");
            // A louder run completes the next part of the same bin.
            trace.record(peak + 128, 5, 255);
            assert_eq!(draw(&controls, trace), FALLBACK);
            empty.generation += 1;
            empty.end = 0;
            assert_eq!(
                draw(&controls, empty),
                Rgb565::BLACK,
                "same title, new track"
            );
        }
    }

    #[test]
    fn spinner_updates_only_the_corner_and_stays_gone_after_a_gesture() {
        let mut controls = Controls::new();
        let mut page = crate::browser::View::default();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            *slot = Some(Visual {
                expects_detail: true,
                ..Default::default()
            });
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut pixels = blank();
        let mut paint = |c: &Controls, ticks, pixels: &mut Pixels| {
            screen.content(
                &mut Canvas(pixels),
                c,
                Status {
                    ticks,
                    ..Status::default()
                },
                |_| Trace::EMPTY,
            )
        };
        let corners = [Area::new(52, 90, 13, 13), Area::new(175, 90, 13, 13)];
        paint(&controls, 0, &mut pixels);
        for (i, area) in corners.iter().enumerate() {
            assert_eq!(pixels[90 * WIDTH + usize::from(area.x) + 5], DECK[i]);
        }
        assert_eq!(paint(&controls, 9, &mut pixels), [None; 6]);
        let changed = paint(&controls, 10, &mut pixels);
        assert_eq!(
            changed,
            [None, None, Some(corners[0]), Some(corners[1]), None, None]
        );
        assert_eq!(pixels[91 * WIDTH + 61], DECK[0]);
        assert_eq!(pixels[91 * WIDTH + 184], DECK[1]);

        controls.apply(
            |_| false,
            |_| false,
            |e| i8::from(e == fm1_controls::Encoder::Knob1),
        );
        paint(&controls, 11, &mut pixels);
        for deck in &mut controls.decks {
            deck.usb_audio = State::Ready;
        }
        paint(&controls, 12, &mut pixels);
        paint(&controls, 80, &mut pixels);
        let (rows, _) = pixels.as_chunks::<WIDTH>();
        assert!(
            rows[90..103]
                .iter()
                .all(|row| row[52..65].iter().all(|&p| p == BLACK))
        );
        assert_eq!(rows[90][180], DECK[1], "late export after live preview");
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
            trace.record(18 * LIVE_FRAMES, 5, 255);
            trace.frames = 44_100;
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let row = |y: usize| (86_usize.midpoint(240) + y) * WIDTH;
        screen.content(&mut Canvas(&mut frame), &controls, Status::default(), |i| {
            traces[i]
        });
        assert_eq!(frame[22 * WIDTH + 10], FALLBACK, "preview is immediate");
        assert_eq!(frame[90 * WIDTH + 57], DECK[0]);
        assert_eq!(frame[90 * WIDTH + 180], BLACK, "raw file ready");
        assert_eq!(screen.live[0].remaining, Some(1));
        assert_eq!(frame[row(8) + 83], AXIS);
        assert_eq!(frame[row(8) + 84], Rgb565::BLACK, "no PCM flash");
        assert_eq!(frame[row(8) + 157], FALLBACK, "raw file is immediate");

        let mut rows = [0; 256];
        rows[4] = 255;
        traces[0].detail.append(&rows, 256);
        let updates = screen.content(&mut Canvas(&mut frame), &controls, Status::default(), |i| {
            traces[i]
        });
        assert_eq!(updates[0], Some(Area::new(RAIL, 86, 72, 154)));
        assert_eq!(frame[90 * WIDTH + 57], BLACK);
        assert_eq!(frame[row(2) + 84], FALLBACK);
        assert_eq!(frame[row(8) + 84], Rgb565::BLACK);
    }

    #[test]
    fn moving_or_timed_out_lanes_accept_late_detail_without_waiting_again() {
        let mut controls = Controls::new();
        assert!(controls.load_usb(0));
        let mut deck = controls.decks[0];
        deck.usb_audio = State::Ready;
        let track = Visual {
            expects_detail: true,
            ..Default::default()
        };
        let mut trace = Trace::EMPTY;
        trace.record(LIVE_FRAMES, 0, 255);
        let start = u32::MAX - 24;
        let mut first = trace;
        let wait = Stamp::EMPTY.next(&mut first, &track, &deck, start);
        let mut before_timeout = trace;
        let wait = wait.next(&mut before_timeout, &track, &deck, 24);
        assert_eq!(wait.window, crate::stream::PeakWindow::EMPTY);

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
            let exported = shown.next(&mut late, &track, &deck, 26);
            assert!(late.detail.ready());
            assert_eq!(
                wait.spinner(&late, &track, &deck, 26),
                None,
                "silence is data"
            );
            assert_eq!(exported.window, late.window());
            assert_eq!(late.column(1), 0);
            assert_eq!(exported.remaining, Some(4), "ANLZ supplies time");

            let mut behind = trace;
            let resumed = exported.next(&mut behind, &track, &deck, 27);
            assert_eq!(exported.spinner(&behind, &track, &deck, 27), None);
            assert_eq!(resumed.window, trace.window());
            assert_eq!(behind.column(1), 255);

            let mut replacement = deck;
            replacement.cue = replacement.cue.wrapping_add(1);
            let mut next = trace;
            let recalled = resumed.next(&mut next, &track, &replacement, 28);
            assert_eq!(recalled.window, trace.window(), "same track, new cue");
            next.generation += 1;
            let fresh = resumed.next(&mut next, &track, &replacement, 28);
            assert_eq!(fresh.window, crate::stream::PeakWindow::EMPTY);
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
                track.key = MusicalKey::from_label("Cm");
            }
            page.loaded[i] = Some(track);
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            controls.decks[i].playing = true;
        }
        let mut exported = [0; 256];
        exported[6] = 255;
        traces[0].detail.append(&exported, 256);
        traces[1].record(7 * LIVE_FRAMES, 0, 255);
        screen.set_page(page.clone());
        for step in 0..10 {
            match step {
                1 => {
                    traces[0].detail.head = 10;
                    traces[1].head = 9 * LIVE_FRAMES / 64;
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
                assert_eq!(updates[2], Some(Area::new(0, 106, RAIL, 134)));
                assert_eq!(updates[3], Some(Area::new(192, 106, RAIL, 134)));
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
            let top = match controls.bank {
                Bank::Fx => 106_usize,
                Bank::Mix if controls.overview => 86,
                Bank::Mix => 68,
                Bank::Master if controls.overview => 106,
                Bank::Master => 88,
            };
            let head = top.midpoint(240) * WIDTH;
            if step == 0 {
                assert_eq!(lcd[head + 3 * WIDTH + 84], FALLBACK);
                assert_eq!(lcd[head + 3 * WIDTH + 157], FALLBACK);
            } else if step == 1 {
                assert_eq!(lcd[head - 2 * WIDTH + 84], FALLBACK);
                assert_eq!(lcd[head - WIDTH + 157], FALLBACK);
                assert_eq!(lcd[head + 3 * WIDTH + 84], Rgb565::BLACK);
                assert_eq!(lcd[head + 3 * WIDTH + 157], Rgb565::BLACK);
            }
            for (i, axis) in [83, 156].into_iter().enumerate() {
                let lane = Lane::new(u16::try_from(top).expect("lane top"), &traces[i]);
                let begin = usize::from(lane.row(0));
                for y in top..WIDTH {
                    let ink = if y + 1 < begin {
                        BLACK
                    } else if y == top.midpoint(240) {
                        LOGO_EDGE
                    } else {
                        AXIS
                    };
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
    fn moving_back_one_row_cannot_replace_the_whole_export_with_live_audio() {
        for stride in [588_u32, 640] {
            let mut trace = Trace::EMPTY;
            trace.rate48 = stride == 640;
            for _ in 0..4 {
                trace.detail.append(&[8; 256], 1600);
            }
            for bin in 360 * stride / LIVE_FRAMES..=450 * stride / LIVE_FRAMES {
                trace.record(bin * LIVE_FRAMES, 0, 31);
            }
            let mut image = blank();
            let mut preview = CuePreview::EMPTY;
            for head in [406, 405, 404, 405, 406] {
                trace.detail.head = head;
                trace.head = head * stride / 64;
                let lane = Lane::new(86, &trace);
                assert_eq!(lane.bin, stride);
                let mut canvas = Canvas(&mut image);
                assert!(canvas.live_lane(0, 86, &trace, 0, &Cues::EMPTY, &mut preview));
                // At ten pixels below the needle, the exported peak
                // reaches nine pixels from the axis. Live audio reaches 34.
                let row = usize::from(lane.head + 10) * WIDTH;
                assert_ne!(image[row + 88], BLACK);
                assert_eq!(image[row + 103], BLACK);
            }
        }
    }

    #[test]
    fn short_queues_draw_only_available_future_rows_and_repaint_on_refill() {
        let mut page = crate::browser::View::default();
        let mut controls = Controls::new();
        let mut traces = [Trace::EMPTY; 2];
        for (i, trace) in traces.iter_mut().enumerate() {
            page.loaded[i] = Some(Visual {
                expects_detail: true,
                ..Default::default()
            });
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            controls.decks[i].playing = true;

            // One short run at the needle. Both rates have 56 rows of
            // export left, enough for 0.75 s of the 2 s below the head.
            trace.rate48 = i == 1;
            let frame = 200 * if trace.rate48 { 640 } else { 588 };
            trace.head = frame / 64;
            trace.record(frame, 0, 0);
            trace.detail.head = 200;
            trace.detail.append(&[31; 256], 800);
        }
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let head = 86_usize.midpoint(240);
        for refilled in 0..=2 {
            let dirty =
                screen.content(&mut Canvas(&mut frame), &controls, Status::default(), |i| {
                    traces[i]
                });
            if refilled != 0 {
                let left = [RAIL, 120][refilled - 1];
                assert_eq!(dirty[0], Some(Area::new(left, 86, 72, 154)));
            }
            for (i, x) in [84, 157].into_iter().enumerate() {
                assert_eq!(frame[(head + 20) * WIDTH + x], FALLBACK);
                assert_eq!(
                    frame[239 * WIDTH + x],
                    if i < refilled {
                        FALLBACK
                    } else {
                        Rgb565::BLACK
                    }
                );
            }
            // The transport can stand still as each detail sector arrives.
            if let Some(trace) = traces.get_mut(refilled) {
                trace.detail.append(&[31; 256], 800);
            }
        }
    }

    #[test]
    fn exported_cue_uses_the_same_rows_when_the_decoder_and_export_rewind() {
        for (rate48, stride) in [(false, 588), (true, 640)] {
            let rows =
                core::array::from_fn::<_, 256, _>(|i| u8::try_from(i % 31 + 1).expect("height"));
            let mut trace = Trace::EMPTY;
            trace.rate48 = rate48;
            trace.detail.append(&rows, 800);
            let mut frame = blank();
            let mut preview = CuePreview::EMPTY;
            Canvas(&mut frame).live_lane(0, 68, &trace, 0, &Cues::EMPTY, &mut preview);
            // A long CUE reset drops both queues. Each 512-frame bin
            // should still recall the PWV3 row containing its start.
            for i in 0..(149 * stride / LIVE_FRAMES) {
                let row = (i * LIVE_FRAMES / stride) as usize;
                assert_eq!(
                    preview.column(&Trace::EMPTY, i * LIVE_FRAMES, LIVE_FRAMES, None) & 31,
                    rows[row],
                    "{stride} frames per row, bin {i}"
                );
            }
        }
    }

    #[test]
    fn overlapping_forward_packets_keep_the_lower_lane_after_a_backspin() {
        // Stay outside the saved cue so only the live ring supplies pixels.
        let head = 1024;
        for rate48 in [false, true] {
            let mut trace = Trace::EMPTY;
            trace.rate48 = rate48;
            trace.head = head * (LIVE_FRAMES / 64);
            for bin in head..=head + SIDE {
                trace.record(bin * LIVE_FRAMES, 0, 255);
            }
            let mut frame = blank();
            let mut preview = CuePreview::EMPTY;
            for offset in [24_u8, 25, 26] {
                // A quiet first run must not erase the rest of the column
                // or cut off the two seconds of peaks below the playhead.
                trace.record((head + u32::from(offset)) * LIVE_FRAMES, 0, 0);
                assert_eq!(trace.peak(i32::from(offset)), Some(255));
                Canvas(&mut frame).live_lane(0, 86, &trace, 0, &Cues::EMPTY, &mut preview);
                assert_eq!(Rgb565::from(frame[239 * WIDTH + 84]), FALLBACK);
            }
        }
    }

    #[test]
    fn live_peaks_cross_the_head_and_leave_the_neighbor_untouched() {
        let mut trace = Trace::EMPTY;
        trace.record(2 * LIVE_FRAMES, 0, 255);
        let mut frame = [Rgb565::BLACK; WIDTH * WIDTH];
        let head = 68_usize.midpoint(240) * WIDTH;
        frame[head + 156] = APRICOT.into();
        Canvas(&mut frame).live_lane(0, 68, &trace, 0, &Cues::EMPTY, &mut { CuePreview::EMPTY });
        assert_eq!(frame[head + 84 + WIDTH], FALLBACK);
        trace.head = 4 * LIVE_FRAMES / 64;
        Canvas(&mut frame).live_lane(0, 68, &trace, 0, &Cues::EMPTY, &mut { CuePreview::EMPTY });
        assert_eq!(frame[head + 84 - WIDTH], FALLBACK);
        assert_eq!(frame[head + 83], LOGO_EDGE);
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

    #[test]
    fn both_sources_show_the_same_two_seconds_each_way_in_every_layout() {
        use wavegraph_dj_core::Key;

        for rate in [44_100_u32, 48_000] {
            for export in [false, true] {
                let mut trace = Trace::EMPTY;
                trace.rate48 = rate == 48_000;
                trace.head = 2 * rate / 64;
                if export {
                    trace.detail.head = 150;
                    let mut bins = [0; 256];
                    bins[75] = 255;
                    bins[225] = 255;
                    trace.detail.append(&bins, 512);
                    trace.detail.append(&[0; 256], 512);
                }

                // One impulse and one marker each a second ahead and
                // behind. Each pair must share its row to the pixel.
                let mut cues = Cues::EMPTY;
                for (slot, second) in [(0, 1), (1, 3)] {
                    let pos = second * rate;
                    if !export {
                        trace.record(pos, 0, 255);
                    }
                    assert_eq!(cues.press(Key::Pad(slot), false, u64::from(pos)), None);
                }
                for top in [68_u16, 86, 88, 106] {
                    let mut frame = blank();
                    Canvas(&mut frame)
                        .live_lane(0, top, &trace, 0, &cues, &mut { CuePreview::EMPTY });
                    let head = top.midpoint(240);
                    assert_eq!(frame[usize::from(head) * WIDTH + 83], LOGO_EDGE);
                    for (slot, ink) in [(0, RED), (1, AMBER)] {
                        let y = Lane::new(top, &trace).marker(cues.hot(slot)).expect("cue");
                        assert!(y.abs_diff(head).abs_diff((240 - top) / 4) <= 1);
                        let start = usize::from(y) * WIDTH;
                        assert_eq!(frame[start + 117], ink);
                        assert_eq!(Rgb565::from(frame[start + 84]), FALLBACK);
                    }
                }
            }
        }
    }

    #[test]
    fn centerline_stops_at_track_limits_but_continues_through_silence() {
        // The 172-row layout has 43 rows per second, with zero at row 154.
        for (i, axis) in [83, 156].into_iter().enumerate() {
            let mut frame = blank();
            let mut trace = Trace::EMPTY;
            trace.record(0, 0, 0);
            let row = |y: usize| y * WIDTH + axis - 35..y * WIDTH + axis + 36;
            for end in [0, 44_100, 0] {
                Canvas(&mut frame)
                    .live_lane(i, 68, &trace, end, &Cues::EMPTY, &mut { CuePreview::EMPTY });
                assert_eq!(frame[row(152)], [BLACK; 71]);
                assert_eq!(frame[row(153)], [AXIS; 71]);
                assert_eq!(frame[row(154)], [LOGO_EDGE; 71]);
                assert_eq!(frame[196 * WIDTH + axis], AXIS);
                assert_eq!(frame[196 * WIDTH + axis + 1], BLACK);
                if end == 0 {
                    assert_eq!(frame[197 * WIDTH + axis + 1], BLACK);
                    assert_eq!(frame[239 * WIDTH + axis], AXIS);
                } else {
                    assert_eq!(frame[row(197)], [AXIS; 71]);
                    assert_eq!(frame[row(198)], [BLACK; 71]);
                    assert_eq!(frame[row(239)], [BLACK; 71]);
                }
            }
        }
    }

    #[test]
    fn paused_marker_edits_draw_only_triangles_even_when_all_nine_coincide() {
        use wavegraph_dj_core::Key;

        let mut controls = Controls::new();
        assert!(controls.load_usb(0));
        controls.decks[0].usb_audio = State::Ready;
        let mut page = crate::browser::View::default();
        page.loaded[0] = Some(Visual::default());
        let mut screen = Screen::new();
        screen.set_page(page);
        let mut frame = blank();
        let draw = |frame: &mut Pixels, screen: &mut Screen, controls: &Controls| {
            screen.content(&mut Canvas(frame), controls, Status::default(), |_| {
                Trace::EMPTY
            })
        };
        draw(&mut frame, &mut screen, &controls);
        for key in core::iter::once(Key::Master).chain((0..8).map(Key::Pad)) {
            assert_eq!(controls.cues[0].press(key, false, 44_100), None);
            assert_eq!(controls.cues[0].release(key), None);
        }
        assert_eq!(
            draw(&mut frame, &mut screen, &controls)[0],
            Some(Area::new(48, 86, 72, 154))
        );
        let y = usize::from(
            Lane::new(86, &Trace::EMPTY)
                .marker(Some(44_100))
                .expect("visible"),
        );
        for color in core::iter::once(PURE_WHITE).chain(PAD) {
            for (offset, width) in [(0, 5), (3, 2), (5, 0)] {
                let x = (y + offset) * WIDTH + 48;
                assert_eq!(
                    frame[x..x + 71].iter().filter(|&&p| p == color).count(),
                    width
                );
            }
        }
        assert_eq!(draw(&mut frame, &mut screen, &controls), [None; 6]);
        assert_eq!(controls.cues[0].clear(0), None);
        assert!(draw(&mut frame, &mut screen, &controls)[0].is_some());
        assert!(!frame[y * WIDTH + 48..y * WIDTH + 119].contains(&PAD[0]));
    }
}

//! CPU0 owns both USB cursors and their decoded histories. Each successful
//! DAC request hands CPU1 an independent interpolation window, so the audio
//! worker never waits for a sector or borrows a mutable decoder buffer.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Bounded frame counts, Q16 phase, and byte offsets checked against the file."
)]

#[cfg(feature = "phase-fir")]
use fm1_audio::resample::FractionalDelay;
use wavegraph_core::sample::I24;
use wavegraph_fm1_core::OUTPUT_FRAMES;

#[cfg(any(test, kani))]
mod color_checks;
#[cfg(any(target_os = "none", test))]
mod estimate;
#[cfg(any(target_os = "none", test))]
mod player;
#[cfg(any(target_os = "none", test))]
pub(crate) use player::Trial;
#[cfg(all(test, feature = "usb-queue"))]
pub(crate) use player::pcm_tests;
#[cfg(target_os = "none")]
pub(crate) use player::{Player, bounds, display_budget, pull, trace};

#[cfg(not(target_os = "none"))]
pub(crate) fn bounds(_: usize, _: bool) -> (Option<u32>, bool) {
    (Some(u32::MAX), false)
}

// PCM may shape read-ahead and choose a page. It cannot supply an LBA,
// publish a byte, override a miss or affect the FAT cursor.
#[cfg(all(feature = "usb-queue", any(target_os = "none", test)))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PcmDemand {
    last: u8,
    pub(crate) second: bool,
}

#[cfg(all(feature = "usb-queue", any(target_os = "none", test)))]
impl PcmDemand {
    pub(crate) fn new(position: u64, bytes: u64, second: bool) -> Option<Self> {
        let last = position.checked_add(bytes.checked_sub(1)?)? / 512;
        // A packet occupies at most 16 sectors including both partial
        // edges. Larger packets use ordinary reads without a successor.
        (last - position / 512 < 16).then(|| Self {
            last: last.to_le_bytes()[0] & 15,
            second,
        })
    }

    // A queued pair already fits in one confirmed FAT32 cluster. Such
    // clusters are a multiple of 16 sectors. Hence any requested file
    // sector and its physical LBA minus data_start agree modulo 16,
    // even across fragmented cluster chains. Within this <=16-sector
    // request, the distance to the last sector is unique modulo 16.
    pub(crate) fn needs_next(self, block: u32, data_start: u32) -> bool {
        (u32::from(self.last)
            .wrapping_sub(block)
            .wrapping_add(data_start)
            & 15)
            >= 8
    }
}

/// PWV3 and PWV5 both have 150 columns/s. Pairing adjacent columns gives
/// 75 bins/s. Three monochrome or six color reads fit in the same ring.
const DETAIL_BINS: u32 = 3 * 256;
const HALF_WINDOW: u32 = 2 * 75;

/// Decode a big-endian [rekordbox color detail] column. Keep the five
/// height bits and quantize the three RGB channels to the DJ palette.
/// These are display intensities, not calibrated crossover measurements.
///
/// [rekordbox color detail]: https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html
#[cfg(any(target_os = "none", test, kani))]
fn color_column(bytes: [u8; 2]) -> u8 {
    let word = u32::from(u16::from_be_bytes(bytes));
    // From most to least significant, the fields are R3 G3 B3 H5
    // followed by two unused bits. Zero RGB has no hue to preserve.
    let rgb = [word >> 13, (word >> 10) & 7, (word >> 7) & 7];
    let height = (bytes[1] >> 2) & 31;
    (wavegraph_dj_core::compact_hue(rgb) << 5) | height
}

#[derive(Clone, Copy)]
pub(crate) struct DetailWindow {
    pub head: u32,
    first: u32,
    pub end: u32,
    pub total: u32,
    pub rgb: bool,
    rows: [u8; DETAIL_BINS as usize],
}

impl DetailWindow {
    const EMPTY: Self = Self {
        head: 0,
        first: 0,
        end: 0,
        total: 0,
        rgb: false,
        rows: [0; DETAIL_BINS as usize],
    };

    /// The HOME indicator and the first reveal require the full window.
    pub fn ready(&self) -> bool {
        self.covers_forward() && self.first <= self.head.saturating_sub(HALF_WINDOW)
    }

    /// A reverse step can uncover one old row while every other row
    /// is still in the export. Keep the export clock while the needle
    /// and the upcoming half of the lane are covered.
    pub(crate) fn covers_forward(&self) -> bool {
        self.first <= self.head
            && self.head < self.total
            && self.end >= (self.head + HALF_WINDOW).min(self.total)
    }

    /// Find the 512-byte payload block containing this row. Each row
    /// pairs two columns of one byte (PWV3) or two bytes (PWV5).
    #[cfg(any(target_os = "none", test, kani))]
    fn block_start(row: u32, rgb: bool) -> u32 {
        let rows = if rgb { 128 } else { 256 };
        row / rows * rows
    }

    #[cfg(any(target_os = "none", test))]
    pub(crate) fn append(&mut self, rows: &[u8], total: u32) {
        // Every read starts at a block boundary and both block sizes
        // divide the ring. The final partial block fits as well.
        let start = usize::try_from(self.end % DETAIL_BINS).expect("row");
        self.rows[start..start + rows.len()].copy_from_slice(rows);
        self.end += u32::try_from(rows.len()).expect("one sector");
        self.first = self.first.max(self.end.saturating_sub(DETAIL_BINS));
        self.total = total;
    }

    fn peak(&self, row: u32) -> Option<u8> {
        (self.first..self.end.min(self.total))
            .contains(&row)
            .then(|| self.rows[usize::try_from(row % DETAIL_BINS).expect("row")])
    }
}

/// Combine eight 64-frame producer runs into one peak. At 48 kHz the
/// oldest visible peak is 188 columns back. A full 18,176-frame PCM
/// ring spans at most 37 columns, including a partial first column.
pub(crate) const LIVE_FRAMES: u32 = 512;
const LIVE_COLUMNS: usize = 256;

/// A pixel keeps the tallest peak and its own spectrum. On a tie a
/// measured hue beats the missing-analysis marker, even if it came later.
pub(crate) fn prefer_peak(old: u8, new: u8) -> bool {
    let height = new & 31;
    height > old & 31 || (height != 0 && height == old & 31 && old >> 5 == 7 && new >> 5 != 7)
}

/// Both rings can supply the same lane. A PWV3 row can borrow its hue
/// from PCM, and a gap in PCM can borrow its height from a partial export.
/// Track both intervals even when only one clock is driving the scroll.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PeakWindow {
    exported: bool,
    rate48: bool,
    head: u32,
    live: (u32, u32),
    revision: u32,
    detail: (u32, u32, u32),
}

impl PeakWindow {
    pub const EMPTY: Self = Self {
        exported: false,
        rate48: false,
        head: 0,
        live: (0, 0),
        revision: 0,
        detail: (0, 0, 0),
    };
}

/// Keep a small live envelope even on a drive with no rekordbox export.
/// Only the LCD uses these peaks, so an empty lane never delays a DAC request.
#[derive(Clone, Copy)]
pub(crate) struct Trace {
    /// A new assignment, even with the same title, invalidates LCD caches.
    /// Transport revisions within the same track leave this unchanged.
    pub generation: u32,
    pub head: u32,
    pub end: u32,
    first_bin: u32,
    // A louder run can replace a retained peak without extending the
    // interval. Only equality between display snapshots matters here.
    pub revision: u32,
    pub detail: DetailWindow,
    pub bpm: u32,
    // None lets the linker zero-initialize the entire PCM queue in SRAM.
    // Even an empty string slice needs a non-null address in the image.
    pub key: Option<&'static str>,
    pub progress: u8,
    pub frames: u32,
    pub rate48: bool,
    pub overview: [u8; 234],
    columns: [u8; LIVE_COLUMNS],
}

impl Trace {
    pub const EMPTY: Self = Self {
        generation: 0,
        head: 0,
        end: 0,
        first_bin: 0,
        revision: 0,
        detail: DetailWindow::EMPTY,
        bpm: 0,
        key: None,
        progress: 0,
        frames: 0,
        rate48: false,
        overview: [0; 234],
        columns: [0; LIVE_COLUMNS],
    };

    pub fn rate(&self) -> u32 {
        if self.rate48 { 48_000 } else { 44_100 }
    }

    pub fn detail_row(&self, frame: u32) -> u32 {
        frame / if self.rate48 { 640 } else { 588 }
    }

    // A 75 Hz export row spans 588 or 640 frames. Use the same
    // projection for playback, the requested cue, and sector selection.
    pub fn position(&mut self, frame: u32) {
        self.head = frame / 64;
        self.detail.head = self.detail_row(frame);
    }

    /// Merge one 64-frame run into a 512-frame column. A reverse fill can
    /// retire PCM long before the matching peaks leave this ring. Reset a
    /// slot only when it no longer represents the same absolute column.
    #[cfg(any(target_os = "none", test, kani))]
    pub fn record(&mut self, pos: u32, x: usize, column: u8) {
        let bin = pos / LIVE_FRAMES;
        if self.end == 0 {
            self.first_bin = bin;
        }
        let index = usize::try_from(bin).expect("32-bit column") % LIVE_COLUMNS;
        // The high bits identify the spectrum, never the amplitude.
        // Keep the winning run's height and hue together.
        let update = self.decoded(bin).is_none_or(|old| prefer_peak(old, column));
        let overview = prefer_peak(self.overview[x], column);
        if update || overview {
            self.revision = self.revision.wrapping_add(1);
        }
        if update {
            self.columns[index] = column;
        }
        // The forward decoder can revisit the middle of the retained
        // interval after a backspin. Only an eviction or a discontinuity
        // can shorten it. Keep the end in 64-frame runs.
        self.end = self.end.max(pos / 64 + 1);
        if overview {
            self.overview[x] = column;
        }
        self.progress = u8::try_from(x).expect("overview column");
    }

    /// Snapshot only drawable data. Hide the decoder's progress during
    /// a distant seek or a pending first reveal. Showing the first PCM
    /// bin then changes the window even at a stationary frame zero.
    pub fn window(&self) -> PeakWindow {
        let exported = self.detail.covers_forward();
        let mut window = PeakWindow {
            exported,
            rate48: self.rate48,
            head: if exported {
                self.detail.head
            } else {
                self.head
            },
            ..PeakWindow::EMPTY
        };
        if self.end != 0 {
            window.live = (self.first_bin, self.end);
            window.revision = self.revision;
        }
        if self.detail.total != 0 {
            window.detail = (self.detail.first, self.detail.end, self.detail.total);
        }
        window
    }

    /// Match the exported time base where available. With a known
    /// source length the cursor uses the consumed 64-frame bins, so
    /// artwork, compression ratio and packet lookahead cannot shift it.
    /// Otherwise the latest packet gives an approximate byte position.
    pub fn cursor(&self) -> u8 {
        if self.detail.head < self.detail.total {
            u8::try_from(self.detail.head * 234 / self.detail.total).expect("overview column")
        } else if self.frames != 0 {
            let x = u64::from(self.head) * 64 * 234 / u64::from(self.frames);
            u8::try_from(x.min(233)).expect("overview column")
        } else if self.head == 0 {
            0
        } else {
            self.progress
        }
    }

    /// Count remaining source seconds, rounding a partial second up.
    /// PCM and FLAC can supply a frame count. The queue counts 64-frame
    /// runs, so the head trails playback by at most 63 frames.
    /// Otherwise use the exported 75 Hz clock when available. Byte
    /// offsets in compressed audio cannot tell us how long is left.
    pub fn remaining(&self) -> Option<u32> {
        if self.frames != 0 {
            let left = self.frames.saturating_sub(self.head.saturating_mul(64));
            Some(left.div_ceil(if self.rate48 { 48_000 } else { 44_100 }))
        } else if self.detail.total != 0 {
            Some(
                self.detail
                    .total
                    .saturating_sub(self.detail.head)
                    .div_ceil(75),
            )
        } else {
            None
        }
    }

    /// Read only the decoded column at this absolute source position.
    /// PWV3 reports intensity in its upper bits, not frequency content.
    fn decoded(&self, index: u32) -> Option<u8> {
        let end = self.end.div_ceil(LIVE_FRAMES / 64);
        if (self.first_bin..end).contains(&index)
            && end - index <= u32::try_from(LIVE_COLUMNS).expect("ring length")
        {
            Some(self.columns[usize::try_from(index).expect("32-bit column") % LIVE_COLUMNS])
        } else {
            None
        }
    }

    /// Convert either time base to the one-byte preview format.
    pub fn display_peak(&self, frame: u32, offset: i32) -> Option<u8> {
        Some(self.color_at(frame, self.peak(offset)?))
    }

    /// Keep the same exported color on both sides of the needle, even
    /// while a partial refill uses the PCM clock. A cue can cover two
    /// live bin starts in one export row, so look up each by source time.
    pub fn color_at(&self, frame: u32, peak: u8) -> u8 {
        if self.detail.rgb
            && let Some(color) = self.detail.peak(self.detail_row(frame))
            && color >> 5 != 7
        {
            return color;
        }
        // PWV3 intensity and all-black PWV5 columns supply no hue.
        let hue = self
            .decoded(frame / LIVE_FRAMES)
            .filter(|&v| v & 31 != 0)
            .map_or(7, |v| v >> 5);
        (peak & 31) | (hue << 5)
    }

    /// A zero peak is silence. Only missing data may use the cue preview.
    /// Keep a partial export visible beyond the decoded lead by mapping
    /// the live bin's first sample back to its absolute 75 Hz row.
    pub fn peak(&self, offset: i32) -> Option<u8> {
        if self.detail.covers_forward() {
            let row = self.detail.head.checked_add_signed(offset)?;
            if row >= self.detail.total {
                return None;
            }
            // Keep each cached height, including zero. Only an uncovered
            // row above the needle needs a peak from decoded audio.
            return self.detail.peak(row).or_else(|| {
                let stride = if self.rate48 { 640 } else { 588 };
                self.decoded(row.checked_mul(stride)? / LIVE_FRAMES)
            });
        }
        let runs = LIVE_FRAMES / 64;
        let index = (self.head / runs).checked_add_signed(offset)?;
        if let Some(column) = self.decoded(index) {
            return Some(column);
        }
        if self.detail.total == 0 {
            return None;
        }
        let row = index.checked_mul(LIVE_FRAMES)? / if self.rate48 { 640 } else { 588 };
        self.detail.peak(row)
    }

    #[cfg(test)]
    pub fn column(&self, offset: i32) -> u8 {
        self.peak(offset).unwrap_or_default()
    }
}

#[cfg(not(target_os = "none"))]
pub(crate) fn trace(_: usize) -> Trace {
    Trace::EMPTY
}

/// The first load must validate the format before it can accept transport.
/// A seek on a known track keeps listening to both presses and releases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum State {
    Empty,
    Loading,
    Seeking,
    Ready,
    #[cfg(any(target_os = "none", test))]
    Unsupported(Format),
    #[cfg(any(target_os = "none", test))]
    Failed,
}

/// Preserve the first packet's rejection reason with the deck. The
/// filename and library metadata need not agree with the audio header.
#[cfg(any(target_os = "none", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Format {
    Block,
    Packet,
    Channels,
    Encoding,
    /// Header rate in Hz. Zero means the field could not be decoded.
    Rate(u32),
    Depth,
    Ogg,
    Aac,
    Other,
}

impl State {
    /// A stopped deck should explain itself in the browser too. Keep
    /// the label short enough for the seven-cell transport rail.
    pub fn issue(self) -> Option<&'static str> {
        self.problem().map(|(label, _, _)| label)
    }

    /// Only the LCD needs the numeric detail. The transport keeps RATE.
    pub fn rejected_rate(self) -> Option<u32> {
        #[cfg(any(target_os = "none", test))]
        if let Self::Unsupported(Format::Rate(hz)) = self {
            return (hz != 0).then_some(hz);
        }
        None
    }

    /// The transport keeps the short label after the load dialog fades.
    pub fn problem(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            #[cfg(any(target_os = "none", test))]
            Self::Unsupported(format) => Some(match format {
                Format::Block => (
                    "BLOCK",
                    "FLAC block too big",
                    "Max 4608 samples per channel",
                ),
                Format::Packet => ("PACKET", "FLAC frame too big", "Max 28 KiB per frame"),
                Format::Channels => ("CHANS", "Channel count", "Use a stereo recording"),
                Format::Encoding => (
                    "CODEC",
                    "WAV / AIFF encoding",
                    "Use uncompressed integer PCM",
                ),
                Format::Rate(0) => ("RATE", "Invalid sample rate", "Use 44.1 or 48 kHz stereo"),
                Format::Rate(_) => ("RATE", "It's not 44.1 / 48 kHz", "Use a resampled copy"),
                Format::Depth => ("BITS", "PCM bit depth", "Use 16 or 24 bits per sample"),
                Format::Ogg => ("OGG", "Ogg unsupported", "Use FLAC, MP3, AAC, WAV, AIFF"),
                Format::Aac => ("AAC", "AAC unsupported", "Use AAC-LC stereo, ADTS/M4A"),
                Format::Other => ("FORMAT", "Unknown format", "Use FLAC, MP3, AAC, WAV, AIFF"),
            }),
            #[cfg(any(target_os = "none", test))]
            Self::Failed => Some((
                "ERROR",
                "Audio read failed",
                "Check for damaged or short data",
            )),
            Self::Empty | Self::Loading | Self::Seeking | Self::Ready => None,
        }
    }
}

// In the FIR build each two-tap pair gets 31 extra samples on either
// side. A missing guard must never add latency or read stale ring data.
#[cfg(feature = "phase-fir")]
const GUARD: usize = FractionalDelay::CENTER;
#[cfg(not(feature = "phase-fir"))]
const GUARD: usize = 0;
const WINDOW_SAMPLES: usize = 2 * OUTPUT_FRAMES + 2 + 2 * GUARD;
#[cfg(feature = "phase-fir")]
const _: () = assert!(2 * GUARD + 2 == FractionalDelay::TAPS);

/// Both ends of a wheel velocity ramp are limited to two source frames
/// per output. Even a reversal spans at most 2 * 128 source frames.
/// Include the starting frame and one more tap for linear interpolation.
#[derive(Clone, Copy)]
#[repr(C, align(4))]
pub(crate) struct Window {
    // First field at offset zero, four bytes per frame. Even an odd
    // source index gives the paired MAC kernel a word-aligned window.
    pcm: [[i16; 2]; WINDOW_SAMPLES],
    #[cfg(feature = "phase-fir")]
    bank: FractionalDelay,
    /// Half-open range of real samples copied from this deck's ring.
    #[cfg(feature = "phase-fir")]
    valid: [usize; 2],
    phase: i32,
    step: i32,
    change: i32,
    travel: Option<(i32, bool)>,
    /// Source frame immediately after the samples handed to the mixer.
    /// The DAC publishes it only when this window has reached the output.
    pub frame: u32,
    pub seconds: u32,
    pub starved: bool,
}

impl Window {
    pub const SILENT: Self = Self {
        pcm: [[0; 2]; WINDOW_SAMPLES],
        #[cfg(feature = "phase-fir")]
        bank: FractionalDelay::Hz44100,
        #[cfg(feature = "phase-fir")]
        valid: [0; 2],
        phase: 0,
        step: 0,
        change: 0,
        travel: None,
        frame: 0,
        seconds: 0,
        starved: false,
    };

    pub fn active(&self) -> bool {
        self.step != 0 || self.change != 0
    }

    /// Actual signed Q16 travel in source frames and the 48 kHz flag
    /// during a scrub or wheel stroke. Ordinary playback uses the motor.
    pub fn travel(&self) -> Option<(i32, bool)> {
        self.travel
    }

    // The integer index is relative to the original trajectory. Its
    // center lies GUARD samples into the copy, so the FIR starts at
    // exactly that unshifted index. Reverse motion changes only the
    // position sequence. The input always runs oldest to newest.
    #[inline]
    fn interpolate(&self, position: i32) -> [I24; 2] {
        let at = usize::try_from(position >> 16).expect("window index");
        #[cfg(feature = "phase-fir")]
        if self.valid[0] <= at && at + FractionalDelay::TAPS <= self.valid[1] {
            let window = self.pcm[at..].first_chunk().expect("complete FIR window");
            let phase = u16::try_from(position & 0xffff).expect("fraction");
            return self
                .bank
                .interpolate_stereo(window, phase)
                .map(I24::from_pcm_i32);
        }

        // At a track edge, during starvation, or in the baseline build,
        // keep the old two-tap result. Q15 times Q10 fits in i32 and
        // dropping two fractional bits produces the DAC's Q23 sample.
        let f = (position >> 6) & 1023;
        core::array::from_fn(|ch| {
            let a = i32::from(self.pcm[GUARD + at][ch]);
            let b = i32::from(self.pcm[GUARD + at + 1][ch]);
            I24::new_unchecked((a * (1024 - f) + b * f) >> 2)
        })
    }

    pub fn render(&self, samples: &mut [[I24; 2]; OUTPUT_FRAMES]) {
        self.render_prefix(samples);
    }

    /// During key-lock engagement only the initial crossfade needs a
    /// second FIR pass. Keep the starting position and velocity intact.
    pub(crate) fn render_prefix(&self, samples: &mut [[I24; 2]]) {
        debug_assert!(samples.len() <= OUTPUT_FRAMES);
        if !self.active() {
            return;
        }
        let mut phase = self.phase;
        // At the midpoint of interval i, the velocity is the starting
        // step plus (2*i + 1) / 256 of the change. Summing those midpoints
        // integrates a linear ramp exactly over 128 output frames. Carry
        // the low eight bits so reverse strokes meet the next window too.
        let mut velocity = (self.step << 8) + self.change;
        let mut residue = 0;
        for sample in samples {
            // Clamp only the lookup. Integrate the complete Q16 ramp
            // so a turn at the history boundary retains its timing.
            *sample = self.interpolate(phase.max(0));
            let total = velocity + residue;
            phase += total >> 8;
            residue = total & 255;
            velocity += 2 * self.change;
        }
    }
}

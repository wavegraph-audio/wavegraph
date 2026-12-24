//! CPU0 owns both USB cursors and their decoded histories. Each successful
//! DAC request hands CPU1 an independent interpolation window, so the audio
//! worker never waits for a sector or borrows a mutable decoder buffer.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "Bounded frame counts, Q16 phase, and byte offsets checked against the file."
)]

use wavegraph_core::sample::I24;
use wavegraph_fm1_core::OUTPUT_FRAMES;

#[cfg(any(target_os = "none", test))]
mod player;
#[cfg(target_os = "none")]
pub(crate) use player::{Player, pull, trace};

/// Keep a small live envelope even on a drive with no rekordbox export.
/// The queue holds at most 8192 / 64 = 128 columns ahead of the head.
/// A 256-column ring leaves at least 128 behind it. Only the LCD uses
/// these peaks, so an empty lane never delays a DAC request.
#[derive(Clone, Copy)]
pub(crate) struct Trace {
    pub head: u32,
    pub end: u32,
    pub overview: [u8; 234],
    columns: [u8; 256],
}

impl Trace {
    pub const EMPTY: Self = Self {
        head: 0,
        end: 0,
        overview: [0; 234],
        columns: [0; 256],
    };

    /// Merge one run contained within a 64-sample column. Partial
    /// runs occur at packet boundaries. Reset each recycled column
    /// only on its first sample, keeping the louder run on either side.
    #[cfg(any(target_os = "none", test))]
    pub fn record(&mut self, pos: u32, x: usize, column: u8) {
        let bin = pos / 64;
        let index = usize::from(bin.to_le_bytes()[0]);
        self.columns[index] = if pos.is_multiple_of(64) {
            column
        } else {
            self.columns[index].max(column)
        };
        self.end = bin + 1;
        self.overview[x] = self.overview[x].max(column);
    }

    /// A negative offset is history. Both edges of the valid interval
    /// matter when the head is near the start or the decoder has stopped.
    pub fn column(&self, offset: i32) -> u8 {
        let Some(index) = self.head.checked_add_signed(offset) else {
            return 0;
        };
        if index >= self.end || self.end - index > 256 {
            return 0;
        }
        self.columns[usize::from(index.to_le_bytes()[0])]
    }
}

#[cfg(not(target_os = "none"))]
pub(crate) fn trace(_: usize) -> Trace {
    Trace::EMPTY
}

/// Only a primed deck may enter PLAY. Error states keep the selected title.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum State {
    Empty,
    Loading,
    Ready,
    #[cfg(any(target_os = "none", test))]
    Unsupported(Format),
    #[cfg(any(target_os = "none", test))]
    Failed,
}

/// Preserve the first packet's rejection reason in one byte. Header
/// checks don't depend on the filename or the library metadata.
#[cfg(any(target_os = "none", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Format {
    Block,
    Packet,
    Channels,
    Encoding,
    PcmRate,
    Depth,
    Ogg,
    Mp3Rate,
    FlacRate,
    Other,
}

impl State {
    /// A stopped deck should explain itself in the browser too. Keep
    /// the label short enough for the seven-cell transport rail.
    pub fn issue(self) -> Option<&'static str> {
        self.problem().map(|(label, _, _)| label)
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
                Format::PcmRate => (
                    "RATE",
                    "WAV / AIFF sample rate",
                    "Use 44.1 or 48 kHz stereo",
                ),
                Format::Depth => ("BITS", "PCM bit depth", "Use 16 or 24 bits per sample"),
                Format::Ogg => ("OGG", "Ogg unsupported", "Use FLAC, MP3, WAV or AIFF"),
                Format::Mp3Rate => ("RATE", "MP3 sample rate", "Use 44.1 kHz stereo"),
                Format::FlacRate => ("RATE", "FLAC sample rate", "Use 44.1 or 48 kHz stereo"),
                Format::Other => ("FORMAT", "Unknown format", "Use FLAC, MP3, WAV or AIFF"),
            }),
            #[cfg(any(target_os = "none", test))]
            Self::Failed => Some((
                "ERROR",
                "Audio read failed",
                "Check for damaged or short data",
            )),
            Self::Empty | Self::Loading | Self::Ready => None,
        }
    }
}

/// At 48 kHz and +12%, the Q16 step is 79859. The last of 128
/// outputs reads index floor((65535 + 127 * 79859) / 65536) = 155
/// at the largest initial phase. Include index 156 for interpolation.
#[derive(Clone, Copy)]
pub(crate) struct Window {
    pcm: [i16; 157],
    phase: usize,
    step: usize,
    pub seconds: u32,
    pub starved: bool,
}

impl Window {
    pub const SILENT: Self = Self {
        pcm: [0; 157],
        phase: 0,
        step: 0,
        seconds: 0,
        starved: false,
    };

    pub fn active(&self) -> bool {
        self.step != 0
    }

    pub fn render(&self, samples: &mut [I24; OUTPUT_FRAMES]) {
        if !self.active() {
            return;
        }
        let mut phase = self.phase;
        for sample in samples {
            // Keep all 16 phase bits in the accumulator. Using ten bits for
            // the weight keeps the Q15 weighted sum inside signed i32.
            // The sum has 25 fractional bits, so drop two to get DAC Q23.
            let at = phase >> 16;
            let f = i32::try_from((phase >> 6) & 1023).expect("ten bits");
            let a = i32::from(self.pcm[at]);
            let b = i32::from(self.pcm[at + 1]);
            *sample = I24::new_unchecked((a * (1024 - f) + b * f) >> 2);
            phase += self.step;
        }
    }
}

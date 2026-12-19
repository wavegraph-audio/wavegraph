//! Audio recordings, progressive loading, and clip analysis.
//!
//! Analysis does not require an allocator or executor. The host owns clip
//! identities, component storage, and scheduling. An analyzer can run on a
//! background thread or in bounded steps on an embedded device.
//! [`cursor::AnalysisCursor`] feeds either a retained recording or a
//! sequential decoder to the same [`tempo::TempoDetector`] and [`key::KeyDetector`].
//!
//! With `alloc`, `waveform::PeakPyramid` retains multiple resolutions.
//! With `std`, `Clip` exposes immutable, progressively published PCM pages
//! and `waveform::Waveform` publishes analysis to concurrent readers.
//! Enable `mp3`, `wav`, `aiff`, `vorbis`, `flac`, `aac`, or `alac` to
//! add file decoding and track metadata for that format.
//! Open a file once with `Load::open`. Playback and analysis can borrow the
//! same immutable stereo PCM16LE pages at `SAMPLE_RATE`. Readers retain
//! their own positions, and decoded pages remain in memory until the final
//! reader drops the clip. A seek beyond the decoded prefix can resume as
//! soon as the requested frames arrive.
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

mod catalog;
pub use catalog::{AnalysisStorage, Library, Storage};
mod export_path;
pub use export_path::{ExportPath, InvalidExportPath};
#[cfg(feature = "onelibrary")]
pub mod onelibrary;

#[cfg(feature = "anlz")]
pub use wavegraph_rbox::{anlz, sidecar};
#[cfg(all(feature = "rbox", any(unix, windows)))]
pub mod analysis_files;

pub mod cursor;
pub mod key;
#[cfg(feature = "midi")]
pub mod midi;
#[cfg(all(feature = "record", any(unix, windows)))]
pub mod record;
pub mod tempo;
pub mod waveform;

#[cfg(feature = "std")]
mod clip;
#[cfg(all(feature = "decode", any(unix, windows)))]
mod library;
#[cfg(feature = "decode")]
mod load;
#[cfg(feature = "alloc")]
mod metadata;
#[cfg(feature = "decode")]
mod pcm;
#[cfg(feature = "std")]
mod source;
#[cfg(feature = "decode")]
mod track;

#[cfg(feature = "std")]
pub use clip::{Clip, ClipPages, ClipWriter, Extent};
#[cfg(all(
    feature = "decode",
    feature = "midi",
    feature = "record",
    any(unix, windows)
))]
pub use library::Exports;
#[cfg(all(feature = "decode", any(unix, windows)))]
pub use library::{DirectoryStorage, LibraryEntry, SongLibrary};
#[cfg(feature = "decode")]
pub use load::{Load, LoadEvent};
#[cfg(feature = "alloc")]
pub use metadata::{CoverArt, MusicalMetadata, Track, TrackMetadata, TrackPath};
#[cfg(feature = "std")]
pub use source::TrackSource;
#[cfg(feature = "decode")]
pub use track::read_track;

/// Whether a filename has an extension associated with an enabled format.
/// Opening the file checks its contents and audio track.
#[cfg(feature = "decode")]
#[must_use]
pub fn supports_path(path: &std::path::Path) -> bool {
    format_enabled(path) == Some(true)
}

#[cfg(feature = "decode")]
fn format_enabled(path: &std::path::Path) -> Option<bool> {
    const FORMATS: &[(&[&str], bool)] = &[
        (&["mp3"], cfg!(feature = "mp3")),
        (&["wav", "wave"], cfg!(feature = "wav")),
        (&["aif", "aiff", "aifc"], cfg!(feature = "aiff")),
        (&["ogg", "oga"], cfg!(feature = "vorbis")),
        (&["flac"], cfg!(feature = "flac")),
        (
            &["m4a", "mp4"],
            cfg!(any(feature = "aac", feature = "alac")),
        ),
        (&["aac", "adts"], cfg!(feature = "aac")),
        (&["alac"], cfg!(feature = "alac")),
    ];
    let extension = path.extension()?;
    FORMATS.iter().find_map(|(extensions, enabled)| {
        extensions
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext))
            .then_some(*enabled)
    })
}

/// Sample rate of the desktop loader's normalized PCM.
pub const SAMPLE_RATE: u32 = 44_100;
/// Stereo frames per published page, except for the final tail.
pub const CHUNK_FRAMES: usize = 2048;
/// Bytes per interleaved stereo PCM16LE frame.
pub const FRAME_BYTES: usize = 4;

/// One incremental analysis pass over consecutive stereo PCM16LE frames.
///
/// Input is frame-aligned. Its sample rate and any other configuration are
/// supplied when constructing the pass. The host chooses the chunk size,
/// scheduling, and how results are published as clip components.
pub trait Analyzer: Send {
    /// Process the next chunk, containing complete stereo frames.
    fn process(&mut self, pcm: &[u8]);

    /// Notify the analyzer that there will be no more input.
    fn finish(&mut self) {}
}

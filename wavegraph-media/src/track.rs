use super::pcm::{PcmReader, Probed, probe};
use super::{CoverArt, Track, TrackMetadata, TrackSource};
use std::{io, path::Path};
use wavegraph_codec::container::Tags;

/// Read an enabled audio file's display tags without decoding samples.
///
/// # Errors
/// Returns I/O errors and rejects unrecognized or unsupported audio.
pub fn read_track(path: &Path) -> io::Result<Track> {
    Ok(TrackSource::local(path).read_metadata(false)?.track)
}

impl TrackSource {
    /// Probe this recording without decoding PCM. Include embedded artwork if requested.
    ///
    /// # Errors
    /// Reports file access and unsupported or invalid media errors.
    pub fn read_metadata(&self, include_art: bool) -> io::Result<TrackMetadata> {
        Ok(inspect(self, include_art)?.metadata)
    }
}

/// Open a track on the decoder worker. Audio is read on demand by `next_chunk`.
pub(super) fn open_track(
    source: &TrackSource,
    include_art: bool,
) -> io::Result<(TrackMetadata, PcmReader, std::fs::Metadata)> {
    let file = inspect(source, include_art)?;
    Ok((file.metadata, PcmReader::open(file.format)?, file.stat))
}

struct ProbedTrack {
    stat: std::fs::Metadata,
    metadata: TrackMetadata,
    format: Probed,
}

fn inspect(source: &TrackSource, include_art: bool) -> io::Result<ProbedTrack> {
    let path = source.name();
    if super::format_enabled(path) == Some(false) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "audio format disabled",
        ));
    }
    let file = source.open()?;
    let stat = file.metadata()?;
    let mut tags = DisplayTags::new(path, include_art);
    let format = probe(file, Some(stat.len()), &mut tags)?;
    #[cfg(all(any(unix, windows), feature = "onelibrary-db"))]
    if let Some((catalog, musical)) = &source.tags {
        tags.metadata.track = catalog.track.clone();
        tags.metadata.title_from_filename = catalog.title_from_filename;
        tags.metadata.musical = musical.or(tags.metadata.musical);
    }
    Ok(ProbedTrack {
        stat,
        metadata: tags.metadata,
        format,
    })
}

struct DisplayTags {
    metadata: TrackMetadata,
    // Only copy an embedded picture if it improves on the current choice.
    // Library scans start with a threshold of zero and never copy pictures.
    cover_rank: u8,
}

impl DisplayTags {
    // A 64 KiB encoded text field can expand to three UTF-8 bytes per
    // malformed byte. Xiph comments can also arrive as borrowed strings
    // of arbitrary length. Reserve before replacing a useful fallback.
    fn replace(field: &mut String, value: &str) -> bool {
        if value.len() > 3 * 64 * 1024
            || field
                .try_reserve_exact(value.len().saturating_sub(field.len()))
                .is_err()
        {
            return false;
        }
        field.clear();
        field.push_str(value);
        true
    }

    fn new(path: &Path, include_art: bool) -> Self {
        Self {
            metadata: TrackMetadata {
                track: Track {
                    path: path.to_owned(),
                    title: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    artist: String::new(),
                    album: String::new(),
                },
                title_from_filename: true,
                musical: Default::default(),
                cover_art: None,
            },
            cover_rank: if include_art { 3 } else { 0 },
        }
    }
}

impl Tags for DisplayTags {
    fn text(&mut self, name: &str, value: &str) {
        let value = value.trim_matches(|ch: char| ch == '\0' || ch.is_whitespace());
        if value.is_empty() {
            return;
        }
        let track = &mut self.metadata.track;
        let matches = |names: &[&str]| names.iter().any(|field| name.eq_ignore_ascii_case(field));
        if matches(&["TITLE"]) || (name == "ID3V1_TITLE" && self.metadata.title_from_filename) {
            if Self::replace(&mut track.title, value) {
                self.metadata.title_from_filename = false;
            }
        } else if matches(&["ARTIST"]) || (name == "ID3V1_ARTIST" && track.artist.is_empty()) {
            Self::replace(&mut track.artist, value);
        } else if matches(&["ALBUM"]) || (name == "ID3V1_ALBUM" && track.album.is_empty()) {
            Self::replace(&mut track.album, value);
        } else if matches(&["TBP", "TBPM", "BPM", "TEMPO"]) {
            if let Some(bpm) = tagged_bpm(value) {
                self.metadata.musical.bpm_tenths = Some(bpm);
            }
        } else if matches(&["TKEY", "TKE", "INITIALKEY", "INITIAL KEY", "KEY"])
            && let Some(key) = crate::key::Key::from_label(value)
        {
            self.metadata.musical.key = Some(key);
        }
    }

    fn wants_picture(&self) -> bool {
        self.cover_rank != 0
    }

    fn picture(&mut self, kind: u8, mime: &str, data: &[u8]) {
        let rank = match kind {
            3 => 0, // Front cover.
            0 => 1, // Unspecified.
            4 => 2, // Back cover.
            _ => return,
        };
        if rank < self.cover_rank
            && !data.is_empty()
            && data.len() <= 16 * 1024 * 1024
            && mime != "-->"
        {
            // Commit both fields and the rank together. An optional
            // picture that cannot be stored must not mask a later one.
            let mut media_type = String::new();
            let mut image = Vec::new();
            if !Self::replace(&mut media_type, mime) || image.try_reserve_exact(data.len()).is_err()
            {
                return;
            }
            image.extend_from_slice(data);
            self.cover_rank = rank;
            self.metadata.cover_art = Some(CoverArt {
                media_type,
                data: image,
            });
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The rounded tempo is checked against the positive u16 range."
)]
fn tagged_bpm(value: &str) -> Option<core::num::NonZeroU16> {
    use core::num::NonZeroU16;
    let bpm = value.parse::<f64>().ok()?;
    let tenths = (bpm * 10.).round();
    if (1.0..=f64::from(u16::MAX)).contains(&tenths) {
        NonZeroU16::new(tenths as u16)
    } else {
        None
    }
}

#[cfg(all(test, feature = "mp3"))]
mod tests {
    use super::*;
    use crate::{Load, LoadEvent};
    use core::time::Duration;
    use std::{fs, sync::mpsc};

    #[test]
    fn skipped_display_fields_preserve_fallbacks() {
        let mut tags = DisplayTags::new(Path::new("set.mp3"), true);
        let oversized = "A".repeat(3 * 64 * 1024 + 1);
        tags.text("TITLE", &oversized);
        assert!(tags.metadata.title_from_filename);
        tags.text("ID3V1_TITLE", "fallback");
        tags.text("TITLE", &oversized);
        assert_eq!(tags.metadata.track.title, "fallback");
        tags.picture(3, &oversized, b"front");
        assert!(tags.wants_picture());
        tags.picture(4, "image/png", b"back");
        assert_eq!(
            tags.metadata.cover_art.as_ref().map(|c| c.data.as_slice()),
            Some(&b"back"[..])
        );
    }

    #[test]
    fn reads_fractional_tempo_and_key_from_id3_user_text() -> io::Result<()> {
        let id3 = b"ID3\x03\0\0\0\0\0\x2f\
            TXXX\0\0\0\x0d\0\0\0TEMPO\x00125.75\
            TXXX\0\0\0\x0e\0\0\0INITIALKEY\0Am";
        let mut tags = DisplayTags::new(Path::new("set.mp3"), false);
        wavegraph_codec::container::id3::read(&mut id3.as_slice(), 0, None, &mut tags)
            .map_err(io::Error::other)?;
        assert_eq!(
            tags.metadata
                .musical
                .bpm_tenths
                .map(core::num::NonZeroU16::get),
            Some(1258)
        );
        assert_eq!(tags.metadata.musical.key, crate::key::Key::from_label("Am"));
        Ok(())
    }

    #[test]
    fn tempo_tags_accept_decimal_text_and_reject_unknown_values() {
        for value in ["124", "124.0", "124.00"] {
            assert_eq!(
                tagged_bpm(value).map(core::num::NonZeroU16::get),
                Some(1240)
            );
        }
        for tag in ["0", "-1", "NaN", "inf", "1e30", "125-ish"] {
            assert_eq!(tagged_bpm(tag), None);
        }
    }

    #[test]
    fn publishes_normalized_metadata_before_pcm_even_without_a_title() -> io::Result<()> {
        // Two APIC frames, back cover then front, plus an artist and a blank title.
        let partial = b"ID3\x03\0\0\0\0\0\x52\
            APIC\0\0\0\x10\0\0\0image/jpeg\0\x04\0bk\
            APIC\0\0\0\x10\0\0\0image/png\0\x03\0art\
            TPE1\0\0\0\x07\0\0\0Artist\
            TIT2\0\0\0\x03\0\0\0  ";
        for (label, tags) in [("partial", partial.as_slice()), ("untagged", &[])] {
            let stem = format!("wavegraph-{label}-{}", std::process::id());
            let path = std::env::temp_dir().join(format!("{stem}.mp3"));
            let mut frame = [0; 417];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            fs::write(&path, [tags, &frame.repeat(3)].concat())?;
            let (send, receive) = mpsc::channel();
            let load = Load::open_with_events(&path, move |event| {
                let _ = send.send(event);
            })?;
            let next = || {
                receive
                    .recv_timeout(Duration::from_secs(5))
                    .expect("decoder event")
            };
            let LoadEvent::Metadata(metadata) = next() else {
                return Err(io::Error::other("expected metadata first"));
            };
            assert_eq!(metadata.track.title, stem);
            assert!(metadata.title_from_filename);
            if tags.is_empty() {
                assert!(metadata.cover_art.is_none());
            } else {
                assert_eq!(metadata.track.artist, "Artist");
                let cover = metadata.cover_art.expect("embedded front cover");
                assert_eq!(cover.media_type, "image/png");
                assert_eq!(cover.data, b"art");
            }
            assert!(matches!(next(), LoadEvent::PageReady));
            let mut event = next();
            while matches!(event, LoadEvent::PageReady) {
                event = next();
            }
            assert!(matches!(event, LoadEvent::Finished));
            assert_eq!(load.error(), None);
            assert_eq!(load.ready().expect("playable").title, stem);
            fs::remove_file(path)?;
        }
        Ok(())
    }

    #[test]
    fn reads_a_tagged_mp3_in_playable_stereo_pages() -> io::Result<()> {
        // Three 128 kbit/s, 44.1 kHz MPEG-1 Layer III frames with silent granules.
        let mut frames = vec![0; 417 * 3];
        for frame in frames.as_chunks_mut::<417>().0 {
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        }
        let path = std::env::temp_dir().join(format!("outside library {}.MP3", std::process::id()));
        let mut tagged =
            b"ID3\x03\x00\x00\x00\x00\x00\x10TIT2\x00\x00\x00\x06\x00\x00\x00Fresh".to_vec();
        tagged.extend(frames);
        fs::write(&path, tagged)?;
        let (metadata, mut reader, _) = open_track(&TrackSource::local(&path), true)?;
        assert_eq!(metadata.track.path, path);
        assert_eq!(metadata.track.title, "Fresh");
        assert!(!metadata.title_from_filename);
        let first = reader.next_chunk()?.expect("first PCM page");
        let last = reader.next_chunk()?.expect("short final page");
        assert_eq!(first.len(), crate::CHUNK_FRAMES * 4);
        assert_eq!(first.len() + last.len(), 3 * 1152 * 4);
        assert!(first.into_iter().chain(last).all(|b| b == 0));
        assert!(reader.next_chunk()?.is_none());
        assert!(reader.next_chunk()?.is_none());
        drop(reader);
        fs::remove_file(path)?;
        Ok(())
    }
}

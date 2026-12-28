//! Exercise discovery, tags, pictures, and decoded PCM with real containers.
//!
//! Fixtures were generated with FFmpeg 7.1 from an 80 ms, 440 Hz sine wave
//! at 22,050 Hz and a solid blue 2×2 PNG. The 24-bit WAV inverts its right
//! channel. All other sources are mono. There is no external recording.
#![cfg(feature = "decode")]

use core::{error::Error, time::Duration};
use std::{path::Path, sync::mpsc};
use wavegraph_media::{Clip, Load, LoadEvent, read_track, supports_path};

const COVER: &[u8] = include_bytes!("fixtures/cover.png");

#[test]
fn discoveries_follow_the_compiled_formats() {
    for (extension, supported) in [
        ("WAV", cfg!(feature = "wav")),
        ("wave", cfg!(feature = "wav")),
        ("AiF", cfg!(feature = "aiff")),
        ("aiff", cfg!(feature = "aiff")),
        ("aifc", cfg!(feature = "aiff")),
        ("mp3", cfg!(feature = "mp3")),
        ("Ogg", cfg!(feature = "vorbis")),
        ("oga", cfg!(feature = "vorbis")),
        ("FLAC", cfg!(feature = "flac")),
        ("aac", cfg!(feature = "aac")),
        ("adts", cfg!(feature = "aac")),
        ("alac", cfg!(feature = "alac")),
        ("m4a", cfg!(any(feature = "aac", feature = "alac"))),
        ("mp4", cfg!(any(feature = "aac", feature = "alac"))),
        ("m3u", false),
    ] {
        assert_eq!(
            supports_path(&Path::new("tone").with_extension(extension)),
            supported,
            "{extension}"
        );
    }
}

#[cfg(feature = "wav")]
#[test]
fn invalid_wave_layout_never_reaches_the_first_page() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("layout.wav");
    // The fixture is WAVEFORMATEXTENSIBLE with two packed 24-bit channels.
    // Both the browser and the asynchronous loader must reject a bad layout
    // before exposing a track or publishing any audio.
    for (field, value) in [
        (22..24, 0_u16),
        (22..24, u16::MAX),
        (32..34, 2),
        (38..40, 25),
    ] {
        let mut bytes = *include_bytes!("fixtures/tone.wav");
        bytes[field].copy_from_slice(&value.to_le_bytes());
        std::fs::write(&path, bytes)?;
        assert!(read_track(&path).is_err());
        let (send, receive) = mpsc::channel();
        let load = Load::open_with_events(&path, move |event| {
            let _ = send.send(event);
        })?;
        assert!(matches!(
            receive.recv_timeout(Duration::from_secs(5))?,
            LoadEvent::Finished
        ));
        assert!(load.error().is_some());
        assert_eq!(load.frames(), 0);
    }
    Ok(())
}

#[test]
fn scan_and_decode_agree_on_codecs_and_display_tags() -> Result<(), Box<dyn Error>> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (name, enabled) in [
        ("tone.mp3", cfg!(feature = "mp3")),
        ("tone.wav", cfg!(feature = "wav")),
        ("tone.aiff", cfg!(feature = "aiff")),
        ("tone.ogg", cfg!(feature = "vorbis")),
        ("tone.flac", cfg!(feature = "flac")),
        ("aac.m4a", cfg!(feature = "aac")),
        ("raw.aac", cfg!(feature = "aac")),
        ("tagged.adts", cfg!(feature = "aac")),
        ("lossless.m4a", cfg!(feature = "alac")),
    ] {
        let path = fixtures.join(name);
        let scan = read_track(&path);
        let (send, receive) = mpsc::channel();
        let load = Load::open_with_events(&path, move |event| {
            let _ = send.send(event);
        })?;
        let next = || {
            receive
                .recv_timeout(Duration::from_secs(5))
                .expect("decoder event")
        };
        let first = next();
        if !enabled {
            assert!(scan.is_err(), "indexed disabled {name}");
            assert!(matches!(first, LoadEvent::Finished), "{name}");
            assert!(load.error().is_some(), "loaded disabled {name}");
            continue;
        }

        let scan = scan.map_err(|error| format!("{name}: {error}"))?;
        assert_eq!(scan.path, path);
        let LoadEvent::Metadata(metadata) = first else {
            return Err(format!(
                "{name}: expected metadata, decoder error {:?}",
                load.error()
            )
            .into());
        };
        let untagged = name == "raw.aac";
        let expected = if untagged {
            ("raw", "", "")
        } else {
            ("Test Tone", "WaveGraph", "Codec Tests")
        };
        for track in [&metadata.track, &scan] {
            assert_eq!(
                (&*track.title, &*track.artist, &*track.album),
                expected,
                "{name}"
            );
        }
        assert_eq!(metadata.title_from_filename, untagged, "{name}");
        if matches!(name, "tone.wav" | "raw.aac" | "tagged.adts") {
            assert!(metadata.cover_art.is_none(), "{name}");
        } else {
            let cover = metadata.cover_art.expect(name);
            assert_eq!(cover.media_type, "image/png", "{name}");
            assert_eq!(cover.data, COVER, "{name}");
        }
        assert!(
            matches!(next(), LoadEvent::PageReady),
            "{name}: {:?}",
            load.error()
        );
        let mut event = next();
        while matches!(event, LoadEvent::PageReady) {
            event = next();
        }
        assert!(matches!(event, LoadEvent::Finished), "{name}");
        assert_eq!(load.error(), None, "{name}");
        assert!(load.clip().is_complete(), "{name}");
        // The source rate is half the graph rate. Vorbis ends at the final
        // granule (1,764), MP3 keeps 1,775 frames after the LAME trim, and
        // AAC preserves all three 1,024-frame packets including priming.
        let native_frames = match name {
            "tone.mp3" => 1775,
            "aac.m4a" | "raw.aac" | "tagged.adts" => 3072,
            _ => 1764,
        };
        assert_eq!(load.frames(), 2 * native_frames, "{name}");
        assert_stereo_tone(load.clip(), name);
    }
    Ok(())
}

fn assert_stereo_tone(clip: &Clip, name: &str) {
    let mut peak = 0;
    for page in (0..).map_while(|index| clip.chunk(index)) {
        for &[a, b, c, d] in page.as_chunks::<4>().0 {
            let left = i16::from_le_bytes([a, b]);
            let right = i16::from_le_bytes([c, d]);
            if name == "tone.wav" {
                assert!(left.saturating_neg().abs_diff(right) <= 1, "{name}");
            } else {
                assert_eq!(left, right, "{name}");
            }
            peak = peak.max(left.unsigned_abs());
        }
    }
    assert!(peak > 1000, "inaudible {name} ({peak})");
}

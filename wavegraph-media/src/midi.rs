//! One instrument's performance from a Standard MIDI File (SMF).
//!
//! Merge format 0 or 1 tracks on their musical timeline. Apply the tempo
//! map once, off the playback thread. The sender gets absolute deadlines,
//! including the final rest. See [Standard MIDI Files 1.0](https://midi.org/standard-midi-files),
//! the header division, track delta times, Set Tempo, and End of Track.

use crate::TrackSource;
use core::time::Duration;
use midly::{Format, MetaMessage, MidiMessage, Timing, TrackEventKind};
use std::{
    io::{self, Read},
    path::Path,
};

/// Recognize .mid and .midi without changing the set of audio decoder formats.
#[must_use]
pub fn supports_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi"))
}

/// A note or controller on the selected output channel, relative to the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Time since the start of the file, including any leading silence.
    pub at: Duration,
    /// Complete three-byte channel message.
    pub bytes: [u8; 3],
}

/// Ordered events for one external instrument. No bank, program or SysEx dumps.
#[derive(Debug)]
pub struct Performance {
    /// Simultaneous messages retain track order and then event order.
    pub events: Vec<Event>,
    /// End of the longest track.
    pub duration: Duration,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "expected a metrical format 0/1 MIDI file with one part, notes and CCs",
    )
}

impl Performance {
    /// Open a selected file through its original directory handle.
    ///
    /// # Errors
    /// Refuses oversized files (8 MiB), invalid selections and unsupported MIDI.
    pub fn open(source: &TrackSource, channel: u8) -> io::Result<Self> {
        const MAX_BYTES: u64 = 8 * 1024 * 1024;
        let mut data = Vec::new();
        source.open()?.take(MAX_BYTES + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MIDI file exceeds 8 MiB",
            ));
        }
        Self::parse(&data, channel)
    }

    /// Route one SMF part to a one-based WGL channel. Never fold multiple
    /// instruments onto one synth or forward arbitrary device setup commands.
    ///
    /// # Errors
    /// Rejects invalid timing, over 262144 events, multiple source channels,
    /// unsupported messages, missing track ends, and timelines over 24 hours.
    pub fn parse(data: &[u8], channel: u8) -> io::Result<Self> {
        let (header, tracks) = midly::parse(data).map_err(|_| invalid())?;
        let Timing::Metrical(division) = header.timing else {
            return Err(invalid());
        };
        let ppqn = u128::from(division.as_int());
        if !(1..=16).contains(&channel) || ppqn == 0 || header.format == Format::Sequential {
            return Err(invalid());
        }

        // Deltas restart at zero in each track. Stable sorting absolute ticks
        // preserves a new Note On before an old Note Off during a slide.
        let mut timeline = Vec::new();
        let mut part = None;
        // midly's streaming iterator exposes the header count as its size
        // hint. Check it here because we bound events before collecting.
        let expected = tracks.size_hint().0;
        let mut count = 0;
        for (i, track) in tracks.enumerate() {
            count = i.saturating_add(1);
            if i != 0 && header.format == Format::SingleTrack {
                return Err(invalid());
            }
            let mut tick = 0_u64;
            let mut ended = false;
            for event in track.map_err(|_| invalid())? {
                if ended || timeline.len() >= 262_144 {
                    return Err(invalid());
                }
                let event = event.map_err(|_| invalid())?;
                tick = tick
                    .checked_add(u64::from(event.delta.as_int()))
                    .ok_or_else(invalid)?;
                ended = matches!(event.kind, TrackEventKind::Meta(MetaMessage::EndOfTrack));
                timeline.push((tick, event.kind));
            }
            if !ended {
                return Err(invalid());
            }
        }
        if count != expected {
            return Err(invalid());
        }
        timeline.sort_by_key(|event| event.0);

        // Tempo is microseconds per quarter, initially 60,000,000 / 120.
        // For d ticks, elapsed ns = d * tempo * 1000 / ppqn. Keep the
        // common denominator through tempo changes to avoid cumulative
        // rounding. An SMF delta has 28 bits and tempo has 24. Even after
        // summing 2^18 events the numerator fits comfortably in u128.
        let mut tempo = 500_000_u128;
        let mut last = 0_u64;
        let mut elapsed = 0_u128;
        let mut duration = Duration::ZERO;
        let mut events = Vec::new();
        for (tick, kind) in timeline {
            let delta = u128::from(tick.saturating_sub(last));
            elapsed = elapsed.saturating_add(delta.saturating_mul(tempo).saturating_mul(1000));
            let ns = elapsed.checked_div(ppqn).ok_or_else(invalid)?;
            duration = Duration::from_nanos(u64::try_from(ns).map_err(|_| invalid())?);
            if duration > Duration::from_secs(86_400) {
                return Err(invalid());
            }
            last = tick;
            match kind {
                TrackEventKind::Meta(MetaMessage::Tempo(value)) => {
                    tempo = u128::from(value.as_int());
                    if tempo == 0 {
                        return Err(invalid());
                    }
                }
                TrackEventKind::Meta(_) => {}
                TrackEventKind::Midi {
                    channel: input,
                    message,
                } => {
                    if part.replace(input).is_some_and(|old| old != input) {
                        return Err(invalid());
                    }
                    let (kind, key, value) = match message {
                        MidiMessage::NoteOn { key, vel } if vel.as_int() != 0 => (0x90, key, vel),
                        MidiMessage::NoteOn { key, vel } | MidiMessage::NoteOff { key, vel } => {
                            (0x80, key, vel)
                        }
                        MidiMessage::Controller { controller, value }
                            if controller.as_int() < 120 =>
                        {
                            (0xb0, controller, value)
                        }
                        _ => return Err(invalid()),
                    };
                    events.push(Event {
                        at: duration,
                        bytes: [
                            kind | channel.saturating_sub(1),
                            key.as_int(),
                            value.as_int(),
                        ],
                    });
                }
                _ => return Err(invalid()),
            }
        }
        if events.is_empty() {
            return Err(invalid());
        }
        Ok(Self { events, duration })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tracks: &[&[u8]]) -> Vec<u8> {
        let count = u16::try_from(tracks.len()).expect("small test file");
        let mut bytes = b"MThd\0\0\0\x06\0\x01".to_vec();
        bytes.extend(count.to_be_bytes());
        bytes.extend(100_u16.to_be_bytes());
        for track in tracks {
            bytes.extend(b"MTrk");
            bytes.extend(
                u32::try_from(track.len())
                    .expect("short track")
                    .to_be_bytes(),
            );
            bytes.extend(*track);
        }
        bytes
    }

    #[test]
    fn tempo_change_overlap_accents_cc_and_trailing_silence() -> io::Result<()> {
        // 100 ticks/quarter. The tempo doubles after half a second.
        // A new note begins 6 ticks (15 ms) before the old note ends.
        let tempo = b"\x64\xff\x51\x03\x03\xd0\x90\x64\xff\x2f\x00";
        let part = b"\x00\x93\x2b\x01\x64\x37\x7f\x06\x2b\x00\x00\xb3\x4a\x55\x2c\x83\x37\x00\x00\xff\x2f\x00";
        let p = Performance::parse(&file(&[tempo, part]), 16)?;
        let messages: Vec<_> = p
            .events
            .iter()
            .map(|e| (e.at.as_millis(), e.bytes))
            .collect();
        assert_eq!(
            messages,
            [
                (0, [0x9f, 43, 1]),
                (500, [0x9f, 55, 127]),
                (515, [0x8f, 43, 0]),
                (515, [0xbf, 74, 85]),
                (625, [0x8f, 55, 0]),
            ]
        );
        assert_eq!(p.duration, Duration::from_millis(750));
        Ok(())
    }

    #[test]
    fn reject_ambiguous_or_unsupported_input() {
        let part = b"\0\x90\x2b\x01\0\xff\x2f\0";
        for other in [
            &b"\0\x91\x2b\x01\0\xff\x2f\0"[..],
            b"\0\xf0\x01\xf7\0\xff\x2f\0",
            b"\0\xff\x51\x03\0\0\0\0\xff\x2f\0",
            b"\0\xb0\x7b\0\0\xff\x2f\0",
            b"\0\x90\x2b\x01",
        ] {
            assert!(Performance::parse(&file(&[part, other]), 1).is_err());
        }
        for channel in [0, 17] {
            assert!(Performance::parse(&file(&[part]), channel).is_err());
        }
        assert!(Performance::parse(b"bad header", 1).is_err());
        let mut missing_track = file(&[part]);
        missing_track[11] = 2;
        assert!(Performance::parse(&missing_track, 1).is_err());
    }
}

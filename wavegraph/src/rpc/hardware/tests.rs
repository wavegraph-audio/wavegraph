//! Exercise the same catalog and transport as wr with an in-process MIDI
//! receiver and a clocked stereo return. No device access is needed.
use super::*;
use crate::OutputMode;
use core::cell::Cell;
use std::{fs, os::unix::net::UnixStream};
use wavegraph_audio::{Block, Capture};
use wavegraph_media::midi::Event;
use wavegraph_remote::{Client, UnixTransport, media::TrackId};

#[test]
fn recording_only_export_captures_the_software_master() -> io::Result<()> {
    use wavegraph_media::record::Recordings;

    let folder = tempfile::tempdir()?;
    let mut session = Session::new(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
    let (mut recorder, tap) = Recorder::new(Recordings::open(folder.path())?, crate::SAMPLE_RATE);
    session.set_recording_tap(tap);
    let take = recorder.start()?;
    let mut expected = Vec::new();
    for _ in 0..32 {
        let (block, _) = session.render_block()?;
        for sample in block.into_iter().flatten() {
            expected.extend_from_slice(&sample.clamp(-8_388_608, 8_388_607).to_le_bytes()[..3]);
        }
    }
    assert!(expected.iter().any(|b| *b != 0));
    let wav = fs::read(folder.path().join(take.finish()?))?;
    assert_eq!(&wav[44..], expected);
    Ok(())
}

#[test]
fn stop_during_slide_releases_every_voice_and_the_pedal() -> io::Result<()> {
    let mut packets = Vec::new();
    let stopped = Cell::new(false);
    let messages = [
        [0xb2, 64, 127],
        [0x92, 43, 1],
        [0x92, 55, 127],
        [0x92, 50, 1],
    ];
    let performance = Performance {
        events: messages
            .into_iter()
            .map(|bytes| Event {
                at: Duration::ZERO,
                bytes,
            })
            .collect(),
        duration: Duration::from_secs(3600),
    };
    perform(
        &performance,
        &mut |data| {
            packets.push(<[u8; 3]>::try_from(data).map_err(io::Error::other)?);
            if packets.len() == 3 {
                stopped.set(true);
            }
            Ok(())
        },
        None,
        || stopped.get(),
    )?;
    assert_eq!(
        packets,
        [
            [0xb2, 64, 127],
            [0x92, 43, 1],
            [0x92, 55, 127],
            [0xb2, 64, 0],
            [0x82, 43, 0],
            [0x82, 55, 0]
        ]
    );
    Ok(())
}

struct Return(Instant);

impl Capture for Return {
    type Error = io::Error;
    fn read(&mut self, block: &mut Block) -> io::Result<bool> {
        if self.0.elapsed() < Duration::from_millis(2) {
            return Ok(false);
        }
        self.0 = Instant::now();
        block.fill([0x123456, -2]);
        Ok(true)
    }
}

#[tokio::test]
async fn take_through_wr_preserves_the_return_and_invalidates_old_ids_on_rescan() -> io::Result<()>
{
    let midi = tempfile::tempdir()?;
    let recorded = tempfile::tempdir()?;
    // Format 0, 100 PPQN at 120 BPM, 15 ms of overlap.
    let bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x64MTrk\0\0\0\x14\0\x94\x2b\x01\x04\x94\x37\x7f\x03\x84\x2b\0\x01\x84\x37\0\0\xff\x2f\0";
    fs::write(midi.path().join("slide.MID"), bytes)?;
    let roots = Exports::open(None, Some(midi.path()), Some(recorded.path()))?;
    let patch = crate::compile(include_str!("../../../patches/kenton.wg"))?;
    let mut session = Session::new(patch, 122, OutputMode::Headless)?;
    let sent = Arc::new(Mutex::new(Vec::new()));
    let messages = sent.clone();
    let rpc = session.export_with(
        roots,
        Some(Box::new(move |msg| {
            messages
                .lock()
                .map_err(|_| io::ErrorKind::BrokenPipe)?
                .push(<[u8; 3]>::try_from(msg).map_err(io::Error::other)?);
            Ok(())
        })),
    )?;
    let (client, server) = UnixStream::pair()?;
    let control = async move {
        let drive = tokio::task::spawn_blocking(move || -> io::Result<()> {
            let mut wr = Client::new(UnixTransport::from(client));
            let timeout = Duration::from_secs(3);
            let (track, path) = wr
                .library_entry(TrackId::FIRST, timeout)?
                .ok_or(io::ErrorKind::NotFound)?;
            assert_eq!(path, "midi/slide.MID");
            assert_eq!(
                wr.track_metadata(track, true, timeout)?.track.title,
                "slide"
            );
            let until = Instant::now();
            let graph = loop {
                match wr.graph(timeout) {
                    Ok(g) => break g,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock && until.elapsed() < timeout =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e),
                }
            };
            let node = graph.node("kenton").ok_or(io::ErrorKind::NotFound)?.id;
            let take = Action::Take { track, node };
            let status = wr.media_action(take, timeout)?;
            assert!(status.starts_with("playing + recording recorded/"));
            assert_eq!(
                wr.media_action(Action::Rescan, timeout)
                    .expect_err("busy")
                    .kind(),
                io::ErrorKind::WouldBlock
            );
            let start = Instant::now();
            loop {
                let status = wr.media_action(Action::Status, timeout)?;
                if status.starts_with("saved recorded/") {
                    break;
                }
                assert!(start.elapsed() < timeout, "{status}");
                thread::sleep(Duration::from_millis(10));
            }
            wr.media_action(Action::Rescan, timeout)?;
            assert_eq!(
                wr.media_action(take, timeout).expect_err("stale ID").kind(),
                io::ErrorKind::NotFound
            );
            let (fresh, _) = wr
                .library_entry(TrackId::FIRST, timeout)?
                .ok_or(io::ErrorKind::NotFound)?;
            let (recording, saved) = wr
                .library_entry(fresh.next().ok_or(io::ErrorKind::NotFound)?, timeout)?
                .ok_or(io::ErrorKind::NotFound)?;
            assert!(saved.starts_with("recorded/take-") && saved.ends_with(".wav"));
            wr.media_action(Action::Record, timeout)?;
            wr.send(wavegraph_remote::MidiCommand::Stop)?;
            assert!(
                wr.media_action(Action::Status, timeout)?
                    .starts_with("recording recorded/")
            );
            wr.play_media(fresh, node, timeout)?;
            let start = Instant::now();
            while wr
                .media_action(Action::Status, timeout)?
                .starts_with("playing")
            {
                assert!(start.elapsed() < timeout);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                wr.media_action(Action::Finish, timeout)?
                    .starts_with("saved recorded/")
            );
            let song = graph.node("song").ok_or(io::ErrorKind::NotFound)?.id;
            wr.play_media(recording, song, timeout)?;
            Ok(())
        });
        tokio::try_join!(rpc.serve_unix_fd(server.into()), async {
            drive.await.map_err(io::Error::other)?
        })?;
        Ok(())
    };
    session
        .run_input_until(Return(Instant::now()), control)
        .await?;
    assert_eq!(
        *sent.lock().map_err(|_| io::ErrorKind::BrokenPipe)?,
        [[0x90, 43, 1], [0x90, 55, 127], [0x80, 43, 0], [0x80, 55, 0]].repeat(2)
    );
    assert_eq!(fs::read(midi.path().join("slide.MID"))?, bytes);
    let files = fs::read_dir(recorded.path())?.collect::<io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 2);
    for entry in files {
        let data = fs::read(entry.path())?;
        let payload = &data[44..];
        assert!(!payload.is_empty());
        assert_eq!(
            &data[40..44],
            &u32::try_from(payload.len())
                .map_err(io::Error::other)?
                .to_le_bytes()
        );
        assert!(
            payload
                .chunks(6)
                .all(|v| v == [0x56, 0x34, 0x12, 0xfe, 0xff, 0xff])
        );
    }
    Ok(())
}

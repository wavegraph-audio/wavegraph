//! Drive the host one block at a time through real length-prefixed Remote v2 sockets.
#![cfg(all(unix, feature = "phrases"))]

use core::time::Duration;
use std::{io, os::unix::net::UnixStream};
use tokio::task::{self, JoinHandle};
use wavegraph::{
    Beat, BeatDuration, MidiMessage, Note, OutputMode, Phrase, PhraseEvent, Session, Timed, compile,
};
use wavegraph_303::Parameter;
use wavegraph_core::parameter::Descriptor;
use wavegraph_remote::{
    Client, Transport, UnixTransport,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{
        self, Error, Target,
        live::{self, Chunk, Reply, Request, When},
    },
};

const TIMEOUT: Duration = Duration::from_secs(3);
type Server = JoinHandle<io::Result<()>>;

fn session() -> io::Result<Session> {
    // The two synths share a MIDI channel. A launch must reach just one.
    let patch = compile(
        "node bass tb303 instance=tb303.1 ch=1
node twin tb303 instance=tb303.2 ch=1
output left bass.out
output right twin.out",
    )?;
    Session::new(patch, 120, OutputMode::Headless)
}

fn connect(session: &Session) -> io::Result<(Client<UnixTransport>, Server)> {
    let (peer, stream) = UnixStream::pair()?;
    let rpc = session.control().rpc()?;
    let server = task::spawn(async move { rpc.serve_unix_fd(stream.into()).await });
    Ok((Client::new(UnixTransport::from(peer)), server))
}

fn bass(session: &Session) -> io::Result<Target> {
    let graph = session.control().graph();
    graph.target(graph.resolve("tb303.1").expect("fixture bass"))
}

#[tokio::test]
async fn uploaded_automation_and_bar_replacement_match_local_pcm() -> io::Result<()> {
    let mut remote = session()?;
    let (mut client, server) = connect(&remote)?;
    task::spawn_blocking(move || -> io::Result<()> {
        let mut local = session()?;
        let target = bass(&remote)?;
        assert_eq!(client.hello(TIMEOUT)?, v2::ALL_OPERATIONS);
        assert_eq!(
            client
                .loop_status(target, TIMEOUT)
                .expect_err("no accepted audio")
                .kind(),
            io::ErrorKind::WouldBlock
        );
        remote.render_block()?;
        local.render_block()?;
        let graph = client.graph(TIMEOUT)?;
        assert_eq!(target, graph.target(graph.resolve("bass").expect("alias"))?);

        // These six events span multiple packets. The native cutoff and
        // triplet slide share a frame with the old pitch's release.
        let third = BeatDuration::new(1, 3).expect("triplet");
        let phrase = Phrase::new(BeatDuration::whole(1))
            .control(Beat::ZERO, 71, 110)
            .and_then(|p| p.accent(Beat::ZERO, 36, third))
            .and_then(|p| p.set(Beat::from(third), Parameter::Cutoff.descriptor(), 721.5))
            .and_then(|p| {
                p.slide(
                    Beat::from(third),
                    Note {
                        number: 43,
                        velocity: 91,
                    },
                    third,
                )
            })
            .expect("valid bass phrase");
        let first = client.launch_loop(target, &phrase, When::Now, TIMEOUT)?;
        local.control().launch_loop("tb303.1", &phrase, When::Now)?;
        assert_eq!(client.loop_status(target, TIMEOUT)?.active, None);
        let (audio, _) = remote.render_block()?;
        assert_eq!(audio, local.render_block()?.0);
        assert!(audio.iter().any(|frame| frame[0] != 0));
        assert!(audio.iter().all(|frame| frame[1] == 0));
        assert_eq!(client.loop_status(target, TIMEOUT)?.active, Some(first));

        let variation = phrase.transpose(7).expect("within MIDI range");
        let next = client.launch_loop(target, &variation, When::Bar, TIMEOUT)?;
        assert_ne!(first, next);
        local.control().launch_loop("bass", &variation, When::Bar)?;
        // At 120 BPM a bar is 88,200 frames. The downbeat lands at
        // offset 8 in block 689. Compare both sides of that edit.
        for block in 2..=690 {
            assert_eq!(
                remote.render_block()?.0,
                local.render_block()?.0,
                "block {block}"
            );
            if block == 688 {
                let status = client.loop_status(target, TIMEOUT)?;
                assert_eq!(status.active, Some(first));
                assert_eq!(status.pending, Some((When::Bar, Some(next))));
            }
        }
        assert_eq!(client.loop_status(target, TIMEOUT)?.active, Some(next));
        client.stop_loop(target, When::Beat, TIMEOUT)?;
        remote.render_block()?;
        assert_eq!(
            client.loop_status(target, TIMEOUT)?.pending,
            Some((When::Beat, None))
        );
        client.cancel_loop(target, TIMEOUT)?;
        remote.render_block()?;
        let status = client.loop_status(target, TIMEOUT)?;
        assert_eq!(status.pending, None);
        assert_eq!(status.active, Some(next));
        client.stop_loop(target, When::Now, TIMEOUT)?;
        remote.render_block()?;
        assert_eq!(client.loop_status(target, TIMEOUT)?.active, None);
        Ok(())
    })
    .await
    .map_err(io::Error::other)??;
    server.await.map_err(io::Error::other)?
}

fn exchange(socket: &mut UnixTransport, id: u32, query: Request) -> io::Result<Reply> {
    let mut frame = [0; MAX_FRAME];
    let n = live::encode_request(id, query, &mut frame).map_err(io::Error::other)?;
    socket.send(&frame[..n])?;
    let (reply_id, reply) = live::decode_reply(&socket.receive(TIMEOUT)?, &mut [0; MAX_PAYLOAD])
        .map_err(io::Error::other)?;
    assert_eq!(reply_id, id);
    Ok(reply)
}

#[tokio::test]
async fn disconnected_or_invalid_replacements_leave_the_current_loop_playing() -> io::Result<()> {
    let mut host = session()?;
    let (mut player, first_server) = connect(&host)?;
    let (mut other, second_server) = connect(&host)?;
    task::spawn_blocking(move || -> io::Result<()> {
        host.render_block()?;
        let target = bass(&host)?;
        let length = BeatDuration::whole(1);
        let riff = Phrase::new(length)
            .accent(Beat::ZERO, 36, length)
            .expect("one note");
        let current = player.launch_loop(target, &riff, When::Now, TIMEOUT)?;
        host.render_block()?;
        assert_eq!(other.loop_status(target, TIMEOUT)?.active, Some(current));
        player.stop_loop(target, When::Bar, TIMEOUT)?;
        host.render_block()?;

        let stale = Target {
            generation: target.generation.wrapping_add(1),
            ..target
        };
        assert_eq!(
            player
                .launch_loop(stale, &riff, When::Now, TIMEOUT)
                .expect_err("stale target")
                .kind(),
            io::ErrorKind::NotFound
        );
        let foreign = Descriptor {
            max: 20_000.0,
            ..*Parameter::Cutoff.descriptor()
        };
        let invalid = Phrase::new(length)
            .set(Beat::ZERO, &foreign, 15_000.0)
            .expect("valid for foreign synth");
        assert_eq!(
            player
                .launch_loop(target, &invalid, When::Now, TIMEOUT)
                .expect_err("invalid on this 303")
                .kind(),
            io::ErrorKind::InvalidInput
        );

        // Every event is present, but the first stream has yet to commit
        // the replacement. Its upload ID has no meaning on another stream.
        let mut a = player.into_transport();
        let mut b = other.into_transport();
        let begin = Request::Begin {
            target,
            when: When::Now,
            length,
            count: 2,
        };
        assert_eq!(exchange(&mut a, 1, begin)?, Reply::Queued);
        let on = Timed::new(
            Beat::ZERO,
            PhraseEvent::Midi(MidiMessage::On(Note {
                number: 48,
                velocity: 90,
            })),
        );
        let off = Timed::new(Beat::from(length), PhraseEvent::Midi(MidiMessage::Off(48)));
        let chunk = Request::Chunk {
            upload: 1,
            offset: 0,
            events: Chunk::new(&[on, off]).expect("two events"),
        };
        assert_eq!(exchange(&mut a, 2, chunk)?, Reply::Queued);
        assert_eq!(
            exchange(&mut b, 3, Request::Commit { upload: 1 })?,
            Reply::Error(Error::Invalid)
        );
        drop(a);
        host.render_block()?;
        let status = Client::new(b).loop_status(target, TIMEOUT)?;
        assert_eq!(status.active, Some(current));
        assert_eq!(status.pending, Some((When::Bar, None)));
        Ok(())
    })
    .await
    .map_err(io::Error::other)??;
    first_server.await.map_err(io::Error::other)??;
    second_server.await.map_err(io::Error::other)?
}

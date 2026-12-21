//! Publish the host's immutable graph and its most recently accepted controls.
use crate::{Control, Graph, editor::Command, host::Applied};
use core::time::Duration;
use tokio::{sync::watch, time};
use wavegraph_instrument::{InstrumentDefinition, Message, Setting};
use wavegraph_remote::{
    PortKind, discovery,
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{self, ALL_OPERATIONS, Error, Reply, Request, Target},
};

pub(super) fn response(
    control: &Control,
    bytes: &[u8],
    request: u32,
    response: &mut Vec<u8>,
    pending: &mut Option<Pending>,
) -> std::io::Result<()> {
    let mut writer = Response { request, response };
    let result = v2::decode_request(bytes, &mut [0; MAX_PAYLOAD])
        .map_err(|_| {
            // When enabled, live requests are handled before discovery.
            if v2::is_live_request(bytes) {
                Error::Unsupported
            } else {
                Error::Invalid
            }
        })
        .and_then(|(_, query)| writer.answer(control, query, pending));
    if let Err(error) = result {
        // Discard partial descriptions if a definition exceeds a record limit.
        writer.response.clear();
        writer
            .append(Reply::Error(error))
            .map_err(|_| super::invalid("invalid discovery error record"))?;
    }
    Ok(())
}

// One outstanding wait per stream. The session's bindings are immutable.
// Closing the stream drops the receiver without touching the DSP worker.
pub(super) struct Pending {
    request: u32,
    query: Request,
    accepted: watch::Receiver<Applied>,
    deadline: time::Instant,
}

impl Pending {
    pub(super) async fn reply(&mut self, response: &mut Vec<u8>) -> std::io::Result<()> {
        let mut timer = core::pin::pin!(time::sleep_until(self.deadline));
        let mut expired = time::Instant::now() >= self.deadline;
        let message = loop {
            // Mark exactly the block we inspected as seen. Never retain a
            // read guard while waiting for publication or writing a reply.
            match observe(&self.accepted.borrow_and_update(), self.query, expired) {
                Ok(Some(reply)) => break reply,
                Err(error) => break Reply::Error(error),
                Ok(None) => {}
            }
            tokio::select! {
                biased;
                () = &mut timer => expired = true,
                change = self.accepted.changed() => {
                    if change.is_err() {
                        break Reply::Error(Error::NotReady);
                    }
                }
            }
        };
        response.clear();
        Response {
            request: self.request,
            response,
        }
        .append(message)
        .map_err(|_| super::invalid("invalid watch reply"))
    }
}

fn observe(
    applied: &Applied,
    query: Request,
    expired: bool,
) -> Result<Option<Reply<'static>>, Error> {
    let (Request::Get(target, id) | Request::Watch(target, id, _) | Request::Wait(target, id, _)) =
        query
    else {
        return Err(Error::Invalid);
    };
    let frame = applied.frame.ok_or(Error::NotReady)?;
    let state = applied
        .controls
        .iter()
        .find(|(n, _)| *n == target.node)
        .and_then(|(_, sound)| sound.state(id))
        .ok_or(Error::Unsupported)?;
    Ok(discovery::observe(query, frame, state, expired))
}

pub(super) fn validate(graph: &Graph) -> std::io::Result<()> {
    Response {
        request: 0,
        response: &mut Vec::new(),
    }
    .graph(graph)
    .map_err(|_| super::invalid("graph exceeds remote v2 limits"))
}

// A bound Session owns both the immutable object table and its queue.
// Rebinding creates a fresh pair. A slot cannot be reassigned between
// this check and the renderer consuming the native edit.
pub(super) fn resolve(
    control: &Control,
    target: Target,
) -> Result<&'static InstrumentDefinition, Error> {
    let graph = control.graph();
    let node = graph
        .nodes
        .get(usize::from(target.node))
        .filter(|node| {
            target.session == graph.session
                && target.revision == graph.revision
                && target.node == node.id
                && target.generation == node.generation
        })
        .ok_or(Error::Stale)?;
    let index = node.definition.ok_or(Error::Unsupported)?;
    control
        .catalog
        .definitions()
        .get(usize::from(index))
        .copied()
        .filter(|d| d.kind == node.kind)
        .ok_or(Error::Unsupported)
}

struct Response<'a> {
    request: u32,
    response: &'a mut Vec<u8>,
}

impl Response<'_> {
    fn append(&mut self, message: Reply<'_>) -> Result<(), Error> {
        let mut frame = [0; MAX_FRAME];
        let n = v2::encode_reply(self.request, message, &mut frame).map_err(|_| Error::Invalid)?;
        super::append_frame(self.response, &frame[..n]).map_err(|_| Error::Invalid)
    }

    fn answer(
        &mut self,
        control: &Control,
        query: Request,
        pending: &mut Option<Pending>,
    ) -> Result<(), Error> {
        let ready = control.accepted.borrow().frame.is_some();
        if query == Request::Graph {
            tracing::info!(request = self.request, ready, "received graph query");
        }
        match query {
            Request::Hello => self.append(Reply::Hello {
                operations: ALL_OPERATIONS,
            }),
            _ if !ready => Err(Error::NotReady),
            Request::Graph => self.graph(control.graph()),
            Request::Describe(target) | Request::Explain(target, ..) => {
                let descriptors = resolve(control, target)?.descriptors;
                for index in 0.. {
                    let record = discovery::record(query, descriptors, ALL_OPERATIONS, index);
                    self.append(record)?;
                    if matches!(record, Reply::End | Reply::Error(_)) {
                        break;
                    }
                }
                Ok(())
            }
            Request::Get(target, ..) | Request::Watch(target, ..) | Request::Wait(target, ..) => {
                discovery::validate_parameter(query, resolve(control, target)?.descriptors)?;
                if let Request::Wait(_, _, cursor) = query {
                    if pending.is_some() {
                        return Err(Error::Busy);
                    }
                    *pending = Some(Pending {
                        request: self.request,
                        query,
                        accepted: control.accepted.clone(),
                        deadline: time::Instant::now()
                            .checked_add(Duration::from_millis(cursor.wait_ms.into()))
                            .ok_or(Error::Invalid)?,
                    });
                    return Ok(());
                }
                self.append(
                    observe(&control.accepted.borrow(), query, true)?.ok_or(Error::Invalid)?,
                )
            }
            Request::Set(target, id, value) => {
                let definition = resolve(control, target)?;
                discovery::validate_parameter(query, definition.descriptors)?;
                let setting = Setting { id, value };
                if !(definition.accepts)(setting) {
                    return Err(Error::Invalid);
                }
                control
                    .enqueue(Command::Instrument(target.node, Message::Set(setting)))
                    .map_err(|e| match e.kind() {
                        std::io::ErrorKind::WouldBlock => Error::Busy,
                        _ => Error::NotReady,
                    })?;
                self.append(Reply::Queued)
            }
        }
    }

    fn graph(&mut self, graph: &Graph) -> Result<(), Error> {
        self.append(Reply::Begin {
            session: graph.session,
            revision: graph.revision,
            first_frame: graph.first_frame,
            nodes: graph.nodes.len().try_into().map_err(|_| Error::Invalid)?,
            code_len: graph.program.len().try_into().map_err(|_| Error::Invalid)?,
            outputs: &graph.outputs,
        })?;
        for node in &graph.nodes {
            self.append(Reply::Node {
                id: node.id,
                generation: node.generation,
                channel: node.midi_channel.map(|c| c.index()),
                serial: node.instance.as_ref().map(|id| id.number()),
                track: node.track.map(|id| id.get()),
                definition: node.definition,
                inputs: node.inlets.len().try_into().map_err(|_| Error::Invalid)?,
                outputs: node.outlets.len().try_into().map_err(|_| Error::Invalid)?,
                kind: &node.kind,
            })?;
            self.append(Reply::Alias(&node.alias))?;
            for port in node.inlets.iter().chain(&node.outlets) {
                self.append(Reply::Port {
                    signal: port.kind == PortKind::Signal,
                    name: port.name.as_deref(),
                })?;
            }
        }
        let mut offset = 0u16;
        for bytes in graph.program.chunks(MAX_PAYLOAD - 2) {
            self.append(Reply::Code(offset, bytes))?;
            offset = offset
                .checked_add(u16::try_from(bytes.len()).map_err(|_| Error::Invalid)?)
                .ok_or(Error::Invalid)?;
        }
        self.append(Reply::End)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        ClipEvent, MidiCommand, MidiMessage, OutputMode, PatternBank, PatternClip, Session, Step,
    };
    use std::{io, os::unix::net::UnixStream};
    use wavegraph_core::parameter::ParameterOwner;
    use wavegraph_remote::{Client, UnixTransport};

    const TIMEOUT: Duration = Duration::from_secs(2);

    #[cfg(not(feature = "phrases"))]
    #[test]
    fn loop_status_reports_unsupported_without_phrases() -> io::Result<()> {
        let session = Session::new(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
        let control = session.control();
        let graph = control.graph();
        let bass = graph.target(graph.resolve("tb303.1").expect("bound fixture"))?;
        // Status and Describe both carry just the assignment. Substitute
        // the v2 Status tag without enabling the live codec for this build.
        let mut frame = [0; MAX_FRAME];
        let n =
            v2::encode_request(7, Request::Describe(bass), &mut frame).map_err(io::Error::other)?;
        frame[5] = 45;
        let mut reply = Vec::new();
        response(control, &frame[..n], 7, &mut reply, &mut None)?;
        assert_eq!(
            v2::decode_reply(&reply[1..], &mut [0; MAX_PAYLOAD]),
            Ok((7, Reply::Error(Error::Unsupported)))
        );
        Ok(())
    }

    // Pull the DSP exactly one submitted block at a time while the real
    // client exchanges length-prefixed SysEx with the bound RPC endpoint.
    async fn run(
        mut session: Session,
        exercise: impl FnOnce(&mut Session, &mut Client<UnixTransport>) -> io::Result<()>
        + Send
        + 'static,
    ) -> io::Result<()> {
        let (peer, stream) = UnixStream::pair()?;
        let rpc = session.control().rpc()?;
        let server = tokio::spawn(async move { rpc.serve_unix_fd(stream.into()).await });
        tokio::task::spawn_blocking(move || {
            let mut client = Client::new(UnixTransport::from(peer));
            assert_eq!(client.hello(TIMEOUT)?, ALL_OPERATIONS);
            assert_eq!(
                client
                    .graph(TIMEOUT)
                    .expect_err("audio not submitted")
                    .kind(),
                io::ErrorKind::WouldBlock
            );
            session.render_block()?;
            exercise(&mut session, &mut client)
        })
        .await
        .map_err(io::Error::other)??;
        server.await.map_err(io::Error::other)?
    }

    #[tokio::test]
    async fn wait_follows_applied_changes_and_keeps_the_stream_live() -> io::Result<()> {
        use std::io::Write as _;
        use wavegraph_remote::Transport as _;

        let mut session =
            Session::new(crate::compile(crate::RACK_3389)?, 122, OutputMode::Headless)?;
        let (mut peer, stream) = UnixStream::pair()?;
        let rpc = session.control().rpc()?;
        let server = tokio::spawn(async move { rpc.serve_unix_fd(stream.into()).await });
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            session.render_block()?;
            let graph = session.control().graph();
            let bass = graph.target(graph.resolve("tb303.1").expect("bound fixture"))?;
            let mut client = Client::new(UnixTransport::from(peer.try_clone()?));
            let initial = client.get(bass, 74, TIMEOUT)?;
            let mut transport = client.into_transport();
            let mut cursor = v2::Watch {
                state: initial.state,
                wait_ms: v2::MAX_WAIT_MS,
            };
            let mut frame = [0; MAX_FRAME];
            let mut scratch = [0; MAX_PAYLOAD];
            let query = Request::Wait(bass, 74, cursor);
            let n = v2::encode_request(1, query, &mut frame).map_err(io::Error::other)?;
            transport.send(&frame[..n])?;
            session.render_block()?;

            // Queue a CC, then use a second wait as a barrier. A later
            // unchanged block and the unsubmitted edit must both stay quiet.
            transport.send(&[0xb0, 74, 127])?;
            let n = v2::encode_request(2, query, &mut frame).map_err(io::Error::other)?;
            transport.send(&frame[..n])?;
            assert_eq!(
                v2::decode_reply(&transport.receive(TIMEOUT)?, &mut scratch),
                Ok((2, Reply::Error(Error::Busy)))
            );
            session.render_block()?;
            let (request, reply) = v2::decode_reply(&transport.receive(TIMEOUT)?, &mut scratch)
                .map_err(io::Error::other)?;
            assert_eq!(request, 1);
            let Reply::Value { frame: next, state } = reply else {
                return Err(io::Error::other("expected updated cutoff"));
            };
            assert!(next > initial.frame);
            assert_eq!(state.effective, 8000.);

            // Leave the next packet incomplete. The wait must still expire
            // even with the manual audio clock stopped.
            cursor = v2::Watch { state, wait_ms: 20 };
            let n = v2::encode_request(3, Request::Wait(bass, 74, cursor), &mut frame)
                .map_err(io::Error::other)?;
            let started = time::Instant::now();
            transport.send(&frame[..n])?;
            let n = v2::encode_request(4, Request::Hello, &mut frame).map_err(io::Error::other)?;
            peer.write_all(&[u8::try_from(n).map_err(io::Error::other)?, frame[0]])?;
            assert_eq!(
                v2::decode_reply(&transport.receive(TIMEOUT)?, &mut scratch),
                Ok((3, Reply::Unchanged))
            );
            assert!(started.elapsed() >= Duration::from_millis(20));
            peer.write_all(&frame[1..n])?;
            assert_eq!(
                v2::decode_reply(&transport.receive(TIMEOUT)?, &mut scratch),
                Ok((
                    4,
                    Reply::Hello {
                        operations: ALL_OPERATIONS
                    }
                ))
            );
            Ok(())
        })
        .await
        .map_err(io::Error::other)??;
        server.await.map_err(io::Error::other)?
    }

    #[tokio::test]
    async fn instance_edit_is_applied_at_submission_and_never_broadcast() -> io::Result<()> {
        let patch = crate::compile(
            "patch Rack
node acid tb303 instance=tb303.9 ch=1 cutoff=315
outlet bus acid.out
end
node rack Rack
node tb303_9 tb303 instance=tb303.2 ch=1 cutoff=707
output left rack.bus
output right tb303_9.out",
        )?;
        run(
            Session::new(patch, 122, OutputMode::Headless)?,
            |session, client| {
                // A v1 alias cannot describe rack.acid. The connection remains usable.
                assert_eq!(
                    client.graph_v1(TIMEOUT).expect_err("scoped alias").kind(),
                    io::ErrorKind::Unsupported
                );
                let graph = client.graph(TIMEOUT)?;
                assert_eq!(&graph, session.control().graph());
                let acid = graph.resolve("tb303.9").expect("bound fixture");
                assert_eq!(acid.scoped_alias(), ("rack", "acid"));
                assert_eq!(acid.track, None);
                let other = graph.resolve("tb303_9").expect("bound fixture");
                assert_eq!(acid.definition, other.definition);
                let target = graph.target(acid)?;
                let second = graph.target(other)?;
                let params = client.describe(target, TIMEOUT)?;
                assert_eq!(client.describe(second, TIMEOUT)?, params);
                let cutoff = params.iter().find(|p| p.key == "cutoff").expect("cutoff");
                assert_eq!(cutoff.unit, "Hz");
                let id = cutoff.id;
                let mut sub = client.subscribe(target, id, TIMEOUT)?;
                assert_eq!(sub.current.state.effective, 315.);
                for stale in [
                    Target {
                        session: target.session.wrapping_add(1),
                        ..target
                    },
                    Target {
                        revision: target.revision.wrapping_add(1),
                        ..target
                    },
                    Target {
                        generation: target.generation.wrapping_add(1),
                        ..target
                    },
                    Target {
                        node: 254,
                        ..target
                    },
                ] {
                    assert_eq!(
                        client
                            .set(stale, id, 400., TIMEOUT)
                            .expect_err("stale target")
                            .kind(),
                        io::ErrorKind::NotFound
                    );
                }
                assert_eq!(
                    client
                        .set(target, id, 8001., TIMEOUT)
                        .expect_err("outside native domain")
                        .kind(),
                    io::ErrorKind::InvalidInput
                );
                client.set(target, id, 315.125, TIMEOUT)?;
                assert_eq!(client.poll(&mut sub, TIMEOUT)?, None);
                assert_eq!(client.get(target, id, TIMEOUT)?, sub.current);
                session.render_block()?;
                let changed = client.poll(&mut sub, TIMEOUT)?.expect("applied change");
                assert_eq!(changed.frame, wavegraph_audio::FRAMES as u64);
                assert_eq!(changed.state.effective, 315.125);
                assert_eq!(client.get(second, id, TIMEOUT)?.state.effective, 707.);

                session.control().send(MidiCommand::ControlChange {
                    channel: acid.midi_channel.expect("channel 1"),
                    controller: 74,
                    value: 127,
                })?;
                session.render_block()?;
                assert_eq!(
                    client
                        .poll(&mut sub, TIMEOUT)?
                        .expect("applied change")
                        .state
                        .effective,
                    8000.
                );
                assert_eq!(client.get(second, id, TIMEOUT)?.state.effective, 8000.);
                Ok(())
            },
        )
        .await
    }

    #[tokio::test]
    async fn a_registered_instrument_supplies_its_own_remote_controls() -> io::Result<()> {
        const WAVETABLE: &[&InstrumentDefinition] = &[&wavegraph_wavetable::INSTRUMENT];
        let catalog = crate::InstrumentCatalog::new(WAVETABLE)?;
        let patch = catalog.compile(
            "node keys wavetable instance=wavetable.7 time=100
output left keys.out
output right keys.out",
        )?;
        let (session, _editor) = Session::with_catalog(
            catalog,
            patch,
            122,
            OutputMode::Headless,
            Vec::new(),
            Vec::new(),
        )?;
        run(session, |session, client| {
            let graph = client.graph(TIMEOUT)?;
            let target = graph.target(graph.resolve("wavetable.7").expect("wavetable"))?;
            let parameters = client.describe(target, TIMEOUT)?;
            let time = parameters.iter().find(|p| p.key == "time").expect("time");
            assert_eq!(time.unit, "ms");
            assert_eq!(client.get(target, time.id, TIMEOUT)?.state.base, 100.);
            assert!(client.set(target, time.id, 10.5, TIMEOUT).is_err());
            client.set(target, time.id, 127., TIMEOUT)?;
            session.render_block()?;
            assert_eq!(client.get(target, time.id, TIMEOUT)?.state.effective, 127.);
            Ok(())
        })
        .await
    }

    #[tokio::test]
    async fn observation_leaves_clip_ownership_and_linked_decays_untouched() -> io::Result<()> {
        let bank = PatternBank {
            alias: "acid".into(),
            clips: vec![PatternClip {
                steps: vec![Step::new(); 16],
                slide: vec![false; 16],
                events: vec![
                    ClipEvent {
                        tick: 0,
                        message: MidiMessage::Control(74, 127),
                    },
                    ClipEvent {
                        tick: 1,
                        message: MidiMessage::Control(74, 0),
                    },
                ],
            }],
        };
        let (session, editor) = Session::with_pattern_banks(
            crate::compile(crate::RACK_3389)?,
            122,
            OutputMode::Headless,
            vec![bank],
        )?;
        editor.toggle_transport()?;
        run(session, |session, client| {
            let graph = client.graph(TIMEOUT)?;
            let bass = graph.target(graph.resolve("tb303.1").expect("bound fixture"))?;
            let kit = graph.target(graph.resolve("tr909.1").expect("bound fixture"))?;
            assert!(
                graph
                    .connections()?
                    .iter()
                    .any(|c| c.to_string() == "tr909.1.kick -> strip1.key")
            );
            let mut sub = client.subscribe(bass, 74, TIMEOUT)?;
            assert_eq!(sub.current.state.owner, ParameterOwner::Clip);
            assert_eq!(sub.current.state.base, 315.);
            assert_eq!(sub.current.state.effective, 8000.);
            let before = client.get(kit, 17, TIMEOUT)?.state;
            assert_eq!(
                client.explain(kit, 75, 64, TIMEOUT)?,
                [(17, 50.), (18, 50.), (19, 50.)]
            );
            for _ in 0..32 {
                session.render_block()?;
                if let Some(next) = client.poll(&mut sub, TIMEOUT)? {
                    assert_eq!(next.state.owner, ParameterOwner::Clip);
                    assert_eq!(next.state.effective, 62.);
                    assert_eq!(client.get(kit, 17, TIMEOUT)?.state, before);
                    return Ok(());
                }
            }
            Err(io::Error::other(
                "next automation event did not reach output",
            ))
        })
        .await
    }
}

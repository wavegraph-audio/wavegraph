//! Serve the same MIDI and graph-discovery messages as the FM-1 over a byte stream.

mod discovery;
#[cfg(all(unix, feature = "hardware"))]
mod hardware;
#[cfg(all(unix, feature = "hardware"))]
pub use hardware::midi_outputs;
#[cfg(feature = "phrases")]
mod live;
#[cfg(feature = "media-player")]
mod media;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::UnixServer;

use crate::{Control, editor::Command};
use std::io;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    net::TcpListener,
    task::JoinSet,
};
use wavegraph_remote::{
    Graph, MidiCommand, Port, PortKind,
    protocol::{self, ErrorCode, MAX_FRAME, MAX_PAYLOAD, Message, NodeRef, SnapshotMeta},
    v2,
};

/// A remote control endpoint for a running engine. Clones share the same graph and MIDI queue.
///
/// Obtain an endpoint with [`Control::rpc`]. Use [`Self::serve`] for a connected
/// Tokio stream, including an in-process [duplex stream][duplex],
/// or [`Self::serve_tcp`] for a listener. The embedding application chooses
/// which clients can connect. Each stream carries the same length-prefixed
/// MIDI and [graph discovery protocol][protocol]. Remote
/// shutdown is opt-in through [`Self::with_shutdown`].
///
/// [duplex]: https://docs.rs/tokio/latest/tokio/io/fn.duplex.html
/// [protocol]: https://docs.rs/wavegraph-remote/latest/wavegraph_remote/protocol/
#[cfg_attr(
    unix,
    doc = "\nOn Unix, [`UnixServer`] accepts connections by path and [`Self::serve_unix_fd`] takes an already connected socket."
)]
#[derive(Clone, Debug)]
pub struct Rpc {
    control: Control,
    shutdown: bool,
    #[cfg(feature = "media-player")]
    media: Option<alloc::sync::Arc<media::Export>>,
}

impl Rpc {
    pub(crate) fn new(control: Control) -> io::Result<Self> {
        control.graph().connections()?;
        // Report unsupported frame sizes and aliases before accepting clients.
        discovery::validate(control.graph())?;
        Ok(Self {
            control,
            shutdown: false,
            #[cfg(feature = "media-player")]
            media: None,
        })
    }

    /// Permit a client served by this endpoint to shut down the entire engine.
    /// Use this on a control stream owned by the embedding application.
    #[must_use]
    pub fn with_shutdown(mut self) -> Self {
        self.shutdown = true;
        self
    }

    /// Let clients enumerate this read-only catalog, inspect its tags and select
    /// recordings for playback on the target. Clones share its snapshot IDs.
    #[cfg(feature = "media-player")]
    #[must_use]
    pub fn with_media_library(
        mut self,
        library: alloc::sync::Arc<wavegraph_media::SongLibrary>,
    ) -> Self {
        self.media = Some(alloc::sync::Arc::new(media::Export::new(library)));
        self
    }

    /// Serve one connected stream until EOF or engine shutdown.
    ///
    /// Each MIDI message (including graph discovery SysEx) has a one-byte length prefix.
    /// Enable Tokio's time driver for parameter waits. One wait may be
    /// outstanding per connection. MIDI and other queries continue on that
    /// stream. Match replies by their request IDs.
    ///
    /// With `phrases`, Remote v2 clients can submit loops to individual
    /// instrument instances. Each stream owns one bounded upload. Closing
    /// the stream discards its unfinished upload and leaves launched loops
    /// playing. Without `phrases`, live commands report `Unsupported`.
    ///
    /// When enabled by [`Self::with_shutdown`], a shutdown request stops the whole session.
    /// Dropping this future ends this connection. The engine and other clients keep running.
    ///
    /// # Errors
    /// Reports malformed framing, I/O failures, or a closed MIDI queue during a send.
    #[tracing::instrument(name = "client", skip_all, fields(id = tokio::task::try_id().map(tracing::field::display)))]
    pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: S) -> io::Result<()> {
        tokio::select! {
            () = self.control.commands.closed() => Ok(()),
            result = connection(stream, self) => result,
        }
    }

    /// Serve clients on a caller-bound TCP listener, up to 32 concurrently.
    ///
    /// Returns when the engine stops. Dropping the future closes the listener and its clients.
    /// The protocol carries no authentication. Bind to a loopback address for local control.
    ///
    /// # Example
    ///
    /// Supply a bound listener and a shutdown future from the application.
    /// [`Session::run_until`](crate::Session::run_until) drives audio while the
    /// listener serves clients.
    ///
    /// ```
    /// use std::{future::Future, io};
    /// use tokio::net::TcpListener;
    /// use wavegraph::{OutputMode, RACK_3389, Session, compile};
    ///
    /// async fn play_on_tcp(
    ///     listener: TcpListener,
    ///     shutdown: impl Future<Output = io::Result<()>>,
    /// ) -> io::Result<()> {
    ///     let session = Session::new(compile(RACK_3389)?, 122, OutputMode::Device)?;
    ///     let rpc = session.control().rpc()?;
    ///     session.run_until(async {
    ///         tokio::select! {
    ///             result = rpc.serve_tcp(listener) => result,
    ///             result = shutdown => result,
    ///         }
    ///     }).await
    /// }
    /// ```
    ///
    /// # Errors
    /// Reports accept errors and client task panics. A client I/O error ends only its session.
    pub async fn serve_tcp(&self, listener: TcpListener) -> io::Result<()> {
        self.listen(|| listener.accept()).await
    }

    async fn listen<S, A, F>(&self, accept: impl Fn() -> F) -> io::Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        F: Future<Output = io::Result<(S, A)>>,
    {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                () = self.control.commands.closed() => return Ok(()),
                result = accept(), if clients.len() < 32 => {
                    let (stream, _) = result?;
                    let rpc = self.clone();
                    clients.spawn(async move { rpc.serve(stream).await });
                }
                Some(result) = clients.join_next_with_id(), if !clients.is_empty() => {
                    if let (client, Err(error)) = result.map_err(io::Error::other)? {
                        tracing::warn!(%client, %error, "client connection failed");
                    }
                }
            }
        }
    }
}

async fn connection<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, rpc: &Rpc) -> io::Result<()> {
    let control = &rpc.control;
    let mut frame = [0; MAX_FRAME];
    let mut response = Vec::new();
    let mut pending = None;
    #[cfg(feature = "phrases")]
    let mut upload = v2::live::Upload::default();
    #[cfg(feature = "media-player")]
    let mut cover = None;
    loop {
        let mut prefix = [0];
        if !read(&mut stream, &mut prefix, &mut pending, &mut response).await? {
            return Ok(());
        }
        let bytes = frame
            .get_mut(..usize::from(prefix[0]))
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(|| invalid("invalid MIDI frame length"))?;
        if !read(&mut stream, bytes, &mut pending, &mut response).await? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(command) = MidiCommand::decode(bytes) {
            tracing::info!(?command, "received MIDI command");
            #[cfg(all(unix, feature = "hardware"))]
            if command == MidiCommand::Stop
                && let Some(export) = &rpc.media
            {
                export.stop().await;
            }
            control
                .commands
                .send(Command::Midi(command))
                .await
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        } else if rpc.shutdown && protocol::is_shutdown(bytes) {
            tracing::info!("received engine shutdown request");
            control.request_shutdown();
            return Ok(());
        } else if protocol::is_remote(bytes) {
            let request = protocol::request_id(bytes).map_err(io::Error::other)?;
            response.clear();
            match bytes {
                #[cfg(feature = "phrases")]
                query if v2::is_live_request(query) => {
                    live::response(control, query, request, &mut response, &mut upload)?;
                }
                query if v2::is_v2(query) => {
                    discovery::response(control, query, request, &mut response, &mut pending)?;
                }
                #[cfg(feature = "media-player")]
                query
                    if wavegraph_remote::media::is_media(query)
                        || wavegraph_remote::media::Action::is_request(query) =>
                {
                    media::response(rpc, query, request, &mut cover, &mut response).await?;
                }
                query => legacy_response(control, query, request, &mut response)?,
            }
            send_response(&mut stream, &response).await?;
        }
    }
}

// Read exactly one prefix or payload, retaining partial input across a
// simultaneous watch reply. A quiet client can still receive its timeout.
async fn read<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    mut bytes: &mut [u8],
    pending: &mut Option<discovery::Pending>,
    response: &mut Vec<u8>,
) -> io::Result<bool> {
    while !bytes.is_empty() {
        let n = if let Some(wait) = pending {
            tokio::select! {
                biased;
                result = wait.reply(response) => {
                    result?;
                    *pending = None;
                    send_response(stream, response).await?;
                    continue;
                }
                n = stream.read(bytes) => n?,
            }
        } else {
            stream.read(bytes).await?
        };
        if n == 0 {
            return Ok(false);
        }
        bytes = &mut bytes[n..];
    }
    Ok(true)
}

// Each record has its own length prefix. Flush the entire reply together,
// including when a pending wait completes between reads of a MIDI packet.
fn append_frame(response: &mut Vec<u8>, frame: &[u8]) -> io::Result<()> {
    response.push(u8::try_from(frame.len()).map_err(io::Error::other)?);
    response.extend_from_slice(frame);
    Ok(())
}

async fn send_response(stream: &mut (impl AsyncWrite + Unpin), response: &[u8]) -> io::Result<()> {
    if !response.is_empty() {
        stream.write_all(response).await?;
        stream.flush().await?;
    }
    Ok(())
}

fn append(response: &mut Vec<u8>, request: u32, message: Message<'_>) -> io::Result<()> {
    let mut frame = [0; MAX_FRAME];
    let size = protocol::encode(request, message, &mut frame).map_err(io::Error::other)?;
    append_frame(response, &frame[..size])
}

fn legacy_response(
    control: &Control,
    bytes: &[u8],
    request: u32,
    response: &mut Vec<u8>,
) -> io::Result<()> {
    let graph = control.graph();
    let supported = match protocol::snapshot_request(bytes) {
        Some((_, protocol::GraphRequest::Instances)) => true,
        // Original v1 decoders cannot read aliases containing underscores.
        Some((_, protocol::GraphRequest::Aliases)) => {
            graph.nodes.iter().all(|node| !node.alias.contains('_'))
        }
        _ => false,
    };
    if supported {
        let ready = control.accepted.borrow().frame.is_some();
        tracing::info!(request, ready, "received graph query");
        if !ready {
            return append(response, request, Message::Error(ErrorCode::NotReady));
        }
        if legacy_snapshot(graph, request, response).is_ok() {
            return Ok(());
        }
        // Discard partial snapshots when v1 cannot represent the graph.
        response.clear();
    }
    append(response, request, Message::Error(ErrorCode::Unsupported))
}

fn legacy_snapshot(graph: &Graph, request: u32, response: &mut Vec<u8>) -> io::Result<()> {
    if !(1..=4096).contains(&graph.program.len()) || graph.outputs.len() > 16 {
        return Err(invalid("graph exceeds remote v1 bytecode or output limits"));
    }
    let meta = SnapshotMeta {
        session: graph.session,
        revision: graph.revision,
        first_frame: graph.first_frame,
        nodes: u8::try_from(graph.nodes.len())
            .map_err(|_| invalid("graph exceeds 255 remote nodes"))?,
        code_len: u16::try_from(graph.program.len()).map_err(io::Error::other)?,
    };
    append(
        response,
        request,
        Message::Begin {
            meta,
            outputs: &graph.outputs,
        },
    )?;
    let ports = |kinds: &[Port]| {
        kinds
            .iter()
            .map(|port| u8::from(port.kind == PortKind::Message))
            .collect::<Vec<_>>()
    };
    for node in &graph.nodes {
        append(
            response,
            request,
            Message::Node(NodeRef {
                id: node.id,
                generation: node.generation,
                alias: &node.alias,
                kind: &node.kind,
                midi_channel: node.midi_channel.map(|channel| channel.index()),
                inlets: &ports(&node.inlets),
                outlets: &ports(&node.outlets),
            }),
        )?;
    }
    let mut offset = 0u16;
    for bytes in graph.program.chunks(MAX_PAYLOAD - 2) {
        append(response, request, Message::Code { offset, bytes })?;
        offset = offset.saturating_add(u16::try_from(bytes.len()).map_err(io::Error::other)?);
    }
    append(response, request, Message::End)
}

fn invalid(detail: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Applied;
    use alloc::sync::Arc;
    use core::time::Duration;
    use tokio::sync::{mpsc, watch};
    use wavegraph_remote::{Channel, Node};

    async fn read_reply(client: &mut tokio::io::DuplexStream) -> io::Result<Vec<u8>> {
        let mut reply = vec![0; usize::from(client.read_u8().await?)];
        client.read_exact(&mut reply).await?;
        Ok(reply)
    }

    fn graph() -> Graph {
        Graph {
            session: 9,
            revision: 1,
            first_frame: 128,
            nodes: vec![Node {
                id: 0,
                generation: 1,
                instance: None,
                track: None,
                definition: None,
                alias: "bass".into(),
                kind: "source".into(),
                midi_channel: Some(Channel::new(2).expect("channel 2")),
                inlets: vec![PortKind::Message.into()],
                outlets: vec![PortKind::Signal.into()],
            }],
            program: vec![wavegraph_core::bytecode::VERSION, 1, 0, 0, 1],
            outputs: vec![0, 0],
        }
    }

    fn endpoint() -> io::Result<(Rpc, mpsc::Receiver<Command>)> {
        let (commands, received) = mpsc::channel(2);
        let (_, accepted) = watch::channel(Applied::default());
        let control = Control {
            #[cfg(feature = "phrases")]
            submissions: Default::default(),
            graph: Arc::new(graph()),
            catalog: crate::BUILTINS,
            commands,
            accepted,
            shutdown: Arc::default(),
        };
        Ok((control.rpc()?, received))
    }

    #[tokio::test]
    async fn underscore_aliases_are_published_only_to_clients_that_requested_them() -> io::Result<()>
    {
        let mut graph = graph();
        graph.nodes[0].alias = "tb303_1".into();
        let mut expected = Vec::new();
        append(&mut expected, 1, Message::Error(ErrorCode::Unsupported))?;
        legacy_snapshot(&graph, 2, &mut expected)?;
        let (commands, _received) = mpsc::channel(2);
        let (_, accepted) = watch::channel(Applied {
            frame: Some(128),
            ..Applied::default()
        });
        let rpc = Control {
            #[cfg(feature = "phrases")]
            submissions: Default::default(),
            graph: Arc::new(graph),
            catalog: crate::BUILTINS,
            commands,
            accepted,
            shutdown: Arc::default(),
        }
        .rpc()?;
        let (mut client, server) = tokio::io::duplex(512);
        let client = async move {
            let mut query = Vec::new();
            append(&mut query, 1, Message::Query)?;
            client.write_all(&query).await?;
            let extension = protocol::query_instances(2);
            client
                .write_u8(u8::try_from(extension.len()).map_err(io::Error::other)?)
                .await?;
            client.write_all(&extension).await?;

            let mut replies = vec![0; expected.len()];
            client.read_exact(&mut replies).await?;
            assert_eq!(replies, expected);
            client.shutdown().await
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(rpc.serve(server), client)
        })
        .await??;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wr_queries_accepted_audio_and_sends_midi() -> io::Result<()> {
        use wavegraph_remote::{Client, UnixTransport};

        let graph = graph();
        let (client, server) = std::os::unix::net::UnixStream::pair()?;
        let (commands, mut received) = mpsc::channel(2);
        let (first_frame, accepted) = watch::channel(Applied::default());
        let rpc = Control {
            #[cfg(feature = "phrases")]
            submissions: Default::default(),
            graph: Arc::new(graph.clone()),
            catalog: crate::BUILTINS,
            commands,
            accepted,
            shutdown: Arc::default(),
        }
        .rpc()?;
        let running = tokio::spawn(async move { rpc.serve_unix_fd(server.into()).await });
        let note = MidiCommand::NoteOn {
            channel: Channel::new(2)?,
            note: 60,
            velocity: 90,
        };
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            let mut client = Client::new(UnixTransport::from(client));
            let timeout = Duration::from_secs(2);
            assert_eq!(
                client.graph(timeout).expect_err("unsubmitted audio").kind(),
                io::ErrorKind::WouldBlock
            );
            first_frame.send_modify(|state| state.frame = Some(128));
            assert_eq!(client.graph(timeout)?, graph);
            client.send(note)
        })
        .await
        .map_err(io::Error::other)??;
        running.await.map_err(io::Error::other)??;
        assert_eq!(received.recv().await, Some(Command::Midi(note)));
        Ok(())
    }

    #[tokio::test]
    async fn buffered_stream_flushes_reply_and_stops_mid_frame_with_engine() -> io::Result<()> {
        use wavegraph_remote::media::{self, Field, Record, TrackId};

        let (rpc, received) = endpoint()?;
        let (mut client, server) = tokio::io::duplex(MAX_FRAME);
        let session = rpc.serve(tokio::io::BufStream::new(server));
        let client = async move {
            let mut query = Vec::new();
            append(&mut query, 42, Message::Query)?;

            // Pipeline a catalog read on the same stream. The reply must
            // carry its own length and ID even when no library is exported.
            let read = Record::Read {
                track: TrackId::FIRST,
                field: Field::Filename,
                offset: 0,
            };
            let mut frame = [0; MAX_FRAME];
            let len = media::encode(43, read, &mut frame).map_err(io::Error::other)?;
            append_frame(&mut query, &frame[..len])?;
            client.write_all(&query).await?;

            let reply = read_reply(&mut client).await?;
            assert_eq!(
                protocol::decode(&reply, &mut [0; MAX_PAYLOAD]).map_err(io::Error::other)?,
                (42, Message::Error(ErrorCode::NotReady))
            );
            let reply = read_reply(&mut client).await?;
            #[cfg(feature = "media-player")]
            assert_eq!(
                media::decode(&reply, &mut [0; MAX_PAYLOAD]).map_err(io::Error::other)?,
                (43, Record::Error(media::Failure::Disabled))
            );
            #[cfg(not(feature = "media-player"))]
            assert_eq!(
                protocol::decode(&reply, &mut [0; MAX_PAYLOAD]).map_err(io::Error::other)?,
                (43, Message::Error(ErrorCode::Unsupported))
            );
            client.write_all(&[3, 0x90]).await?;
            drop(received);
            assert_eq!(client.read(&mut [0]).await?, 0);
            Ok(())
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(session, client)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn default_endpoint_rejects_shutdown_and_keeps_serving() -> io::Result<()> {
        let (rpc, mut received) = endpoint()?;
        let (mut client, server) = tokio::io::duplex(MAX_FRAME);
        let client = async {
            let request = protocol::shutdown(42);
            client
                .write_u8(u8::try_from(request.len()).map_err(io::Error::other)?)
                .await?;
            client.write_all(&request).await?;
            let reply = read_reply(&mut client).await?;
            assert_eq!(
                protocol::decode(&reply, &mut [0; MAX_PAYLOAD]).map_err(io::Error::other)?,
                (42, Message::Error(ErrorCode::Unsupported))
            );
            client.write_all(&[1, 0xfc]).await?;
            assert_eq!(
                received.recv().await,
                Some(Command::Midi(MidiCommand::Stop))
            );
            client.shutdown().await
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::try_join!(rpc.serve(server), client)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn tcp_accepts_midi_while_another_client_is_idle() -> io::Result<()> {
        let (rpc, mut received) = endpoint()?;
        let listener = TcpListener::bind((core::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let running = tokio::spawn(async move { rpc.serve_tcp(listener).await });
        let _idle = tokio::net::TcpStream::connect(addr).await?;
        let mut second = tokio::net::TcpStream::connect(addr).await?;
        second.write_all(&[1, 0xfc]).await?;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received.recv()).await?,
            Some(Command::Midi(MidiCommand::Stop))
        );
        drop(received);
        tokio::time::timeout(Duration::from_secs(2), running)
            .await?
            .map_err(io::Error::other)??;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listener_accepts_a_second_client_and_cleans_up_its_socket() -> io::Result<()> {
        use tokio::net::UnixStream;

        let path = std::env::temp_dir().join(format!("wavegraph-test-{}.sock", std::process::id()));
        let (rpc, mut received) = endpoint()?;
        let server = UnixServer::bind(&path, rpc.clone())?;
        assert!(UnixServer::bind(&path, rpc).is_err());
        let running = tokio::spawn(server.run());
        let idle = UnixStream::connect(&path).await?;
        let mut second = UnixStream::connect(&path).await?;
        second.write_all(&[1, 0xfc]).await?;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), received.recv()).await?,
            Some(Command::Midi(MidiCommand::Stop))
        );
        drop(idle);
        running.abort();
        assert!(running.await.expect_err("aborted server").is_cancelled());
        assert!(!path.exists());
        Ok(())
    }
}

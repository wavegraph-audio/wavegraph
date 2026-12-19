//! Run WaveGraph text patches on the desktop.
#![forbid(unsafe_code)]

use clap::Parser;
use std::{fs, io, path::PathBuf, process::ExitCode};

#[cfg(all(unix, feature = "hardware"))]
mod ports;

/// Play a WaveGraph text patch. With no file, play the included 3389 rack.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Patch source (.wg).
    patch: Option<PathBuf>,
    /// Export a read-only song library to wr. With no patch, route a media node named song to stereo out.
    #[cfg(all(unix, feature = "media-player"))]
    #[arg(long, conflicts_with_all = ["no_socket", "check", "list_outputs"])]
    media_library: Option<PathBuf>,
    #[cfg(all(unix, feature = "hardware"))]
    #[command(flatten)]
    ports: ports::Ports,
    /// Clock tempo in beats per minute.
    #[arg(long, default_value_t = 122, value_parser = clap::value_parser!(u16).range(30..=300))]
    tempo: u16,
    /// Override the per-user Unix socket used by wr.
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Run without listening for wr clients.
    #[cfg(unix)]
    #[arg(long, conflicts_with = "socket")]
    no_socket: bool,
    /// Suppress remote commands and graph queries in the playback log.
    #[arg(short, long)]
    quiet: bool,
    /// Run the DSP at playback speed with a clocked null output.
    #[arg(long)]
    headless: bool,
    /// Compile the graph and bind all native processors, then exit.
    #[arg(long, conflicts_with_all = ["headless", "socket"])]
    check: bool,
    /// List audio output devices, then exit.
    #[arg(long, conflicts_with_all = ["patch", "headless", "check", "socket"])]
    list_outputs: bool,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("wavegraph: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> io::Result<()> {
    #[cfg(all(unix, feature = "hardware"))]
    if args.ports.list()? {
        return Ok(());
    }
    if args.list_outputs {
        #[cfg(any(
            target_os = "macos",
            all(target_os = "linux", target_pointer_width = "64"),
            windows
        ))]
        return devices();
        #[cfg(not(any(
            target_os = "macos",
            all(target_os = "linux", target_pointer_width = "64"),
            windows
        )))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "device enumeration requires macOS, 64-bit Linux or Windows",
        ));
    }

    #[cfg(not(unix))]
    if args.socket.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "--socket requires Unix",
        ));
    }

    let path = args.patch.as_deref();
    let default_patch = ("3389.wg", wavegraph::RACK_3389);
    #[cfg(all(unix, feature = "media-player"))]
    let default_patch = if args.media_library.is_some() {
        ("media.wg", wavegraph::MEDIA_PLAYER)
    } else {
        default_patch
    };
    #[cfg(all(unix, feature = "hardware"))]
    let default_patch = if args.ports.midi_library.is_some() || args.ports.audio_input.is_some() {
        ("kenton.wg", include_str!("../patches/kenton.wg"))
    } else {
        default_patch
    };
    let label = path.map_or_else(|| default_patch.0.into(), |p| p.display().to_string());
    let file_error = |e: io::Error| io::Error::new(e.kind(), format!("{label}: {e}"));
    let source = match path {
        Some(path) => fs::read_to_string(path).map_err(file_error)?,
        None => default_patch.1.into(),
    };
    let patch = wavegraph::compile(&source).map_err(file_error)?;
    if args.check {
        let graph = wavegraph::check(patch, args.tempo).map_err(file_error)?;
        println!(
            "{label}: {} native nodes, stereo buses {:?}",
            graph.nodes.len(),
            graph.outputs
        );
        return Ok(());
    }

    #[cfg(any(unix, windows))]
    {
        #[cfg(unix)]
        let socket = if args.no_socket {
            None
        } else {
            Some(wavegraph_remote::socket_path(args.socket.as_deref())?)
        };
        let _log_guard = init_tracing(args.quiet);
        tracing::info!(
            patch = %label,
            nodes = patch.nodes.len(),
            bpm = args.tempo,
            sample_rate = wavegraph::SAMPLE_RATE,
            block_frames = wavegraph_audio::FRAMES,
            headless = args.headless,
            "starting playback"
        );
        let mode = if args.headless {
            wavegraph::OutputMode::Headless
        } else {
            wavegraph::OutputMode::Device
        };
        #[cfg(all(unix, feature = "media-player", not(feature = "hardware")))]
        let library = args
            .media_library
            .as_deref()
            .map(|path| {
                #[cfg(feature = "onelibrary")]
                {
                    wavegraph::media::SongLibrary::open_with_key(
                        path,
                        std::env::var("WAVEGRAPH_ONELIBRARY_KEY").ok().as_deref(),
                    )
                }
                #[cfg(not(feature = "onelibrary"))]
                {
                    wavegraph::media::SongLibrary::open(path)
                }
            })
            .transpose()?;
        #[cfg(all(unix, feature = "media-player", not(feature = "hardware")))]
        if let Some(notice) = library
            .as_ref()
            .and_then(wavegraph::media::SongLibrary::notice)
        {
            tracing::warn!("{notice}");
        }
        #[cfg(all(unix, feature = "hardware"))]
        args.ports
            .validate(patch.nodes.iter().any(|n| n.kind == "external"))?;
        let session = wavegraph::Session::new(patch, args.tempo, mode)?;
        #[cfg(all(unix, feature = "hardware"))]
        let mut session = session;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                #[cfg(unix)]
                let interrupt = {
                    let mut term =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
                    let server = match socket {
                        Some(path) => {
                            #[cfg(feature = "hardware")]
                            let rpc = args
                                .ports
                                .export(&mut session, args.media_library.as_deref())?;
                            #[cfg(not(feature = "hardware"))]
                            let rpc = session.control().rpc()?;
                            #[cfg(all(feature = "media-player", not(feature = "hardware")))]
                            let rpc = match library {
                                Some(library) => rpc.with_media_library(library.into()),
                                None => rpc,
                            };
                            let server = wavegraph::UnixServer::bind(&path, rpc)?;
                            tracing::info!(socket = %path.display(), "listening for wr clients");
                            Some(server)
                        }
                        None => None,
                    };
                    async move {
                        tokio::select! {
                            result = async {
                                match server {
                                    Some(server) => server.run().await,
                                    None => core::future::pending().await,
                                }
                            } => result,
                            result = tokio::signal::ctrl_c() => result,
                            _ = term.recv() => Ok(()),
                        }
                    }
                };
                #[cfg(windows)]
                let interrupt = tokio::signal::ctrl_c();
                #[cfg(all(
                    feature = "hardware",
                    any(
                        target_os = "macos",
                        all(target_os = "linux", target_pointer_width = "64")
                    )
                ))]
                if let Some(name) = &args.ports.audio_input {
                    let input = ports::capture(name, args.ports.input_channel)?;
                    return session.run_input_until(input, interrupt).await;
                }
                session.run_until(interrupt).await
            })?;
        tracing::info!("playback stopped");
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "live playback requires macOS, 64-bit Linux or Windows",
    ))
}

#[cfg(any(unix, windows))]
fn init_tracing(quiet: bool) -> tracing_appender::non_blocking::WorkerGuard {
    use std::io::IsTerminal as _;
    use tracing_subscriber::{
        EnvFilter,
        filter::{LevelFilter, Targets},
        prelude::*,
    };

    // A slow stderr consumer must not stall audio submission on the Tokio thread.
    let stderr = io::stderr();
    let ansi = stderr.is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(1024)
        .finish(stderr);
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .from_env_lossy();
    let quiet_rpc = quiet.then(|| {
        Targets::new()
            .with_default(LevelFilter::TRACE)
            .with_target("wavegraph::rpc", LevelFilter::WARN)
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(quiet_rpc)
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(ansi),
        )
        .init();
    guard
}

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64"),
    windows
))]
fn devices() -> io::Result<()> {
    use wavegraph_audio::{DeviceHost as _, Direction, cpal::Host};

    let devices = Host::new()?.devices()?;
    for device in devices
        .endpoints()
        .iter()
        .filter(|d| d.direction == Direction::Output)
    {
        println!(
            "{}  {} ({} channels, {} Hz)",
            device.id, device.name, device.channels, device.rate.0
        );
    }
    if let Some(name) = devices.default_output {
        println!("Default output: {name}");
    }
    Ok(())
}

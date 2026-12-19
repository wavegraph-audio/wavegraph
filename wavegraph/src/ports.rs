//! Explicit local device and directory selection for the command-line player.
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub(super) struct Ports {
    /// Export a read-only directory of .mid and .midi files to wr.
    #[arg(long, conflicts_with_all = ["no_socket", "check", "list_outputs"])]
    pub midi_library: Option<PathBuf>,
    /// Allow wr to create fresh WAV files in this existing directory.
    #[arg(long, conflicts_with_all = ["no_socket", "check", "list_outputs"])]
    recordings: Option<PathBuf>,
    /// Send one SMF part to this exact output name on the external node's channel.
    #[arg(long, requires = "midi_library")]
    midi_out: Option<String>,
    /// Clock the graph from this exact audio input name. Monitor at the interface.
    #[arg(long, requires = "recordings", conflicts_with = "headless")]
    pub audio_input: Option<String>,
    /// Duplicate this one-based mono input to L/R. Defaults to the first stereo pair if available.
    #[arg(long, requires = "audio_input", value_parser = clap::value_parser!(u16).range(1..))]
    pub input_channel: Option<u16>,
    /// List MIDI output names and exit.
    #[arg(long, exclusive = true)]
    list_midi_outputs: bool,
    /// List audio input names and exit.
    #[arg(long, exclusive = true)]
    list_inputs: bool,
}

impl Ports {
    pub fn list(&self) -> io::Result<bool> {
        if self.list_midi_outputs {
            for name in wavegraph::midi_outputs()? {
                println!("{name}");
            }
            return Ok(true);
        }
        if self.list_inputs {
            #[cfg(any(
                target_os = "macos",
                all(target_os = "linux", target_pointer_width = "64")
            ))]
            {
                use wavegraph_audio::{DeviceHost as _, Direction, cpal::Host};
                for port in Host::new()?.devices()?.endpoints() {
                    if port.direction == Direction::Input {
                        println!(
                            "{}  ({} channels, {} Hz)",
                            port.name, port.channels, port.rate.0
                        );
                    }
                }
                return Ok(true);
            }
            #[cfg(not(any(
                target_os = "macos",
                all(target_os = "linux", target_pointer_width = "64")
            )))]
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(false)
    }

    pub fn validate(&self, external: bool) -> io::Result<()> {
        #[cfg(not(any(
            target_os = "macos",
            all(target_os = "linux", target_pointer_width = "64")
        )))]
        if self.audio_input.is_some() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if external && self.recordings.is_some() && self.audio_input.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "recording an external instrument requires --audio-input",
            ));
        }
        if !external && (self.audio_input.is_some() || self.midi_out.is_some()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "device routing requires an external node",
            ));
        }
        Ok(())
    }

    pub fn export(
        &self,
        session: &mut wavegraph::Session,
        audio: Option<&Path>,
    ) -> io::Result<wavegraph::Rpc> {
        let midi = self.midi_library.as_deref();
        let recordings = self.recordings.as_deref();
        if audio.is_none() && midi.is_none() && recordings.is_none() {
            return session.control().rpc();
        }
        let roots = wavegraph::media::Exports::open(audio, midi, recordings)?;
        session.export_media(roots, self.midi_out.as_deref())
    }
}

#[cfg(any(
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
pub(super) fn capture(
    name: &str,
    channel: Option<u16>,
) -> io::Result<wavegraph_audio::cpal::Input> {
    use core::num::NonZeroU32;
    use wavegraph_audio::{
        DeviceHost as _, Direction,
        cpal::{Channels, Host, Input, Route, Status},
    };
    let host = Host::new()?;
    let devices = host.devices()?;
    let mut matches = devices
        .endpoints()
        .iter()
        .filter(|p| p.direction == Direction::Input && p.name == name);
    let (Some(port), None) = (matches.next(), matches.next()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "select exactly one named audio input",
        ));
    };
    let channels = match channel {
        Some(n) => Channels::Mono(n.saturating_sub(1)),
        None if port.channels == 1 => Channels::Mono(0),
        None => Channels::Pair(0),
    };
    let mut input =
        Input::new(NonZeroU32::new(wavegraph::SAMPLE_RATE).ok_or(io::ErrorKind::InvalidInput)?);
    if input.sync(&host, &devices, Route::Device(port.id, channels))? == Status::Offline {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "input channel unavailable",
        ));
    }
    Ok(input)
}

//! Desktop audio I/O through CoreAudio, ALSA or WASAPI.
extern crate alloc;

mod pcm;

use self::alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use crate::{Block, Capture, DeviceHost, Direction, Endpoint, Playback, Submission};
use ::cpal::{
    Device, DeviceDirection, DeviceId, ErrorKind, HostId, SupportedStreamConfig,
    SupportedStreamConfigRange,
    traits::{DeviceTrait, HostTrait},
};
use core::{
    cell::RefCell,
    fmt,
    num::NonZeroU32,
    sync::atomic::{AtomicUsize, Ordering},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{collections::HashMap, io};

/// Identity of an endpoint within a host. Display names can collide.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id(usize);

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Recording and playback endpoints observed during a scan.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Devices {
    endpoints: Vec<Endpoint<Id, String>>,
    // Parallel to endpoints. Keep the exact native identity and configuration
    // so opening a route never depends on the order of a subsequent scan.
    configs: Vec<(DeviceId, SupportedStreamConfig)>,
    defaults: [Option<Id>; 2],
    /// Current default recording device's display name, when available.
    pub default_input: Option<String>,
    /// Current default playback device's display name, when available.
    pub default_output: Option<String>,
}

struct Selection<'a> {
    id: Id,
    native: &'a DeviceId,
    config: SupportedStreamConfig,
    channels: (usize, usize),
}

impl Devices {
    /// Endpoints in stable instance-ID order, including duplicate display names.
    #[must_use]
    pub fn endpoints(&self) -> &[Endpoint<Id, String>] {
        &self.endpoints
    }

    fn resolve(&self, route: Route, direction: Direction) -> Option<Selection<'_>> {
        let id = match route {
            Route::Default => self.defaults[index(direction)]?,
            Route::Device(id, _) => id,
        };
        let i = self
            .endpoints
            .iter()
            .position(|e| e.id == id && e.direction == direction)?;
        let (native, config) = &self.configs[i];
        let channels = match route {
            Route::Default if config.channels() == 1 => Channels::Mono(0),
            Route::Default => Channels::Pair(0),
            Route::Device(_, channels) => channels,
        };
        Some(Selection {
            id,
            native,
            config: *config,
            channels: channels.indices(config.channels())?,
        })
    }
}

impl AsRef<[Endpoint<Id, String>]> for Devices {
    fn as_ref(&self) -> &[Endpoint<Id, String>] {
        self.endpoints()
    }
}

/// System default or an explicit channel selection on a specific device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    /// Follow the system default on subsequent scans.
    Default,
    /// Pin to one device. A missing device or channel leaves the route offline.
    Device(Id, Channels),
}

/// Zero-based channel selection on a physical endpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channels {
    /// Duplicate mono input to L/R or average L/R into the mono output.
    Mono(u16),
    /// Left channel of an adjacent stereo pair.
    Pair(u16),
}

impl Channels {
    fn indices(self, width: u16) -> Option<(usize, usize)> {
        let (l, r) = match self {
            Self::Mono(i) => (i, i),
            Self::Pair(i) => (i, i.checked_add(1)?),
        };
        (r < width).then_some((usize::from(l), usize::from(r)))
    }
}

fn index(direction: Direction) -> usize {
    match direction {
        Direction::Input => 0,
        Direction::Output => 1,
    }
}

#[derive(Debug)]
struct Known {
    id: Id,
    device: Device,
    configs: [Option<SupportedStreamConfig>; 2],
}

/// Owns the native host and its session-local device identities.
pub struct Host {
    backend: ::cpal::Host,
    known: RefCell<HashMap<DeviceId, Known>>,
    default_output_only: bool,
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Host").field(&self.backend.id()).finish()
    }
}

impl Host {
    /// Initialize the native desktop audio backend.
    ///
    /// # Errors
    /// Returns backend initialization errors.
    pub fn new() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let id = HostId::Alsa;
        #[cfg(target_os = "macos")]
        let id = HostId::CoreAudio;
        #[cfg(windows)]
        let id = HostId::Wasapi;
        Ok(Self {
            backend: ::cpal::host_from_id(id).map_err(io::Error::other)?,
            known: RefCell::default(),
            default_output_only: false,
        })
    }

    /// Limit [`DeviceHost::devices`] to the system playback default.
    ///
    /// A player with no device selector can skip enumeration and capture
    /// probes. On ALSA, even querying a format opens the corresponding PCM.
    ///
    /// # Errors
    /// Returns backend initialization errors.
    pub fn for_default_output() -> io::Result<Self> {
        Ok(Self {
            default_output_only: true,
            ..Self::new()?
        })
    }

    fn default_device(&self, direction: Direction) -> Option<Device> {
        match direction {
            Direction::Input => self.backend.default_input_device(),
            Direction::Output => self.backend.default_output_device(),
        }
    }
}

impl DeviceHost for Host {
    type Id = Id;
    type Name = String;
    type Devices = Devices;
    type Error = io::Error;

    fn devices(&self) -> io::Result<Devices> {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
        let (devices, defaults, directions): (_, _, &[Direction]) = if self.default_output_only {
            (
                None,
                [None, self.backend.default_output_device()],
                &[Direction::Output],
            )
        } else {
            let defaults = [
                self.backend.default_input_device(),
                self.backend.default_output_device(),
            ];
            (
                Some(self.backend.devices().map_err(io::Error::other)?),
                defaults,
                &[Direction::Input, Direction::Output],
            )
        };
        let default_ids = defaults
            .each_ref()
            .map(|d| d.as_ref().and_then(|d| d.id().ok()));
        let mut snapshot = Devices::default();
        let mut entries = Vec::new();
        let mut previous = self.known.borrow_mut();
        let mut current = HashMap::new();
        // ALSA's synthetic "default" PCM need not appear in the list of hints.
        let devices = devices.into_iter().flatten();
        for device in devices.chain(defaults.into_iter().flatten()) {
            let Ok(native) = device.id() else { continue };
            if current.contains_key(&native) {
                continue;
            }
            let Ok(description) = device.description() else {
                continue;
            };
            let mut known = match previous.remove(&native) {
                Some(known) => Known { device, ..known },
                None => Known {
                    id: Id(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
                    device,
                    configs: [None; 2],
                },
            };
            for &direction in directions {
                let i = index(direction);
                if matches!(
                    (description.direction(), direction),
                    (DeviceDirection::Input, Direction::Output)
                        | (DeviceDirection::Output, Direction::Input)
                ) {
                    known.configs[i] = None;
                    continue;
                }
                // ALSA needs to open a PCM to probe its format. Reuse its last
                // successful probe while attached, including while it is busy.
                let cached = known.configs[i];
                let config = if cfg!(target_os = "linux") && cached.is_some() {
                    cached
                } else {
                    match configuration(&known.device, direction) {
                        Ok(c) if c.channels() > 0 && c.sample_rate() > 0 => Some(c),
                        Err(e) if e.kind() == ErrorKind::DeviceBusy => cached,
                        _ => None,
                    }
                };
                known.configs[i] = config;
                let Some(config) = config else { continue };
                let name = description.name().to_string();
                if default_ids[i].as_ref() == Some(&native) {
                    snapshot.defaults[i] = Some(known.id);
                    match direction {
                        Direction::Input => snapshot.default_input = Some(name.clone()),
                        Direction::Output => snapshot.default_output = Some(name.clone()),
                    }
                }
                entries.push((
                    Endpoint {
                        id: known.id,
                        name,
                        direction,
                        channels: config.channels(),
                        rate: (config.sample_rate(), 1),
                    },
                    (native.clone(), config),
                ));
            }
            current.insert(native, known);
        }
        *previous = current;
        entries.sort_by_key(|(e, _)| (e.id.0, index(e.direction)));
        (snapshot.endpoints, snapshot.configs) = entries.into_iter().unzip();
        Ok(snapshot)
    }
}

fn configuration(
    device: &Device,
    direction: Direction,
) -> Result<SupportedStreamConfig, ::cpal::Error> {
    let default = match direction {
        Direction::Input => device.default_input_config(),
        Direction::Output => device.default_output_config(),
    };
    // CoreAudio may describe just its first stream, or reject its physical
    // sample format even though its Audio Unit accepts multichannel float PCM.
    if cfg!(target_os = "macos") {
        let ranges: Vec<_> = match direction {
            Direction::Input => device.supported_input_configs().map(Iterator::collect),
            Direction::Output => device.supported_output_configs().map(Iterator::collect),
        }
        .unwrap_or_default();
        if let Ok(c) = &default {
            if let Some(wider) = ranges
                .iter()
                .filter(|r| r.channels() > c.channels())
                .filter_map(|r| r.try_with_sample_rate(c.sample_rate()))
                .max_by_key(|c| c.channels())
            {
                return Ok(wider);
            }
        } else if let Some(r) = ranges
            .into_iter()
            .max_by(SupportedStreamConfigRange::cmp_default_heuristics)
        {
            return Ok(r
                .try_with_standard_sample_rate()
                .unwrap_or_else(|| r.with_max_sample_rate()));
        }
    }
    default
}

/// Result of reconciling a selected route with the available devices.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// A new stream is ready, with any old queued PCM discarded.
    Opened,
    /// The current stream can continue.
    Running,
    /// No compatible endpoint is available for the selected route.
    Offline,
}

struct Link<Q> {
    _stream: ::cpal::Stream,
    queue: Q,
    failures: Consumer<::cpal::Error>,
    route: Route,
    id: Id,
    config: SupportedStreamConfig,
}

struct Port<Q> {
    rate: NonZeroU32,
    link: Option<Link<Q>>,
}

impl<Q> Port<Q> {
    fn sync(
        &mut self,
        host: &Host,
        devices: &Devices,
        route: Route,
        direction: Direction,
        open: impl FnOnce(
            &Device,
            SupportedStreamConfig,
            (usize, usize),
            NonZeroU32,
            Producer<::cpal::Error>,
        ) -> io::Result<(::cpal::Stream, Q)>,
    ) -> io::Result<Status> {
        let Some(Selection {
            id,
            native,
            config,
            channels,
        }) = devices.resolve(route, direction)
        else {
            self.link = None;
            return Ok(Status::Offline);
        };
        if self.link.as_ref().is_some_and(|link| {
            link.id == id
                && link.route == route
                && link.config == config
                && link.failures.is_empty()
        }) {
            return Ok(Status::Running);
        }
        self.link = None;
        let device = match route {
            Route::Default => host
                .default_device(direction)
                .filter(|d| d.id().ok().as_ref() == Some(native)),
            Route::Device(_, _) => host
                .known
                .borrow()
                .get(native)
                .filter(|k| k.id == id)
                .map(|k| k.device.clone()),
        };
        let Some(device) = device else {
            return Ok(Status::Offline);
        };
        let (send_failure, failures) = RingBuffer::new(1);
        let (stream, queue) = open(&device, config, channels, self.rate, send_failure)
            .inspect_err(|_| {
                // Permit the next scan to renegotiate if the device's format changed.
                if let Some(k) = host.known.borrow_mut().get_mut(native) {
                    k.configs[index(direction)] = None;
                }
            })?;
        self.link = Some(Link {
            _stream: stream,
            queue,
            failures,
            route,
            id,
            config,
        });
        Ok(Status::Opened)
    }

    fn queue(&mut self) -> io::Result<Option<&mut Q>> {
        if let Some(error) = self.link.as_mut().and_then(|link| link.failures.pop().ok()) {
            self.link = None;
            return Err(io::Error::other(error));
        }
        Ok(self.link.as_mut().map(|link| &mut link.queue))
    }
}

/// One graph master routed to a desktop output.
pub struct Output(Port<pcm::OutputQueue>);
/// One independent capture stream. Drop it to stop recording.
/// After a queue overflow, reads deliver complete blocks up to the gap,
/// then return an error and take the port offline. Call [`Self::sync`] to reopen it.
pub struct Input(Port<pcm::InputQueue>);

macro_rules! port {
    ($ty:ty, $direction:expr, $open:path) => {
        impl $ty {
            /// Create an offline port at the graph's sample rate.
            #[must_use]
            pub fn new(rate: NonZeroU32) -> Self {
                Self(Port { rate, link: None })
            }

            /// Apply the desired route after a scan or retry a failed open.
            ///
            /// # Errors
            /// Returns stream-open, format or permission errors. The port stays offline.
            pub fn sync(
                &mut self,
                host: &Host,
                devices: &Devices,
                route: Route,
            ) -> io::Result<Status> {
                self.0.sync(host, devices, route, $direction, $open)
            }
        }

        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field("route", &self.0.link.as_ref().map(|l| l.route))
                    .finish()
            }
        }
    };
}
port!(Output, Direction::Output, pcm::open_output);
port!(Input, Direction::Input, pcm::open_input);

/// Independent observations from the output queue and the native audio backend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OutputDropouts {
    /// Device-rate frames replaced with silence after the callback first consumed PCM.
    pub missing_frames: u64,
    /// Xrun notifications from the backend. These can overlap a queue underrun.
    pub backend_xruns: u64,
}

/// A reader for one output stream. It can be polled once more after the stream closes.
#[derive(Debug)]
pub struct OutputMonitor {
    /// Session-local identity of the output endpoint.
    pub device_id: Id,
    /// Negotiated device sample rate in Hz.
    pub sample_rate: u32,
    /// Number of interleaved device channels.
    pub channels: u16,
    /// Device period in frames, when reported by the backend.
    pub period_frames: Option<u32>,
    /// Capacity of the graph-to-device queue, in device frames.
    pub queue_frames: usize,
    counters: Arc<pcm::OutputCounters>,
    previous: OutputDropouts,
}

impl OutputMonitor {
    /// Get new dropouts since this reader's last poll, or since opening on its first poll.
    pub fn poll(&mut self) -> OutputDropouts {
        let totals = self.counters.totals();
        let previous = core::mem::replace(&mut self.previous, totals);
        OutputDropouts {
            missing_frames: totals.missing_frames.wrapping_sub(previous.missing_frames),
            backend_xruns: totals.backend_xruns.wrapping_sub(previous.backend_xruns),
        }
    }
}

impl Output {
    /// Observe the current stream independently of future route changes.
    #[must_use]
    pub fn monitor(&self) -> Option<OutputMonitor> {
        let link = self.0.link.as_ref()?;
        Some(OutputMonitor {
            device_id: link.id,
            sample_rate: link.config.sample_rate(),
            channels: link.config.channels(),
            period_frames: link.queue.period_frames,
            queue_frames: link.queue.capacity(),
            counters: link.queue.counters.clone(),
            previous: OutputDropouts::default(),
        })
    }
}

impl Playback for Output {
    type Error = io::Error;
    type Timing = ();

    fn render(&mut self, render: impl FnOnce(&mut Block, ())) -> io::Result<Submission> {
        match self.0.queue()? {
            Some(queue) => queue.render(render),
            None => Ok(Submission::WouldBlock),
        }
    }
}

impl Capture for Input {
    type Error = io::Error;

    fn read(&mut self, out: &mut Block) -> io::Result<bool> {
        let Some(queue) = self.0.queue()? else {
            return Ok(false);
        };
        queue.read(out).inspect_err(|_| self.0.link = None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FRAMES;
    use core::time::Duration;
    use std::time::Instant;

    #[test]
    fn pair_must_fit_the_endpoint() {
        assert_eq!(Channels::Pair(2).indices(4), Some((2, 3)));
        assert_eq!(Channels::Pair(3).indices(4), None);
        assert_eq!(Channels::Pair(u16::MAX).indices(4), None);
        assert_eq!(Channels::Mono(0).indices(0), None);
    }

    #[test]
    fn default_moves_by_identity_and_pinned_pair_stays_put() {
        use ::cpal::{SampleFormat, SupportedBufferSize};
        let mut devices = Devices::default();
        let direction = Direction::Output;
        for (n, width) in [(1, 4), (2, 1)] {
            let config = SupportedStreamConfig::new(
                width,
                48_000,
                SupportedBufferSize::Unknown,
                SampleFormat::F32,
            );
            devices.endpoints.push(Endpoint {
                id: Id(n),
                name: "USB Audio".into(),
                direction,
                channels: width,
                rate: (48_000, 1),
            });
            devices
                .configs
                .push((DeviceId::new(::cpal::ALL_HOSTS[0], n.to_string()), config));
        }
        devices.defaults[index(direction)] = Some(Id(1));
        let first = devices
            .resolve(Route::Default, direction)
            .expect("first output");
        assert_eq!((first.id, first.channels), (Id(1), (0, 1)));
        devices.defaults[index(direction)] = Some(Id(2));
        let second = devices
            .resolve(Route::Default, direction)
            .expect("mono output");
        assert_eq!((second.id, second.channels), (Id(2), (0, 0)));
        let pinned = Route::Device(Id(1), Channels::Pair(2));
        assert_eq!(
            devices
                .resolve(pinned, direction)
                .expect("pinned pair")
                .channels,
            (2, 3)
        );
        assert!(devices.resolve(pinned, Direction::Input).is_none());
    }

    #[test]
    #[ignore = "requires a virtual default recording and playback device"]
    fn default_player_sees_only_the_playback_side_of_a_duplex_device() -> io::Result<()> {
        let host = Host::for_default_output()?;
        let devices = host.devices()?;
        assert_eq!(devices.endpoints().len(), 1);
        assert!(devices.default_input.is_none());
        assert!(devices.resolve(Route::Default, Direction::Input).is_none());
        let output = devices
            .resolve(Route::Default, Direction::Output)
            .expect("virtual playback device");
        assert_eq!(output.id, devices.endpoints()[0].id);
        assert_eq!(host.devices()?, devices);
        Ok(())
    }

    #[test]
    #[ignore = "requires a virtual default recording and playback device"]
    fn duplex_and_route_removal() -> io::Result<()> {
        let host = Host::new()?;
        let devices = host.devices()?;
        let rate = NonZeroU32::new(44_100).expect("positive rate");
        let mut output = Output::new(rate);
        let mut input = Input::new(rate);
        let id = devices.defaults[index(Direction::Output)].expect("virtual default output");
        let route = Route::Device(id, Channels::Mono(0));
        assert_eq!(output.sync(&host, &devices, route)?, Status::Opened);
        assert_eq!(
            output.sync(&host, &host.devices()?, route)?,
            Status::Running
        );
        assert_eq!(
            output.render(|block, ()| block.fill([42; 2]))?,
            Submission::Written
        );
        assert_eq!(
            output.sync(&host, &Devices::default(), route)?,
            Status::Offline
        );
        assert_eq!(
            output.render(|_, ()| unreachable!())?,
            Submission::WouldBlock
        );
        assert_eq!(
            output.sync(&host, &devices, Route::Default)?,
            Status::Opened
        );
        assert_eq!(input.sync(&host, &devices, Route::Default)?, Status::Opened);
        let mut block = [[42; 2]; FRAMES];
        let start = Instant::now();
        while !input.read(&mut block)? {
            assert_eq!(block, [[42; 2]; FRAMES]);
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            input.sync(&host, &Devices::default(), Route::Default)?,
            Status::Offline
        );
        assert!(!input.read(&mut block)?);
        Ok(())
    }
}

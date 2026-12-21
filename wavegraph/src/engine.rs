//! Synchronous rendering of a compiled patch. The host supplies the audio clock.

use crate::{
    TrackBinding,
    editor::Command,
    effects::{Effect, EffectStorage},
    nodes::{Message, Transport},
    sequencer::{Pattern, PatternClip, Sequence, Step, bank::Bank, song::Performance},
    telemetry::{Frame, Plan, ReductionProbe},
    voices::{ControlProbe, Voice},
};
use core::{
    ops::ControlFlow,
    sync::atomic::{AtomicU32, Ordering},
};
use std::io;
use wavegraph_audio::{Block, FRAMES};
use wavegraph_compiler::CompiledPatch;
use wavegraph_core::sample::I24;
use wavegraph_core::{
    Event, Port, Process,
    midi::{MidiMessage, Note},
};
use wavegraph_dsp::{
    bytecode::{Op, Patch, Program},
    dsp::Software,
};
use wavegraph_remote::{Channel, Graph, MidiCommand, Node, Port as RemotePort, PortKind};

/// Graph sample rate in Hz, fixed at 44,100 to match the native TR-909 cymbal bank.
pub const RATE: u32 = 44_100;
const MAX_NODES: usize = u8::MAX as usize + 1;
const MAX_PORTS: usize = 16;
/// Maximum number of ordered RPC messages accepted in a render job.
pub(crate) const MAX_COMMANDS: usize = 64;
// A full command queue can coincide with six released keys and six new strikes.
pub(crate) const MAX_EVENTS: usize = 1 + MAX_COMMANDS + 12 + LIVE_EVENTS;
#[cfg(feature = "phrases")]
const LIVE_EVENTS: usize = crate::live::EXTRA_EVENTS;
#[cfg(not(feature = "phrases"))]
const LIVE_EVENTS: usize = 0;
type Object<'a> = dyn Process<Message, I24> + 'a;

pub(crate) fn compile(source: &str) -> io::Result<CompiledPatch> {
    crate::BUILTINS.compile(source)
}

/// Resolved musical roles and the native patch options remaining after binding them.
pub(crate) struct PreparedPatch {
    pub(crate) compiled: CompiledPatch,
    pub(crate) tracks: Vec<TrackBinding>,
    pub(crate) catalog: crate::InstrumentCatalog,
    sounds: Vec<Option<Vec<u8>>>,
}

impl PreparedPatch {
    pub(crate) fn new(compiled: CompiledPatch) -> io::Result<Self> {
        Self::with_catalog(compiled, crate::BUILTINS, Vec::new())
    }
    pub(crate) fn with_catalog(
        mut compiled: CompiledPatch,
        catalog: crate::InstrumentCatalog,
        saved: Vec<crate::SavedInstrument>,
    ) -> io::Result<Self> {
        let tracks = crate::bindings::resolve(catalog, &mut compiled.nodes)?;
        let mut sounds = vec![None; compiled.nodes.len()];
        for record in saved {
            let track = crate::InstrumentId::parse_saved(&record.instance)
                .and_then(|id| tracks.iter().find(|t| t.instrument == id))
                .ok_or_else(|| {
                    invalid(format!("unknown saved instrument '{}'", record.instance))
                })?;
            if sounds[usize::from(track.voice)]
                .replace(record.sound)
                .is_some()
            {
                return Err(invalid(format!(
                    "duplicate saved instrument '{}'",
                    record.instance
                )));
            }
        }
        Ok(Self {
            compiled,
            tracks,
            catalog,
            sounds,
        })
    }
}

/// Construct and bind the graph once for the lifetime of this DSP session.
/// Native effects borrow their delay lines and the decoded schedule borrows its
/// bytecode. Keeping the render loop inside this callback preserves those borrows.
pub(crate) fn with_renderer<R>(
    compiled: CompiledPatch,
    bpm: u16,
    run: impl FnOnce(&mut Renderer<'_, '_>, Graph) -> io::Result<R>,
) -> io::Result<R> {
    with_renderer_observed(PreparedPatch::new(compiled)?, bpm, false, run)
}

pub(crate) fn with_renderer_observed<R>(
    prepared: PreparedPatch,
    bpm: u16,
    observed: bool,
    run: impl FnOnce(&mut Renderer<'_, '_>, Graph) -> io::Result<R>,
) -> io::Result<R> {
    let PreparedPatch {
        compiled,
        tracks: bindings,
        catalog,
        sounds,
    } = prepared;
    if !(30..=300).contains(&bpm) {
        return Err(invalid("tempo must be between 30 and 300 BPM"));
    }
    let mut storage: Vec<_> = compiled
        .nodes
        .iter()
        .map(|n| EffectStorage::new(&n.kind, observed))
        .collect();
    let mut objects = Vec::<Box<Object<'_>>>::with_capacity(storage.len());
    let reductions = storage
        .iter()
        .enumerate()
        .filter_map(|(id, storage)| {
            let id = u8::try_from(id).ok()?;
            match storage {
                EffectStorage::Master(Some(meter)) => {
                    Some(ReductionProbe::Master(id, meter.clone()))
                }
                EffectStorage::Strip(Some(meter)) => Some(ReductionProbe::Strip(id, meter.clone())),
                _ => None,
            }
        })
        .collect();
    let mut nodes = Vec::with_capacity(storage.len());
    let mut tracks = Vec::with_capacity(storage.len());
    let mut controls = Vec::new();
    let mut effect_settings = Vec::new();
    #[cfg(feature = "hardware")]
    let mut input = None;
    for (mut node, storage) in compiled.nodes.into_iter().zip(&mut storage) {
        let at_node = |msg: String| invalid(format!("line {} ({}): {msg}", node.line, node.alias));
        let instance = node
            .instance()
            .map(|text| {
                crate::InstrumentId::parse(text)
                    .filter(|id| id.kind == node.kind)
                    .map(|id| id.map_kind(str::to_owned))
                    .ok_or_else(|| at_node(format!("invalid instance ID '{text}'")))
            })
            .transpose()?;
        node.options.retain(|(key, _)| key != "instance");
        let channel = if let Some(index) = node.options.iter().position(|(key, _)| key == "ch") {
            let (_, text) = node.options.remove(index);
            let number = text
                .parse::<u8>()
                .ok()
                .and_then(|n| Channel::new(n).ok())
                .ok_or_else(|| {
                    at_node(format!(
                        "ch must be a MIDI channel from 1 to 16, found '{text}'"
                    ))
                })?;
            Some(number)
        } else {
            None
        };
        let id = u8::try_from(nodes.len()).map_err(invalid)?;
        let spec = crate::nodes::spec(catalog, &node.kind)
            .ok_or_else(|| at_node(format!("unknown node type '{}'", node.kind)))?;
        let definition = catalog
            .definitions()
            .iter()
            .position(|entry| entry.kind == node.kind)
            .map(u16::try_from)
            .transpose()
            .map_err(invalid)?;
        #[cfg(feature = "media-player")]
        let mut media = None;
        let (object, sequence): (Box<Object<'_>>, _) = match catalog.find(&node.kind) {
            #[cfg(feature = "hardware")]
            None if node.kind == "external" => {
                if channel.is_none() || !node.options.is_empty() || input.is_some() {
                    return Err(at_node("use one external node with ch=1..16".into()));
                }
                let instrument = crate::media_player::External::default();
                input = Some(instrument.0.clone());
                (Box::new(instrument), None)
            }
            #[cfg(feature = "media-player")]
            None if node.kind == "media" => {
                if !node.options.is_empty() {
                    return Err(at_node("unexpected media node option".into()));
                }
                let player = crate::media_player::Player::default();
                media = Some(player.selection.clone());
                (Box::new(player), None)
            }
            Some(definition) => {
                let sequence = Sequence::from_definition(id, &node, definition).map_err(at_node)?;
                node.options.retain(|(key, _)| key != "steps");
                let voice = Voice::bind(
                    definition,
                    &node.options,
                    RATE,
                    sounds[usize::from(id)].as_deref(),
                )
                .map_err(at_node)?;
                controls.push((id, voice.buffer.clone()));
                (Box::new(voice), Some(sequence))
            }
            None => {
                let settings = crate::rack::EffectSettings::from_node(&node).map_err(at_node)?;
                let effect =
                    Effect::from_settings(settings, RATE, bpm, storage).map_err(at_node)?;
                if observed {
                    effect_settings.push((id, settings));
                }
                (Box::new(effect), None)
            }
        };
        nodes.push(Node {
            id,
            generation: 1,
            instance,
            definition,
            track: bindings
                .iter()
                .find(|b| b.voice == id)
                .and_then(|b| core::num::NonZeroU32::new(b.id.number())),
            alias: node.alias,
            kind: node.kind,
            midi_channel: channel,
            inlets: named_ports(object.inlets(), spec.inputs)?,
            outlets: named_ports(object.outlets(), spec.outputs)?,
        });
        objects.push(object);
        tracks.push(Track {
            #[cfg(feature = "phrases")]
            live: crate::live::Lane::new(),
            #[cfg(feature = "media-player")]
            media,
            channel,
            sequence,
            events: Vec::with_capacity(MAX_EVENTS),
        });
    }
    let mut objects: Vec<_> = objects
        .iter_mut()
        .map(|node| -> &mut Object<'_> { node.as_mut() })
        .collect();
    // The format permits up to 256 output buses. Every host node has a signal outlet.
    let program = Program::<256, MAX_PORTS>::decode(&compiled.bytecode).map_err(dsp_error)?;
    if compiled
        .outputs
        .iter()
        .any(|&bus| usize::from(bus) >= program.buses())
    {
        return Err(invalid(
            "stereo output selects a bus outside the compiled program",
        ));
    }
    let buffers = vec![[I24::default(); FRAMES]; program.buses()];
    let patch = program.bind(&mut objects).map_err(dsp_error)?;
    // Multiple embedded engines may live in one process. Keep the process ID
    // for its first session and assign a new epoch on each subsequent bind.
    static GENERATION: AtomicU32 = AtomicU32::new(0);
    let graph = Graph {
        session: std::process::id().wrapping_add(GENERATION.fetch_add(1, Ordering::Relaxed)),
        revision: 1,
        first_frame: 0,
        nodes,
        program: compiled.bytecode.clone(),
        outputs: compiled.outputs.to_vec(),
    };
    run(
        &mut Renderer {
            #[cfg(feature = "hardware")]
            input,
            patch,
            tracks,
            buffers,
            outputs: compiled.outputs.map(usize::from),
            reductions,
            controls,
            effect_settings,
            bindings,
            clip_strips: Vec::new(),
            bank_nodes: Vec::new(),
            clock: Clock::new(RATE, bpm),
            tempo_change: None,
            performance: None,
            selection_intent: 0,
            checkpoint: 0,
        },
        graph,
    )
}

/// Follow the actual bass output into a strip's audio inlet. The sidechain
/// inlet and unrelated strips must never receive a clip's local FX control.
fn legacy_clip_strips(graph: &Graph) -> io::Result<Vec<(usize, usize)>> {
    let mut bass_buses = Vec::new();
    let mut routes = Vec::new();
    let (_, mut code) = graph
        .program
        .split_first()
        .ok_or_else(|| invalid("missing program"))?;
    while !code.is_empty() {
        let (op, rest) = Op::decode(code).map_err(|_| invalid("invalid signal program"))?;
        match op {
            Op::Call {
                object,
                inputs,
                outputs,
            } => {
                let index = usize::from(object);
                let kind = &graph.nodes[index].kind;
                if matches!(kind.as_str(), "strip" | "strip4")
                    && let Some(&bus) = inputs.first()
                    && let Some(&Some(source)) = bass_buses.get(usize::from(bus))
                {
                    routes.push((source, index));
                }
                let source = (kind == "tb303").then_some(index);
                bass_buses.extend(core::iter::repeat_n(source, usize::from(outputs)));
            }
            Op::Gain { .. } | Op::Mix { .. } => bass_buses.push(None),
        }
        code = rest;
    }
    Ok(routes)
}

/// WGL names only signal ports. Preserve the native indices for message ports
/// in the layout without consuming a signal name for them.
fn named_ports(ports: &[Port], names: &[&str]) -> io::Result<Vec<RemotePort>> {
    if ports.iter().filter(|&&p| p == Port::Signal).count() != names.len() {
        return Err(invalid(
            "processor signal ports differ from its WGL declaration",
        ));
    }
    let mut names = names.iter();
    Ok(ports
        .iter()
        .map(|port| match port {
            Port::Message => PortKind::Message.into(),
            Port::Signal => RemotePort {
                kind: PortKind::Signal,
                name: names.next().map(|name| (*name).to_owned()),
            },
        })
        .collect())
}

fn invalid(message: impl core::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn dsp_error(error: wavegraph_dsp::bytecode::Error) -> io::Error {
    invalid(format!("DSP program: {error:?}"))
}

struct Track {
    #[cfg(feature = "phrases")]
    live: crate::live::Lane,
    #[cfg(feature = "media-player")]
    media: Option<crate::media_player::Selection>,
    channel: Option<Channel>,
    sequence: Option<Sequence>,
    events: Vec<Event<Message>>,
}

impl Track {
    /// Update sequencer-held gates before forwarding a command at frame zero.
    fn command(&mut self, message: Message) -> io::Result<()> {
        self.command_at(0, message)
    }

    fn command_at(&mut self, frame: usize, message: Message) -> io::Result<()> {
        let mut send = |message| {
            push_event(
                &mut self.events,
                Event {
                    frame,
                    port: 0,
                    message,
                },
            )
        };
        #[cfg(feature = "phrases")]
        if self.sequence.is_some() {
            let mut result = Ok(());
            let forward = self.live.command(message, |m| {
                if result.is_ok() {
                    result = send(m);
                }
            });
            result?;
            if !forward {
                return Ok(());
            }
        }
        if let Some(sequence) = &mut self.sequence {
            match message {
                Message::Pause => {
                    let mut result = Ok(());
                    sequence.pause(|event| {
                        #[cfg(feature = "phrases")]
                        if self.live.active() {
                            return;
                        }
                        if result.is_ok() {
                            result = send(event);
                        }
                    });
                    result?;
                }
                Message::Start | Message::Stop => {
                    sequence.reset();
                    if let Some(bank) = &mut sequence.bank {
                        let mut result = Ok(());
                        bank.reset(|event| {
                            if result.is_ok() {
                                result = send(event);
                            }
                        });
                        result?;
                    }
                }
                Message::Midi(MidiMessage::Control(120 | 123, _)) => {
                    sequence.reset();
                    if let Some(bank) = &mut sequence.bank {
                        bank.all_notes_off();
                    }
                }
                _ => {}
            }
        }
        send(message)
    }
}

#[cfg(feature = "phrases")]
fn render_live(
    tracks: &mut [Track],
    time: crate::live::Timeline,
    source: wavegraph_sequencer::Clock,
    span: core::ops::Range<usize>,
) -> io::Result<()> {
    for track in tracks {
        if let Some(sequence) = &mut track.sequence {
            let mut result = Ok(());
            track
                .live
                .render(sequence, time, source, span.clone(), |frame, message| {
                    if result.is_ok() {
                        result = push_event(
                            &mut track.events,
                            Event {
                                frame,
                                port: 0,
                                message,
                            },
                        );
                    }
                });
            result?;
        }
    }
    Ok(())
}

/// The audio thread cannot grow a lane's preallocated event buffer.
fn push_event(events: &mut Vec<Event<Message>>, event: Event<Message>) -> io::Result<()> {
    if events.len() == events.capacity() {
        return Err(invalid("render event capacity exceeded"));
    }
    events.push(event);
    Ok(())
}

pub(crate) struct Renderer<'run, 'node> {
    #[cfg(feature = "hardware")]
    pub(crate) input: Option<crate::media_player::Return>,
    patch: Patch<'run, 'node, Message, I24, MAX_PORTS>,
    tracks: Vec<Track>,
    buffers: Vec<[I24; FRAMES]>,
    outputs: [usize; 2],
    reductions: Vec<ReductionProbe>,
    controls: Vec<(u8, ControlProbe)>,
    pub(crate) effect_settings: Vec<(u8, crate::rack::EffectSettings)>,
    pub(crate) bindings: Vec<TrackBinding>,
    clip_strips: Vec<(usize, usize)>,
    bank_nodes: Vec<u8>,
    clock: Clock,
    tempo_change: Option<u16>,
    performance: Option<Performance>,
    selection_intent: u64,
    pub(crate) checkpoint: u64,
}

impl Renderer<'_, '_> {
    #[cfg(feature = "phrases")]
    pub(crate) fn capture_loops(&self, loops: &mut Vec<crate::live::LoopStatus>) {
        loops.clear();
        loops.extend(self.tracks.iter().map(|track| track.live.status()));
    }

    pub(crate) fn set_tempo(&mut self, bpm: u16) {
        self.clock.source.set_tempo(bpm);
        self.tempo_change = Some(bpm);
    }

    pub(crate) fn patterns(&self) -> Vec<Pattern> {
        self.tracks
            .iter()
            .filter_map(|track| {
                track
                    .sequence
                    .as_ref()
                    .map(|sequence| sequence.pattern.clone())
            })
            .collect()
    }

    /// Apply a step validated by the controller against this session's immutable topology.
    pub(crate) fn set_step(&mut self, node: u8, slot: u8, index: usize, step: Step, drum_mask: u8) {
        let sequence = self.tracks[usize::from(node)]
            .sequence
            .as_mut()
            .expect("validated sequencer node");
        if let Some(bank) = &mut sequence.bank {
            bank.set_step(slot, index, step, drum_mask);
        } else {
            sequence.pattern.steps[index] = step;
        }
    }

    pub(crate) fn set_slide(&mut self, node: u8, slot: u8, index: usize, value: bool) {
        let sequence = self.tracks[usize::from(node)]
            .sequence
            .as_mut()
            .expect("validated bass sequencer");
        if let Some(bank) = &mut sequence.bank {
            bank.set_slide(slot, index, value);
        } else {
            sequence.pattern.slide[index] = value;
        }
    }

    pub(crate) fn install_banks(
        &mut self,
        banks: Vec<(u8, Vec<PatternClip>)>,
        graph: &Graph,
    ) -> io::Result<()> {
        // A 303 can receive clip automation through a live phrase even
        // when no pattern bank was loaded. Resolve its strip once at bind.
        let mut legacy = Vec::new();
        self.clip_strips.clear();
        for voice in &graph.nodes {
            let node = voice.id;
            if voice.kind != "tb303"
                || (!cfg!(feature = "phrases") && !banks.iter().any(|b| b.0 == node))
            {
                continue;
            }
            if let Some(binding) = self.bindings.iter().find(|t| t.voice == node) {
                self.clip_strips
                    .push((usize::from(node), usize::from(binding.strip)));
            } else {
                legacy.push(usize::from(node));
            }
        }
        if !legacy.is_empty() {
            self.clip_strips
                .extend(
                    legacy_clip_strips(graph)?
                        .into_iter()
                        .filter(|(source, strip)| {
                            legacy.contains(source)
                                && !self.bindings.iter().any(|t| usize::from(t.strip) == *strip)
                        }),
                );
        }
        if banks.is_empty() {
            return Ok(());
        }
        // At 300 BPM even the short side of full triplet shuffle takes more
        // than 183 frames per clip tick at 44.1 kHz, longer than one block.
        // Budget the old end tick plus the new first tick, generated edited
        // notes, and releases on transport changes or a bank switch.
        let mut capacities = vec![MAX_EVENTS; self.tracks.len()];
        for (node, clips) in banks {
            let largest_tick = clips
                .iter()
                .flat_map(|clip| clip.events.chunk_by(|a, b| a.tick == b.tick))
                .map(<[_]>::len)
                .max()
                .unwrap_or(0);
            // A pitched bank can release every held MIDI key at a loop or transport boundary.
            let releases = self.tracks[usize::from(node)]
                .sequence
                .as_ref()
                .map_or(0, |s| {
                    if matches!(s.notes, wavegraph_instrument::Notes::Pitched) {
                        128
                    } else {
                        0
                    }
                });
            let extra = largest_tick
                .saturating_mul(2)
                .saturating_add(12 + (MAX_COMMANDS + 1) * 3)
                .saturating_add(releases);
            capacities[usize::from(node)] = capacities[usize::from(node)].saturating_add(extra);
            for &(_, strip) in self
                .clip_strips
                .iter()
                .filter(|(source, _)| *source == usize::from(node))
            {
                capacities[strip] = capacities[strip].saturating_add(extra);
            }
            let sequence = self.tracks[usize::from(node)]
                .sequence
                .as_mut()
                .ok_or_else(|| invalid("unknown bank instrument"))?;
            sequence.bank = Some(Bank::new(clips, sequence.notes));
            self.bank_nodes.push(node);
        }
        for (id, buffer) in &self.controls {
            buffer
                .borrow_mut()
                .events
                .try_reserve_exact(capacities[usize::from(*id)])
                .map_err(io::Error::other)?;
        }
        for (track, capacity) in self.tracks.iter_mut().zip(capacities) {
            track
                .events
                .try_reserve_exact(capacity)
                .map_err(io::Error::other)?;
        }
        self.clock.clip_ticks = true;
        Ok(())
    }

    pub(crate) fn select_slot(&mut self, node: u8, slot: u8) {
        let bank = self.tracks[usize::from(node)]
            .sequence
            .as_mut()
            .and_then(|s| s.bank.as_mut())
            .expect("validated bank slot");
        bank.select(slot);
        if self.clock.transport == Transport::Stopped {
            bank.reset(|_| {});
        }
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn slot_positions(&self) -> heapless::Vec<(u8, crate::SlotPlayback), 256> {
        let mut positions = heapless::Vec::new();
        for &node in &self.bank_nodes {
            let bank = self.tracks[usize::from(node)]
                .sequence
                .as_ref()
                .and_then(|s| s.bank.as_ref())
                .expect("bound bank");
            let (slot, step) = bank.position();
            let _ = positions.push((node, crate::SlotPlayback { slot, step }));
        }
        positions
    }

    pub(crate) fn arrangement_playback(&self) -> Option<crate::ArrangementPlayback> {
        self.performance.as_ref().map(Performance::playback)
    }

    pub(crate) fn take_events(
        &self,
    ) -> Option<crate::sequencer::performance_events::PublishedEvents> {
        self.performance.as_ref().map(|p| p.events.clone())
    }

    fn sync_arrangement(&mut self, restart: bool) {
        let Some(performance) = &mut self.performance else {
            return;
        };
        performance
            .player
            .setup(&performance.jam, self.clock.run, restart);
        if let Some(scene) = performance.follow() {
            performance.selection_intent = self.selection_intent;
            apply_scene(
                &mut self.tracks,
                scene,
                self.clock.transport == Transport::Stopped,
            );
        }
        if !performance.jam.recording && performance.capture.is_some() {
            performance.finish_capture();
        }
    }

    /// Last sixteenth reached by the rendered block, counting from the last Start.
    pub(crate) fn playhead(&self) -> Option<u64> {
        (self.clock.transport == Transport::Playing).then(|| self.clock.step())
    }

    pub(crate) fn paused_step(&self) -> Option<u64> {
        (self.clock.transport == Transport::Paused).then(|| self.clock.step())
    }

    pub(crate) fn instrument_controls(
        &self,
    ) -> impl Iterator<Item = (u8, wavegraph_instrument::Snapshot)> + '_ {
        self.controls
            .iter()
            .map(|(node, probe)| (*node, probe.borrow().snapshot.clone()))
    }

    pub(crate) fn observation_buffer(&self, plan: &Plan) -> Frame {
        // A strip can expose up to two insert components.
        let mut frame = plan.buffer(self.reductions.len().saturating_mul(2), self.controls.len());
        frame.controls.extend(self.instrument_controls());
        frame
    }

    pub(crate) fn measure(&self, plan: &Plan, output: &Block, frame: &mut Frame) {
        plan.capture(&self.buffers, output, frame);
        frame.measurements.reductions.clear();
        for probe in &self.reductions {
            probe.capture(&mut frame.measurements.reductions);
        }
        self.capture_controls(frame);
    }

    pub(crate) fn capture_controls(&self, frame: &mut Frame) {
        for ((id, out), (node, probe)) in frame.controls.iter_mut().zip(&self.controls) {
            debug_assert_eq!(id, node);
            out.clone_from(&probe.borrow().snapshot);
        }
    }

    #[cfg(test)]
    fn render(&mut self, commands: &[MidiCommand], output: &mut Block) -> io::Result<()> {
        self.render_commands(commands.iter().copied().map(Command::Midi), output)
    }

    pub(crate) fn render_commands(
        &mut self,
        commands: impl Iterator<Item = Command>,
        output: &mut Block,
    ) -> io::Result<()> {
        for track in &mut self.tracks {
            track.events.clear();
        }
        for command in commands {
            // Resolve against the DSP clock in queue order. Two quick clicks
            // can arrive before the UI has seen the first one take effect.
            let (channel, message) = match command {
                #[cfg(feature = "phrases")]
                Command::Live(node, edit) => {
                    self.tracks[usize::from(node)].live.queue(
                        edit,
                        self.clock.live,
                        self.clock.source,
                    );
                    continue;
                }
                Command::Checkpoint(token) => {
                    self.checkpoint = token;
                    continue;
                }
                #[cfg(feature = "media-player")]
                Command::PlayMedia(node, recording) => {
                    let track = &mut self.tracks[usize::from(node)];
                    if let Some(selection) = &track.media {
                        selection.set(Some(recording));
                        track.command(Message::Start)?;
                    }
                    continue;
                }
                Command::Pause(true) | Command::ToggleTransport
                    if self.clock.transport == Transport::Playing =>
                {
                    self.clock.transport = Transport::Paused;
                    (None, Message::Pause)
                }
                Command::Pause(false) | Command::ToggleTransport
                    if self.clock.transport == Transport::Paused =>
                {
                    self.clock.transport = Transport::Playing;
                    (None, Message::Resume)
                }
                Command::Pause(_) => continue,
                Command::BankSteps(edits, arrangement) => {
                    for (edit, mask) in edits {
                        self.set_step(edit.node, edit.slot, edit.index, edit.notes, mask);
                        self.set_slide(edit.node, edit.slot, edit.index, edit.slide);
                    }
                    if let Some((generation, song)) = arrangement {
                        self.performance = Some(Performance::new(song, generation));
                    }
                    continue;
                }
                Command::ImportSlots(slots, generation, song) => {
                    for (node, slot, saved) in slots {
                        let bank = self.tracks[usize::from(node)]
                            .sequence
                            .as_mut()
                            .and_then(|s| s.bank.as_mut())
                            .expect("validated bank");
                        bank.replace(slot, &saved);
                    }
                    self.performance = Some(Performance::new(song, generation));
                    continue;
                }
                Command::Scene(lanes, intent) => {
                    self.selection_intent = intent;
                    apply_scene(
                        &mut self.tracks,
                        lanes,
                        self.clock.transport == Transport::Stopped,
                    );
                    continue;
                }
                Command::Arrangement(generation, song) => {
                    self.performance = Some(Performance::new(song, generation));
                    continue;
                }
                Command::StoreScene(id, scene) => {
                    if let Some(performance) = &mut self.performance {
                        performance.jam.song.scenes[usize::from(id)] = scene;
                    }
                    continue;
                }
                Command::LaunchScene(id, intent) => {
                    self.selection_intent = intent;
                    if let Some(performance) = &mut self.performance {
                        performance.jam.launch(id, self.clock.run);
                    }
                    self.sync_arrangement(false);
                    continue;
                }
                Command::LockTake(locked) => {
                    if let Some(performance) = &mut self.performance {
                        performance.follow_take = false;
                        performance.jam.lock(locked);
                    }
                    self.sync_arrangement(false);
                    continue;
                }
                Command::ToggleTake => {
                    if let Some(performance) = &mut self.performance {
                        performance.follow_take = false;
                        performance.jam.lock(!performance.jam.locked);
                    }
                    self.sync_arrangement(false);
                    continue;
                }
                Command::FollowTake(enabled) => {
                    if let Some(performance) = &mut self.performance {
                        performance.follow_take = enabled;
                        performance.jam.lock(enabled);
                    }
                    self.sync_arrangement(false);
                    continue;
                }
                Command::TakeLoop(region) => {
                    if let Some(performance) = &mut self.performance {
                        performance.repeat = region;
                    }
                    continue;
                }
                Command::RecordTake {
                    intent,
                    release_loop,
                    buffer,
                } => {
                    if release_loop && let Some(p) = &mut self.performance {
                        p.follow_take = false;
                        p.jam.lock(false);
                    }
                    let arm = self
                        .performance
                        .as_ref()
                        .is_some_and(|p| !p.jam.locked && !p.jam.recording);
                    if arm && self.clock.transport != Transport::Playing {
                        let message = if self.clock.transport == Transport::Paused {
                            self.clock.transport = Transport::Playing;
                            Message::Resume
                        } else {
                            self.clock.restart();
                            Message::Start
                        };
                        self.sync_arrangement(message == Message::Start);
                        for track in &mut self.tracks {
                            track.command(message)?;
                        }
                    }
                    if let Some(performance) = &mut self.performance {
                        if arm {
                            performance.capture = Some(buffer);
                            performance.previous_bar = None;
                        }
                        performance.recording_intent = intent;
                        performance.jam.record(self.clock.run);
                        if release_loop {
                            performance.follow_take = true;
                        }
                    }
                    self.sync_arrangement(false);
                    continue;
                }
                Command::TakeEvents(events) => {
                    if let Some(p) = &mut self.performance {
                        p.events = events;
                    }
                    continue;
                }
                Command::BassPreset {
                    nodes,
                    input,
                    preset,
                } => {
                    for node in nodes {
                        self.tracks[usize::from(node)]
                            .command(Message::BassPreset(preset, input))?;
                    }
                    continue;
                }
                Command::Instrument(node, input) => {
                    if let Some(p) = &mut self.performance
                        && let wavegraph_instrument::Message::Set(setting) = input
                        && let Some(bass) = wavegraph_303::Message::from_catalog_setting(setting)
                    {
                        p.gesture(node, bass, self.clock.tick);
                    }
                    self.tracks[usize::from(node)].command(Message::Instrument(input))?;
                    continue;
                }
                Command::Effect(node, edit) => {
                    self.tracks[usize::from(node)].command(Message::Effect(edit))?;
                    continue;
                }
                Command::TrackControl(node, cc, value) => {
                    if let Some(p) = &mut self.performance
                        && let Some(parameter) = wavegraph_303::Parameter::from_cc(cc)
                    {
                        p.gesture(node, parameter.message(value), self.clock.tick);
                    }
                    self.tracks[usize::from(node)]
                        .command(Message::Midi(MidiMessage::Control(cc, value)))?;
                    continue;
                }
                Command::ShuffleAmount(shuffle) => {
                    self.clock.shuffle = shuffle;
                    continue;
                }
                Command::TrackShuffle(node, enabled) => {
                    self.tracks[usize::from(node)]
                        .sequence
                        .as_mut()
                        .and_then(|s| s.bank.as_mut())
                        .expect("validated bank")
                        .requested_shuffle = enabled;
                    continue;
                }
                Command::Tempo(bpm) => {
                    self.set_tempo(bpm);
                    continue;
                }
                Command::LoopSteps { node, slot, steps } => {
                    let bank = self.tracks[usize::from(node)]
                        .sequence
                        .as_mut()
                        .and_then(|s| s.bank.as_mut())
                        .expect("validated bank");
                    bank.set_loop_steps(slot, steps);
                    continue;
                }
                Command::Step {
                    node,
                    slot,
                    index,
                    notes,
                    drum_mask,
                } => {
                    self.set_step(node, slot, index, notes, drum_mask);
                    continue;
                }
                Command::Slide {
                    node,
                    slot,
                    index,
                    slide,
                } => {
                    self.set_slide(node, slot, index, slide);
                    continue;
                }
                Command::ReplaceSlot {
                    node,
                    slot,
                    saved,
                    select,
                } => {
                    self.tracks[usize::from(node)]
                        .sequence
                        .as_mut()
                        .and_then(|s| s.bank.as_mut())
                        .expect("validated bank")
                        .replace(slot, &saved);
                    if let Some(intent) = select {
                        self.selection_intent = intent;
                        self.select_slot(node, slot);
                    }
                    continue;
                }
                Command::Select { node, slot, intent } => {
                    self.selection_intent = intent;
                    self.select_slot(node, slot);
                    continue;
                }
                Command::Midi(MidiCommand::Play) | Command::ToggleTransport => {
                    self.clock.restart();
                    (None, Message::Start)
                }
                Command::Midi(MidiCommand::Stop) => {
                    self.clock.stop();
                    (None, Message::Stop)
                }
                Command::Midi(MidiCommand::NoteOn {
                    channel,
                    note,
                    velocity,
                }) => (
                    Some(channel),
                    Message::Midi(MidiMessage::On(Note {
                        number: note,
                        velocity,
                    })),
                ),
                Command::Midi(MidiCommand::NoteOff { channel, note }) => {
                    (Some(channel), Message::Midi(MidiMessage::Off(note)))
                }
                Command::Midi(MidiCommand::ControlChange {
                    channel,
                    controller,
                    value,
                }) => (
                    Some(channel),
                    Message::Midi(MidiMessage::Control(controller, value)),
                ),
                Command::Midi(MidiCommand::AllNotesOff { channel }) => {
                    (Some(channel), Message::Midi(MidiMessage::Control(123, 0)))
                }
            };
            for track in &mut self.tracks {
                if channel.is_none() || track.channel == channel {
                    track.command(message)?;
                }
            }
            self.sync_arrangement(matches!(message, Message::Start | Message::Stop));
        }
        if let Some(bpm) = self.tempo_change.take() {
            for track in &mut self.tracks {
                if track.sequence.is_none() {
                    track.command(Message::Tempo(bpm))?;
                }
            }
        }
        let tick_scale = if self.clock.clip_ticks { 1 } else { 4 };
        let was_playing = self.clock.transport == Transport::Playing;
        #[cfg(feature = "phrases")]
        let (time, source, mut begin) = (self.clock.live, self.clock.source, 0);
        self.clock.advance(FRAMES, |frame, tick, pulse| {
            let tick = tick.wrapping_mul(tick_scale);
            let mut entering = false;
            if pulse != Pulse::Shuffled
                && tick.is_multiple_of(128)
                && let Some(performance) = &mut self.performance
            {
                if performance.at_song_end() {
                    #[cfg(feature = "phrases")]
                    render_live(&mut self.tracks, time, source, begin..frame)?;
                    for track in &mut self.tracks {
                        track.command_at(frame, Message::Stop)?;
                    }
                    return Ok(ControlFlow::Break(()));
                }
                let current = requested_scene(&self.tracks, &self.bank_nodes);
                performance.player.verify_active(&performance.jam, current);
                let region = performance.loop_bars();
                let manual = performance
                    .jam
                    .pending(performance.player.progress)
                    .is_some();
                let scene = performance
                    .player
                    .downbeat_in(&performance.jam, region, || current);
                if let Some(scene) = scene {
                    performance.selection_intent = self.selection_intent;
                    apply_scene(&mut self.tracks, scene, false);
                }
                let progress = &performance.player.progress;
                if progress.playing_take {
                    performance.selection_intent = self.selection_intent;
                }
                if progress.recording {
                    let sounding = scene.unwrap_or(current);
                    if let Some(events) = performance
                        .capture
                        .as_mut()
                        .and_then(alloc::sync::Arc::get_mut)
                    {
                        if let Some(previous) = &performance.previous_bar {
                            if scene.is_none() {
                                for (old, now) in previous.lanes().iter().zip(sounding.lanes()) {
                                    if old.slot != now.slot {
                                        events.edit_launch(
                                            progress.take_bar,
                                            now.node,
                                            Some(now.slot),
                                        );
                                    }
                                }
                            }
                        } else {
                            for (node, probe) in &self.controls {
                                if let Some(bass) =
                                    probe.borrow().snapshot.get::<wavegraph_303::Performance>()
                                {
                                    events.initial(*node, bass.base());
                                }
                            }
                        }
                    }
                    performance.previous_bar = Some(sounding);
                }
                if performance.follow_take
                    && progress.playing_take
                    && !manual
                    && progress.take_bar.saturating_add(1)
                        == region.bounds(performance.jam.song.take.bars).0
                {
                    entering = true;
                    locate_banks(
                        &mut self.tracks,
                        &self.bank_nodes,
                        &performance.jam.song,
                        &performance.events.events,
                        progress.take_bar,
                        frame,
                    )?;
                } else if progress.playing_take && !manual {
                    for launch in performance.events.events.launches_at(progress.take_bar) {
                        if let Some(bank) = self.tracks[usize::from(launch.node)]
                            .sequence
                            .as_mut()
                            .and_then(|s| s.bank.as_mut())
                        {
                            bank.select(launch.slot);
                        }
                    }
                }
                performance.follow();
                if !performance.jam.recording && performance.capture.is_some() {
                    performance.finish_capture();
                }
            }
            // Render all earlier loop events and commit any replacement
            // on this very sample before allowing the pattern to sound.
            #[cfg(feature = "phrases")]
            {
                let end = frame.saturating_add(1);
                render_live(&mut self.tracks, time, source, begin..end)?;
                begin = end;
            }
            if let Some(p) = &self.performance
                && pulse != Pulse::Shuffled
                && p.player.progress.playing_take
                && !p.jam.recording
            {
                let at = crate::sequencer::performance_events::take_tick(
                    p.player.progress.take_bar,
                    tick,
                );
                p.events.events.settings_at(at, entering, |node, setting| {
                    self.tracks[usize::from(node)].command_at(
                        frame,
                        Message::Instrument(wavegraph_instrument::Message::Set(
                            setting.catalog_setting().expect("recorded 303 parameter"),
                        )),
                    )
                })?;
            }
            for track in &mut self.tracks {
                let Some(sequence) = &mut track.sequence else {
                    continue;
                };
                let mut full = false;
                let mut emit = |message| {
                    #[cfg(feature = "phrases")]
                    if track.live.active() {
                        return;
                    }
                    full |= push_event(
                        &mut track.events,
                        Event {
                            frame,
                            port: 0,
                            message,
                        },
                    )
                    .is_err();
                };
                if let Some(bank) = &mut sequence.bank {
                    if tick.is_multiple_of(16) {
                        bank.shuffle = bank.requested_shuffle;
                    }
                    if pulse == Pulse::Both || (pulse == Pulse::Shuffled) == bank.shuffle {
                        bank.tick(tick, &mut emit);
                    }
                } else if pulse == Pulse::Shuffled {
                    continue;
                } else if tick.is_multiple_of(8) {
                    sequence.step(tick / 8, &mut emit);
                } else if tick % 8 == 4 {
                    sequence.release(tick / 8, &mut emit);
                }
                if full {
                    return Err(invalid("pattern event capacity exceeded"));
                }
            }
            Ok(ControlFlow::Continue(()))
        })?;
        #[cfg(feature = "phrases")]
        if self.clock.transport == Transport::Playing {
            render_live(&mut self.tracks, time, source, begin..FRAMES)?;
            self.clock.live.advance(FRAMES, source);
        }
        if was_playing && self.clock.transport == Transport::Stopped {
            self.sync_arrangement(true);
        }
        for &(source, strip) in &self.clip_strips {
            let [source, strip] = self
                .tracks
                .get_disjoint_mut([source, strip])
                .map_err(invalid)?;
            for &event in &source.events {
                if matches!(
                    event.message,
                    Message::ClipControl(20, _) | Message::EndClip
                ) {
                    push_event(&mut strip.events, event)?;
                }
            }
        }
        let events: heapless::Vec<_, MAX_NODES> =
            self.tracks.iter().map(|t| t.events.as_slice()).collect();
        self.patch
            .render(&mut Software, &mut self.buffers, &events, |_, event| {
                Err(event)
            })
            .map_err(dsp_error)?;
        let [left, right] = self.outputs.map(|bus| &self.buffers[bus]);
        for ((dst, l), r) in output.iter_mut().zip(left).zip(right) {
            *dst = [l.inner(), r.inner()];
        }
        Ok(())
    }
}

fn requested_scene(tracks: &[Track], nodes: &[u8]) -> crate::Scene {
    crate::Scene::new(nodes.iter().map(|&node| {
        let bank = tracks[usize::from(node)]
            .sequence
            .as_ref()
            .and_then(|s| s.bank.as_ref())
            .expect("bound bank");
        let (slot, enabled) = bank.selection();
        crate::SceneLane {
            node,
            slot,
            enabled,
        }
    }))
    .expect("unique bound banks fit the graph")
}

/// On a held bar, a four-bar clip may already be several bars into its phrase.
/// Count from the last change of each lane, including launches before START.
fn locate_banks(
    tracks: &mut [Track],
    nodes: &[u8],
    song: &crate::Arrangement,
    events: &crate::TakeEvents,
    bar: u8,
    frame: usize,
) -> io::Result<()> {
    for &node in nodes {
        let track = &mut tracks[usize::from(node)];
        let bank = track
            .sequence
            .as_mut()
            .and_then(|s| s.bank.as_mut())
            .expect("bound bank");
        let Some((lane, since)) = events.lane_at(song, bar, node) else {
            continue;
        };
        bank.select(lane.slot);
        bank.enable(lane.enabled);
        let mut result = Ok(());
        bank.locate(bar.saturating_sub(since), |message| {
            #[cfg(feature = "phrases")]
            if track.live.active() {
                return;
            }
            if result.is_ok() {
                result = push_event(
                    &mut track.events,
                    Event {
                        frame,
                        port: 0,
                        message,
                    },
                );
            }
        });
        result?;
    }
    Ok(())
}

fn apply_scene(tracks: &mut [Track], scene: crate::Scene, stopped: bool) {
    for lane in scene.lanes() {
        let bank = tracks[usize::from(lane.node)]
            .sequence
            .as_mut()
            .and_then(|s| s.bank.as_mut())
            .expect("validated scene lane");
        bank.enable(lane.enabled);
        bank.select(lane.slot);
        if stopped {
            bank.reset(|_| {});
        }
    }
}

/// Which lanes advance on a clock edge. The shared eighth always reaches both.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Pulse {
    Straight,
    Shuffled,
    Both,
}

/// The straight audio clock also locates sub-tick events for shuffled banks.
/// Latch settings at the shared eighth so a live edit never replays a clip tick.
struct Clock {
    #[cfg(feature = "phrases")]
    live: crate::live::Timeline,
    source: wavegraph_sequencer::Clock,
    shuffle: wavegraph_sequencer::Shuffle,
    pair_shuffle: wavegraph_sequencer::Shuffle,
    next_shuffled: u8,
    tick: u64,
    subdivision: u8,
    clip_ticks: bool,
    transport: Transport,
    run: u32,
}

impl Clock {
    fn new(rate: u32, bpm: u16) -> Self {
        let mut source = wavegraph_sequencer::Clock::new(rate, 1);
        source.set_tempo(bpm);
        Self {
            #[cfg(feature = "phrases")]
            live: crate::live::Timeline::default(),
            source,
            tick: 0,
            subdivision: 0,
            shuffle: wavegraph_sequencer::Shuffle::default(),
            pair_shuffle: wavegraph_sequencer::Shuffle::default(),
            next_shuffled: 1,
            clip_ticks: false,
            transport: Transport::Stopped,
            run: 0,
        }
    }

    fn restart(&mut self) {
        self.transport = Transport::Playing;
        self.run = self.run.wrapping_add(if self.run & 1 == 0 { 1 } else { 2 });
        self.source.restart();
        #[cfg(feature = "phrases")]
        {
            self.live = crate::live::Timeline::default();
        }
        self.tick = 0;
        self.subdivision = 0;
    }

    fn stop(&mut self) {
        #[cfg(feature = "phrases")]
        {
            self.live = crate::live::Timeline::default();
        }
        self.transport = Transport::Stopped;
        self.run = self.run.wrapping_add(if self.run & 1 == 0 { 2 } else { 1 });
    }

    fn step(&self) -> u64 {
        let last = self.tick.saturating_sub(1);
        if self.clip_ticks { last / 8 } else { last / 2 }
    }

    fn advance(
        &mut self,
        frames: usize,
        mut edge: impl FnMut(usize, u64, Pulse) -> io::Result<ControlFlow<()>>,
    ) -> io::Result<()> {
        if self.transport == Transport::Playing {
            let mut frame = 0;
            while frame < frames {
                if self.source.take_tick() {
                    if self.clip_ticks || self.subdivision == 0 {
                        let pair_start = self.tick.is_multiple_of(16);
                        if pair_start {
                            self.pair_shuffle = self.shuffle;
                            self.next_shuffled = 1;
                        }
                        let pulse =
                            if !self.clip_ticks || pair_start || self.pair_shuffle.amount() == 0 {
                                Pulse::Both
                            } else {
                                Pulse::Straight
                            };
                        if edge(frame, self.tick, pulse)?.is_break() {
                            self.stop();
                            return Ok(());
                        }
                        self.tick = self.tick.wrapping_add(1);
                    }
                    self.subdivision = self.subdivision.wrapping_add(1) & 3;
                }
                let mut span = frames.saturating_sub(frame);
                if self.clip_ticks && self.pair_shuffle.amount() != 0 {
                    let straight = self.tick.wrapping_sub(1);
                    let relative = (straight & 15) as u8;
                    if let Some(wait) =
                        self.pair_shuffle
                            .frames_until(&self.source, relative, self.next_shuffled)
                    {
                        if wait == 0 {
                            let tick = (straight & !15) | u64::from(self.next_shuffled);
                            self.next_shuffled = self.next_shuffled.saturating_add(1);
                            if edge(frame, tick, Pulse::Shuffled)?.is_break() {
                                self.stop();
                                return Ok(());
                            }
                            continue;
                        }
                        span = span.min(wait);
                    }
                }
                frame = frame.saturating_add(self.source.advance(span));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Inputs and expected results are fixed test fixtures."
)]
mod tests {
    use super::*;

    #[test]
    fn an_edited_step_reaches_the_clock_and_its_routed_meter() {
        let source = "node kick tr808 steps=-
gain silence kick.out 0
node desk mixer4 levels=0,0,0,0
connect silence.out desk.a
connect kick.out desk.b
connect silence.out desk.c
connect silence.out desk.d
output left desk.dry
output right desk.dry";
        with_renderer(compile(source).unwrap(), 122, |renderer, graph| {
            use crate::telemetry::{PeakLevel, SignalTap};
            let patterns = renderer.patterns();
            let pattern = &patterns[0];
            assert_eq!(pattern.alias, "kick");
            let strike = Step::from_slice(&[Note {
                number: 36,
                velocity: 120,
            }])
            .unwrap();
            pattern.validate(0, &strike)?;
            assert!(pattern.validate(1, &strike).is_err());
            renderer.set_step(pattern.node, 0, 0, strike, 0);
            let mut block = [[-1; 2]; FRAMES];
            renderer.render(&[MidiCommand::Play], &mut block)?;
            assert_eq!(renderer.playhead(), Some(0));
            let desk = graph.node("desk").unwrap().id;
            let plan = Plan::new(&graph, &[])?;
            let mut frame = renderer.observation_buffer(&plan);
            renderer.measure(&plan, &block, &mut frame);
            for port in 0..4 {
                let tap = SignalTap::Inlet { node: desk, port };
                let peak = frame.measurements.peak(tap).unwrap();
                let samples = &frame.taps.iter().find(|p| p.tap == tap).unwrap().samples;
                if port == 1 {
                    assert!(peak.maximum() > 0.0);
                    assert!(samples.iter().any(|&s| s != 0));
                } else {
                    assert_eq!(peak, PeakLevel::Mono(0.0));
                    assert!(samples.iter().all(|&s| s == 0));
                }
            }
            assert!(block.iter().all(|frame| *frame == [0, 0]));
            renderer.render(&[MidiCommand::Stop], &mut block)?;
            assert_eq!(renderer.playhead(), None);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_909_subpatch_routes_live_midi_on_its_assigned_channel() -> io::Result<()> {
        let source = "patch Drums
            node kit tr909 ch=10
            outlet mix kit.out
            outlet key kit.kick
        end
        node drums Drums
        output left drums.mix
        output right drums.key";
        let hit = |ch, note| MidiCommand::NoteOn {
            channel: Channel::new(ch).unwrap(),
            note,
            velocity: 110,
        };
        with_renderer(compile(source)?, 122, |renderer, _| {
            let mut block = [[0; 2]; FRAMES];
            renderer.render(&[hit(4, 36), hit(10, 49)], &mut block)?;
            assert_eq!(block, [[0; 2]; FRAMES]);
            renderer.render(&[hit(10, 40)], &mut block)?;
            assert!(block.iter().any(|frame| frame[0] != 0));
            assert!(block.iter().all(|frame| frame[1] == 0));
            renderer.render(&[hit(10, 35)], &mut block)?;
            assert!(block.iter().any(|frame| frame[1] != 0));
            Ok(())
        })
    }

    #[test]
    fn editing_a_ringing_909_snare_shortens_only_its_own_output() -> io::Result<()> {
        use wavegraph_909::{Setting, Voice as Drum};

        let source = "node first tr909 ch=4 decay=55
            node second tr909 ch=4 decay=55
            output left first.out
            output right second.out";
        for drum in Drum::ALL {
            with_renderer(compile(source)?, 122, |renderer, graph| {
                let hit = MidiCommand::NoteOn {
                    channel: Channel::new(4).unwrap(),
                    note: drum.midi_note(),
                    velocity: 110,
                };
                let mut block = [[0; 2]; FRAMES];
                renderer.render(&[hit], &mut block)?;
                assert!(block.iter().any(|frame| frame[0] != 0));
                assert!(block.iter().all(|frame| frame[0] == frame[1]));

                let second = graph.node("second").unwrap().id;
                let edit = Command::Instrument(
                    second,
                    wavegraph_instrument::Message::Set(Setting::SnareDecay(5).catalog_setting()),
                );
                renderer.render_commands([edit].into_iter(), &mut block)?;
                let mut energy = [0_u64; 2];
                for _ in 0..16 {
                    for [left, right] in block {
                        if drum != Drum::Snare {
                            assert_eq!(left, right, "{drum:?}");
                        }
                        energy[0] = energy[0].saturating_add(u64::from(left.unsigned_abs()));
                        energy[1] = energy[1].saturating_add(u64::from(right.unsigned_abs()));
                    }
                    renderer.render(&[], &mut block)?;
                }
                if drum == Drum::Snare {
                    assert!(energy[1] < energy[0], "the second kit has the shorter tail");
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn bytecode_outputs_and_midi_bindings_determine_the_rendered_pcm() {
        let source = "node kick tr808 ch=3\ngain muted kick.out 0\noutput left kick.out\noutput right muted.out";
        let strike = |ch| MidiCommand::NoteOn {
            channel: Channel::new(ch).unwrap(),
            note: 36,
            velocity: 120,
        };
        with_renderer(compile(source).unwrap(), 122, |renderer, graph| {
            let mut block = [[-1; 2]; FRAMES];
            renderer.render(&[strike(4)], &mut block)?;
            assert!(block.iter().all(|frame| *frame == [0, 0]));
            renderer.render(&[strike(3)], &mut block)?;
            assert!(block.iter().any(|frame| frame[0] != 0));
            assert!(block.iter().all(|frame| frame[1] == 0));
            assert!(Plan::new(&graph, &[])?.taps().is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn rapid_transport_toggles_follow_command_order_and_preserve_phase() -> io::Result<()> {
        use Command::ToggleTransport;

        let patch =
            compile("node acid tb303 steps=48\noutput left acid.out\noutput right acid.out")?;
        with_renderer(patch, 300, |renderer, _| {
            let mut block = [[0; 2]; FRAMES];
            renderer.render_commands([ToggleTransport, ToggleTransport].into_iter(), &mut block)?;
            assert_eq!(renderer.paused_step(), Some(0));
            assert_eq!(block, [[0; 2]; FRAMES]);

            renderer.render_commands([ToggleTransport].into_iter(), &mut block)?;
            for _ in 1..70 {
                renderer.render(&[], &mut block)?;
            }
            assert_eq!(renderer.playhead(), Some(4));
            let position = (renderer.clock.tick, renderer.clock.source.phase());
            renderer.render_commands(
                [ToggleTransport, ToggleTransport, ToggleTransport].into_iter(),
                &mut block,
            )?;
            assert_eq!(renderer.paused_step(), Some(4));
            assert_eq!(
                (renderer.clock.tick, renderer.clock.source.phase()),
                position
            );
            renderer.render_commands([ToggleTransport].into_iter(), &mut block)?;
            assert_eq!(renderer.playhead(), Some(4));
            Ok(())
        })
    }

    #[test]
    fn factory_clip_onset_uses_its_tick_inside_the_audio_block() -> io::Result<()> {
        let note = Note {
            number: 36,
            velocity: 116,
        };
        let mut clip = PatternClip {
            steps: vec![Step::new(); 16],
            slide: vec![false; 16],
            events: vec![crate::ClipEvent {
                tick: 1,
                message: MidiMessage::On(note),
            }],
        };
        clip.steps[0]
            .push(note)
            .map_err(|_| invalid("test step full"))?;
        let patch =
            compile("node bass tb303 steps=60!\noutput left bass.out\noutput right bass.out")?;
        with_renderer(patch, 120, |renderer, graph| {
            renderer.install_banks(vec![(0, vec![clip])], &graph)?;
            let mut block = [[0; 2]; FRAMES];
            // 44,100 * 60 / (120 * 32) = 689.0625. The first tick after
            // the downbeat falls on frame 690, 50 frames into the sixth block.
            renderer.render(&[MidiCommand::Play], &mut block)?;
            assert!(block.iter().all(|s| *s == [0, 0]));
            for _ in 1..5 {
                renderer.render(&[], &mut block)?;
                assert!(block.iter().all(|s| *s == [0, 0]));
            }
            let before_pause = (
                renderer.clock.tick,
                renderer.clock.source.phase(),
                renderer.slot_positions(),
            );
            renderer.render_commands([Command::Pause(true)].into_iter(), &mut block)?;
            for _ in 0..48 {
                renderer.render(&[], &mut block)?;
                assert_eq!(renderer.playhead(), None);
                assert_eq!(renderer.paused_step(), Some(0));
            }
            assert_eq!(
                (
                    renderer.clock.tick,
                    renderer.clock.source.phase(),
                    renderer.slot_positions()
                ),
                before_pause
            );
            renderer.render_commands([Command::Pause(false)].into_iter(), &mut block)?;
            assert!(
                renderer.tracks[0]
                    .events
                    .iter()
                    .any(|e| e.frame == 50 && e.message == Message::Midi(MidiMessage::On(note)))
            );
            assert!(block[..50].iter().all(|s| *s == [0, 0]));
            assert!(block[50..].iter().any(|s| *s != [0, 0]));
            renderer.render_commands([Command::Pause(true)].into_iter(), &mut block)?;
            assert!(
                renderer.tracks[0]
                    .events
                    .iter()
                    .any(|e| e.frame == 0
                        && e.message == Message::Midi(MidiMessage::Off(note.number)))
            );
            renderer.render_commands([Command::Pause(false)].into_iter(), &mut block)?;
            assert!(
                renderer.tracks[0]
                    .events
                    .iter()
                    .all(|e| e.message != Message::Midi(MidiMessage::On(note)))
            );
            Ok(())
        })
    }

    #[test]
    fn amount_changes_latch_at_the_shared_eighth_without_replaying_ticks() -> io::Result<()> {
        let mut clock = Clock::new(44_100, 300);
        clock.clip_ticks = true;
        clock.shuffle = wavegraph_sequencer::Shuffle::new(100).expect("full triplet shuffle");
        clock.restart();
        let mut straight = Vec::new();
        let mut shuffled = Vec::new();
        // Turn down shuffle during the delayed sixteenth. All remaining clip
        // events in that eighth use the old setting before the paths rejoin.
        for block in 0..50 {
            if block == 20 {
                clock.shuffle = wavegraph_sequencer::Shuffle::default();
            }
            clock.advance(FRAMES, |frame, tick, pulse| {
                let onset = (tick, frame + block * FRAMES);
                if pulse != Pulse::Shuffled {
                    straight.push(onset);
                }
                if pulse != Pulse::Straight {
                    shuffled.push(onset);
                }
                Ok(ControlFlow::Continue(()))
            })?;
        }
        assert_eq!(straight.len(), shuffled.len());
        assert_eq!(straight[8], (8, 2205));
        assert_eq!(shuffled[8], (8, 2940));
        assert_eq!(shuffled[16..], straight[16..]);
        assert!(shuffled.iter().map(|e| e.0).eq(0..shuffled.len() as u64));
        Ok(())
    }

    #[test]
    fn shuffle_routes_off_grid_notes_slides_and_releases_across_an_odd_loop() -> io::Result<()> {
        let patch = compile(
            "node first tb303\nnode second tb303\noutput left first.out\noutput right second.out",
        )?;
        let note = |number| Note {
            number,
            velocity: 110,
        };
        let mut clip = PatternClip {
            steps: vec![Step::new(); 3],
            slide: vec![false; 3],
            events: vec![
                crate::ClipEvent {
                    tick: 1,
                    message: MidiMessage::On(note(42)),
                },
                crate::ClipEvent {
                    tick: 8,
                    message: MidiMessage::Control(102, 127),
                },
                crate::ClipEvent {
                    tick: 9,
                    message: MidiMessage::On(note(47)),
                },
                crate::ClipEvent {
                    tick: 14,
                    message: MidiMessage::Off(47),
                },
            ],
        };
        clip.steps[0]
            .push(note(42))
            .map_err(|_| invalid("test step full"))?;
        clip.steps[1]
            .push(note(47))
            .map_err(|_| invalid("test step full"))?;
        with_renderer(patch, 300, |renderer, graph| {
            renderer.install_banks(vec![(0, vec![clip.clone()]), (1, vec![clip])], &graph)?;
            let mut samples = [[0; 2]; FRAMES];
            let mut times = [Vec::new(), Vec::new()];
            for block in 0..90 {
                if block == 0 {
                    renderer.render_commands(
                        [
                            Command::TrackShuffle(1, true),
                            Command::ShuffleAmount(wavegraph_sequencer::Shuffle::new(100).unwrap()),
                            Command::Midi(MidiCommand::Play),
                        ]
                        .into_iter(),
                        &mut samples,
                    )?;
                } else {
                    renderer.render(&[], &mut samples)?;
                }
                for (index, lane) in times.iter_mut().enumerate() {
                    for e in &renderer.tracks[index].events {
                        if matches!(
                            e.message,
                            Message::Midi(MidiMessage::On(_) | MidiMessage::Off(_))
                                | Message::Slide(_)
                                | Message::ClipControl(102, 127)
                        ) {
                            lane.push((block * FRAMES + e.frame, e.message));
                        }
                    }
                }
            }
            // The second pass starts at tick 24, halfway through a global eighth.
            // Cursor wrap cannot reset the shuffle phase or leave a slide hanging.
            let messages = [
                Message::Midi(MidiMessage::On(note(42))),
                Message::ClipControl(102, 127),
                Message::Slide(note(47)),
                Message::Midi(MidiMessage::Off(47)),
            ];
            for (lane, frames) in times.iter().zip([
                [276, 2205, 2481, 3859, 6891, 8820, 9096, 10474],
                [368, 2940, 3124, 4043, 7534, 8820, 9188, 11025],
            ]) {
                let expected = frames
                    .into_iter()
                    .zip(messages.into_iter().cycle())
                    .collect::<Vec<_>>();
                assert_eq!(*lane, expected);
            }
            Ok(())
        })
    }

    #[test]
    fn live_muffler_detents_match_the_patch_and_produce_three_distinct_signals() -> io::Result<()> {
        let mut signals = Vec::new();
        for (value, setting) in [(0, "off"), (64, "1"), (127, "2")] {
            let params = "wave=square cutoff=4000 accent=1";
            let patch = format!(
                "node live tb303 ch=1 {params}\nnode fixed tb303 ch=2 {params} muffler={setting}\noutput left live.out\noutput right fixed.out"
            );
            signals.push(with_renderer(compile(&patch)?, 122, |renderer, _| {
                let mut block = [[0; 2]; FRAMES];
                renderer.render(
                    &[MidiCommand::ControlChange {
                        channel: Channel::new(1)?,
                        controller: 18,
                        value,
                    }],
                    &mut block,
                )?;
                let strike = |ch| {
                    Ok::<_, io::Error>(MidiCommand::NoteOn {
                        channel: Channel::new(ch)?,
                        note: 48,
                        velocity: 127,
                    })
                };
                renderer.render(&[strike(1)?, strike(2)?], &mut block)?;
                let mut signal = Vec::new();
                for _ in 0..8 {
                    assert!(block.iter().all(|[l, r]| l == r), "Muffler {setting}");
                    signal.extend(block.map(|[l, _]| l));
                    renderer.render(&[], &mut block)?;
                }
                Ok(signal)
            })?);
        }
        assert_ne!(signals[0], signals[1]);
        assert_ne!(signals[1], signals[2]);
        assert_ne!(signals[0], signals[2]);
        Ok(())
    }

    #[test]
    fn a_slot_chosen_while_paused_launches_on_the_original_downbeat() -> io::Result<()> {
        let patch =
            compile("node bass tb303 steps=48\noutput left bass.out\noutput right bass.out")?;
        let clip = PatternClip {
            steps: vec![Step::new(); 16],
            slide: vec![false; 16],
            events: Vec::new(),
        };
        with_renderer(patch, 300, |renderer, graph| {
            renderer.install_banks(vec![(0, vec![clip.clone(), clip])], &graph)?;
            let mut block = [[0; 2]; FRAMES];
            renderer.render(&[MidiCommand::Play], &mut block)?;
            for _ in 1..70 {
                renderer.render(&[], &mut block)?;
            }
            assert_eq!(renderer.playhead(), Some(4));
            renderer.render_commands(
                [
                    Command::Pause(true),
                    Command::Select {
                        node: 0,
                        slot: 1,
                        intent: 1,
                    },
                ]
                .into_iter(),
                &mut block,
            )?;
            for _ in 0..80 {
                renderer.render(&[], &mut block)?;
            }
            assert_eq!(renderer.paused_step(), Some(4));
            let position = |renderer: &Renderer<'_, '_>| renderer.slot_positions()[0].1;
            assert_eq!(position(renderer), crate::SlotPlayback { slot: 0, step: 4 });
            renderer.render_commands([Command::Pause(false)].into_iter(), &mut block)?;
            for _ in 0..220 {
                if position(renderer).slot == 1 {
                    break;
                }
                renderer.render(&[], &mut block)?;
            }
            assert_eq!(renderer.playhead(), Some(16));
            assert_eq!(position(renderer), crate::SlotPlayback { slot: 1, step: 0 });
            renderer.render(&[MidiCommand::Play], &mut block)?;
            assert_eq!(renderer.playhead(), Some(0));
            assert_eq!(position(renderer), crate::SlotPlayback { slot: 1, step: 0 });
            Ok(())
        })
    }

    #[test]
    fn bass_line_knobs_reach_their_sound_parameters() -> io::Result<()> {
        // Play two 303s into separate channels. One gets a live CC; the other
        // gets the equivalent patch setting. Accent needs an accented note,
        // while decay controls the envelope on an unaccented note.
        for (cc, value, played, reference) in [
            (104, 0, "36", "steps=24"),
            (104, 127, "36", "steps=48"),
            (74, 127, "36", "steps=36 cutoff=8000"),
            (71, 127, "36", "steps=36 resonance=1"),
            (12, 127, "36", "steps=36 env=6"),
            (75, 127, "36", "steps=36 decay=2"),
            (16, 127, "36!", "steps=36! accent=1"),
        ] {
            let patch = format!(
                "node live tb303 ch=1 steps={played}\nnode fixed tb303 {reference}\n\
                 output left live.out\noutput right fixed.out"
            );
            let command = MidiCommand::ControlChange {
                channel: Channel::new(1)?,
                controller: cc,
                value,
            };
            for commands in [&[MidiCommand::Play][..], &[MidiCommand::Play, command][..]] {
                with_renderer(compile(&patch)?, 122, |renderer, _| {
                    let mut block = [[0; 2]; FRAMES];
                    renderer.render(commands, &mut block)?;
                    let equal = block.iter().all(|[left, right]| left == right);
                    assert_eq!(equal, commands.len() == 2, "CC {cc} value {value}");
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    #[test]
    fn standalone_instance_wiring_preserves_the_graph_alias() -> io::Result<()> {
        let source = "node tb303_1 tb303 instance=tb303.2 ch=1
output left tb303.2.out
output right tb303_1.out";
        with_renderer(compile(source)?, 122, |renderer, graph| {
            assert!(renderer.bindings.is_empty());
            assert_eq!(graph.nodes[0].alias, "tb303_1");
            assert_eq!(graph.outputs, [0, 0]);
            Ok(())
        })
    }

    #[test]
    fn legacy_bank_routes_to_its_direct_strip_and_respects_claimed_strips() -> io::Result<()> {
        // Old patches can fan a 303 out to multiple strips. In a mixed rack
        // the track declaration reserves its strip for its own automation.
        let source = "node old tb303
node lead tb303 track=1 instance=tb303.1 strip=reserved mix=desk.c
node direct strip
node reserved strip
connect old.out direct.in
connect tb303.1.out direct.key
connect old.out reserved.in
connect tb303.1.out reserved.key
node desk mixer4
connect direct.out desk.a
connect direct.out desk.b
connect reserved.out desk.c
connect direct.out desk.d
output left desk.dry
output right desk.dry";
        with_renderer(compile(source)?, 122, |renderer, graph| {
            let old = graph.node("old").expect("legacy voice").id;
            let direct = graph.node("direct").expect("legacy strip").id;
            let clip = PatternClip {
                steps: vec![Step::new(); 16],
                slide: vec![false; 16],
                events: Vec::new(),
            };
            renderer.install_banks(vec![(old, vec![clip])], &graph)?;
            let mut routes = vec![(usize::from(old), usize::from(direct))];
            if cfg!(feature = "phrases") {
                let lead = graph.node("lead").expect("bound voice").id;
                let reserved = graph.node("reserved").expect("bound strip").id;
                routes.insert(0, (usize::from(lead), usize::from(reserved)));
            }
            assert_eq!(renderer.clip_strips, routes);
            Ok(())
        })
    }

    #[test]
    fn gain_before_strip_preserves_clip_cc20_and_release_on_the_bound_strip() -> io::Result<()> {
        // Both Saturators hear identical samples. Only the track's own strip
        // gets the clip's CC20, even when a different strip is wired directly.
        let source = "node bass tb303 track=1 instance=tb303.1 strip=own mix=desk.c
gain pad tb303.1.out 128
node other strip slot1=saturator
node own strip slot1=saturator
connect pad.out own.in
connect tb303.1.out own.key
connect tb303.1.out other.in
connect tb303.1.out other.key
node desk mixer4
connect other.out desk.a
connect other.out desk.b
connect own.out desk.c
connect other.out desk.d
output left own.out
output right other.out";
        with_renderer(compile(source)?, 300, |renderer, graph| {
            let clip = PatternClip {
                steps: vec![Step::new(); 16],
                slide: vec![false; 16],
                events: vec![
                    crate::ClipEvent {
                        tick: 0,
                        message: MidiMessage::On(Note {
                            number: 48,
                            velocity: 127,
                        }),
                    },
                    crate::ClipEvent {
                        tick: 1,
                        message: MidiMessage::Control(20, 127),
                    },
                ],
            };
            let bass = graph.node("bass").unwrap().id;
            let own = usize::from(graph.node("own").unwrap().id);
            let other = usize::from(graph.node("other").unwrap().id);
            renderer.install_banks(vec![(bass, vec![clip])], &graph)?;
            let mut block = [[0; 2]; FRAMES];
            renderer.render(&[MidiCommand::Play], &mut block)?;
            renderer.render(&[], &mut block)?;
            assert!(block.iter().all(|[l, r]| l == r));
            renderer.render(&[], &mut block)?;
            let shape = Message::ClipControl(20, 127);
            let event = renderer.tracks[own]
                .events
                .iter()
                .find(|e| e.message == shape)
                .expect("the musical track delivers clip CC20 through the gain to its strip");
            assert_eq!(event.frame, 20);
            assert!(
                !renderer.tracks[other]
                    .events
                    .iter()
                    .any(|e| e.message == shape)
            );
            assert!(block[..20].iter().all(|[l, r]| l == r));
            assert!(block[20..].iter().any(|[l, r]| l != r));
            renderer.render(&[MidiCommand::Stop], &mut block)?;
            assert!(
                renderer.tracks[own]
                    .events
                    .iter()
                    .any(|e| e.message == Message::EndClip)
            );
            assert!(
                !renderer.tracks[other]
                    .events
                    .iter()
                    .any(|e| e.message == Message::EndClip)
            );
            renderer.render(&[], &mut block)?;
            assert!(block.iter().all(|[l, r]| l == r));
            Ok(())
        })
    }

    #[test]
    fn first_block_stop_overrides_autoplay_and_play_restarts_at_step_zero() {
        let source = "node kick tr808 steps=36!,-\noutput left kick.out\noutput right kick.out";
        with_renderer(compile(source).unwrap(), 122, |renderer, _| {
            let mut block = [[0; 2]; FRAMES];
            renderer.render(&[MidiCommand::Play, MidiCommand::Stop], &mut block)?;
            assert!(block.iter().all(|frame| *frame == [0, 0]));
            renderer.render(&[MidiCommand::Play], &mut block)?;
            assert!(block.iter().any(|frame| *frame != [0, 0]));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn renders_all_256_addressable_nodes_without_remote_discovery() {
        use core::fmt::Write as _;

        let mut source = String::new();
        for id in 0..=u8::MAX {
            writeln!(source, "node bass{id} tb303").unwrap();
        }
        source.push_str("output left bass0.out\noutput right bass255.out");
        with_renderer(compile(&source).unwrap(), 122, |renderer, graph| {
            assert_eq!(graph.nodes.len(), 256);
            assert_eq!(graph.outputs, [0, 255]);
            renderer.render(&[], &mut [[0; 2]; FRAMES])
        })
        .unwrap();
    }

    #[test]
    fn sequencer_keeps_fractional_sample_time_across_block_boundaries() {
        let mut clock = Clock::new(44_100, 122);
        clock.restart();
        let mut edges = Vec::new();
        for block in 0..500 {
            clock
                .advance(FRAMES, |offset, half, _| {
                    assert_eq!(half, edges.len() as u64);
                    edges.push(u64::try_from(block * FRAMES + offset).unwrap());
                    Ok(ControlFlow::Continue(()))
                })
                .unwrap();
        }
        assert!(edges.len() > 20);
        for (half, actual) in (0u64..).zip(edges) {
            assert_eq!(actual, (half * 44_100 * 60).div_ceil(122 * 8));
        }
    }

    #[test]
    fn arrangement_records_audible_launches_and_replays_on_the_same_clock() -> io::Result<()> {
        use crate::{Arrangement, ClipEvent, Scene, SceneLane};
        let clip = |number| {
            let note = Note {
                number,
                velocity: 100,
            };
            let mut steps = vec![Step::new(); 16];
            steps[0].push(note).unwrap();
            PatternClip {
                steps,
                slide: vec![false; 16],
                events: vec![
                    ClipEvent {
                        tick: 0,
                        message: MidiMessage::On(note),
                    },
                    ClipEvent {
                        tick: 4,
                        message: MidiMessage::Off(number),
                    },
                ],
            }
        };
        with_renderer(
            compile("node acid tb303\noutput left acid.out\noutput right acid.out")?,
            300,
            |renderer, graph| {
                renderer.install_banks(vec![(0, (36..40).map(clip).collect())], &graph)?;
                let scenes = core::array::from_fn(|slot| {
                    Scene::new([SceneLane {
                        node: 0,
                        slot: u8::try_from(slot).unwrap(),
                        enabled: true,
                    }])
                    .unwrap()
                });
                let song = Arrangement::new(scenes, scenes[0]);
                let mut samples = [[0; 2]; FRAMES];
                renderer.render_commands(
                    [
                        Command::Arrangement(1, song),
                        Command::RecordTake {
                            intent: 1,
                            release_loop: false,
                            buffer: Default::default(),
                        },
                    ]
                    .into_iter(),
                    &mut samples,
                )?;
                assert_eq!(renderer.playhead(), Some(0));
                assert!(renderer.arrangement_playback().unwrap().progress.recording);
                renderer.render_commands(
                    [Command::LaunchScene(1, 1), Command::LaunchScene(3, 2)].into_iter(),
                    &mut samples,
                )?;
                while renderer.clock.tick <= 128 {
                    renderer.render(&[], &mut samples)?;
                }
                renderer.render_commands(
                    [Command::RecordTake {
                        intent: 2,
                        release_loop: false,
                        buffer: Default::default(),
                    }]
                    .into_iter(),
                    &mut samples,
                )?;
                let state = renderer.arrangement_playback().unwrap();
                let take = state.progress.take().unwrap();
                assert_eq!(take.initial, scenes[0]);
                assert_eq!(take.bars, 2);
                assert_eq!((take.launch(0), take.launch(1)), (None, Some(3)));
                assert!(!state.recording);
                renderer.render_commands(
                    [Command::ToggleTake, Command::ToggleTake].into_iter(),
                    &mut samples,
                )?;
                assert!(!renderer.arrangement_playback().unwrap().locked);
                renderer.render_commands(
                    [
                        Command::LockTake(true),
                        Command::Midi(MidiCommand::Stop),
                        Command::Midi(MidiCommand::Play),
                    ]
                    .into_iter(),
                    &mut samples,
                )?;
                assert_eq!(renderer.slot_positions()[0].1.slot, 0);
                assert!(
                    renderer
                        .arrangement_playback()
                        .unwrap()
                        .progress
                        .playing_take
                );
                let paused = renderer.arrangement_playback();
                renderer.render_commands([Command::Pause(true)].into_iter(), &mut samples)?;
                for _ in 0..4 {
                    renderer.render(&[], &mut samples)?;
                }
                assert_eq!(renderer.arrangement_playback(), paused);
                renderer.render_commands([Command::Pause(false)].into_iter(), &mut samples)?;
                while renderer.clock.tick <= 128 {
                    renderer.render(&[], &mut samples)?;
                }
                assert_eq!(renderer.slot_positions()[0].1.slot, 3);
                while renderer.clock.tick <= 256 {
                    renderer.render(&[], &mut samples)?;
                }
                assert_eq!(renderer.slot_positions()[0].1.slot, 0);
                Ok(())
            },
        )
    }

    #[test]
    fn clip_observations_include_every_bank_after_four() -> io::Result<()> {
        let mut source = String::new();
        for id in 0..6 {
            source.push_str(&format!("node bass{id} tb303\n"));
        }
        source.push_str("output left bass0.out\noutput right bass5.out");
        with_renderer(compile(&source)?, 122, |renderer, graph| {
            let banks = (0..6)
                .map(|node| {
                    (
                        node,
                        vec![PatternClip {
                            steps: vec![Step::new(); 16],
                            slide: vec![false; 16],
                            events: Vec::new(),
                        }],
                    )
                })
                .collect();
            renderer.install_banks(banks, &graph)?;
            renderer.render(&[MidiCommand::Play], &mut [[0; 2]; FRAMES])?;
            let positions = renderer.slot_positions();
            assert_eq!(positions.len(), 6);
            assert_eq!(positions[5], (5, crate::SlotPlayback { slot: 0, step: 0 }));
            Ok(())
        })
    }

    #[test]
    fn song_locators_repeat_the_middle_of_a_clip_and_loop_off_stops_on_time() -> io::Result<()> {
        use crate::{Arrangement, ClipEvent, Scene, SceneLane};
        use wavegraph_sequencer::song::LoopBars;
        let mut clip = PatternClip {
            steps: vec![Step::new(); 64],
            slide: vec![false; 64],
            events: Vec::new(),
        };
        for (bar, pitch) in (0u16..).zip([36, 40, 43, 48]) {
            let note = Note {
                number: pitch,
                velocity: 100,
            };
            assert!(clip.steps[usize::from(bar) * 16].push(note).is_ok());
            clip.events.push(ClipEvent {
                tick: bar * 128,
                message: MidiMessage::On(note),
            });
            clip.events.push(ClipEvent {
                tick: bar * 128 + 4,
                message: MidiMessage::Off(pitch),
            });
        }
        with_renderer(
            compile("node bass tb303\noutput left bass.out\noutput right bass.out")?,
            300,
            |renderer, graph| {
                renderer.install_banks(vec![(0, vec![clip])], &graph)?;
                let scene = Scene::new([SceneLane {
                    node: 0,
                    slot: 0,
                    enabled: true,
                }])?;
                let mut song = Arrangement::new([scene; 4], scene);
                song.take.bars = 3;
                let mut samples = [[0; 2]; FRAMES];
                renderer.render_commands(
                    [
                        Command::Arrangement(1, song),
                        Command::TakeLoop(LoopBars::new(2, 2)),
                        Command::FollowTake(true),
                        Command::Midi(MidiCommand::Play),
                    ]
                    .into_iter(),
                    &mut samples,
                )?;
                for boundary in [0, 128, 256] {
                    while renderer.clock.tick <= boundary {
                        assert!(renderer.clock.transport == Transport::Playing);
                        renderer.render(&[], &mut samples)?;
                    }
                    assert_eq!(
                        renderer.arrangement_playback().unwrap().progress.take_bar,
                        1
                    );
                    assert_eq!(renderer.slot_positions()[0].1.step, 16);
                    assert!(renderer.tracks[0].events.iter().any(
                        |e| matches!(e.message, Message::Midi(MidiMessage::On(n)) if n.number == 40)
                    ));
                }
                renderer.render_commands([Command::TakeLoop(None)].into_iter(), &mut samples)?;
                while renderer.clock.tick <= 384 {
                    assert!(renderer.clock.transport == Transport::Playing);
                    renderer.render(&[], &mut samples)?;
                }
                assert_eq!(
                    renderer.arrangement_playback().unwrap().progress.take_bar,
                    2
                );
                for _ in 0..=RATE as usize / FRAMES {
                    if renderer.clock.transport == Transport::Stopped {
                        break;
                    }
                    renderer.render(&[], &mut samples)?;
                }
                assert!(renderer.clock.transport == Transport::Stopped);
                let track = &renderer.tracks[0];
                assert!(
                    track
                        .events
                        .iter()
                        .any(|e| matches!(e.message, Message::Stop) && e.frame != 0)
                );
                assert!(
                    !track
                        .events
                        .iter()
                        .any(|e| matches!(e.message, Message::Midi(MidiMessage::On(_))))
                );
                renderer.render_commands([Command::ToggleTransport].into_iter(), &mut samples)?;
                assert_eq!(
                    renderer.arrangement_playback().unwrap().progress.take_bar,
                    0
                );
                assert_eq!(renderer.slot_positions()[0].1.step, 0);
                Ok(())
            },
        )
    }

    #[test]
    fn tempo_changes_keep_the_fraction_of_the_current_step() {
        with_renderer(
            compile("node kick tr808 steps=36\noutput left kick.out\noutput right kick.out")
                .unwrap(),
            120,
            |renderer, _| {
                let clock = &mut renderer.clock;
                clock.restart();
                let mut edges = Vec::new();
                clock.advance(2_205, |frame, edge, _| {
                    edges.push((frame, edge));
                    Ok(ControlFlow::Continue(()))
                })?;
                renderer.set_tempo(60);
                renderer.clock.advance(2_000, |frame, edge, _| {
                    edges.push((frame, edge));
                    Ok(ControlFlow::Continue(()))
                })?;
                // The half-step was 80% complete. The remaining 20% now takes
                // 1,102.5 samples at 60 BPM.
                assert_eq!(edges, [(0, 0), (1_103, 1)]);
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn the_3389_file_plays_through_its_mixer_and_stereo_returns() {
        let compiled = compile(include_str!("../patches/3389.wg")).unwrap();
        with_renderer(compiled, 122, |renderer, graph| {
            let mixer = graph.node("mixer").unwrap().midi_channel.unwrap();
            assert!(
                graph
                    .connections()
                    .unwrap()
                    .iter()
                    .any(|cord| cord.source.to_string() == "tr909.1.kick"
                        && cord.destination.to_string() == "strip1.key")
            );
            let level = |controller, value| MidiCommand::ControlChange {
                channel: mixer,
                controller,
                value,
            };
            let mut block = [[0; 2]; FRAMES];
            renderer.render(
                &[
                    MidiCommand::Play,
                    level(16, 0),
                    level(17, 0),
                    level(18, 0),
                    level(19, 0),
                ],
                &mut block,
            )?;
            assert!(block.iter().all(|frame| *frame == [0, 0]));
            renderer.render(&[level(16, 64)], &mut block)?;
            let mut audible = false;
            let mut stereo = false;
            for _ in 0..180 {
                renderer.render(&[], &mut block)?;
                audible |= block.iter().any(|frame| *frame != [0, 0]);
                stereo |= block.iter().any(|[left, right]| left != right);
            }
            assert!(
                audible,
                "the bass pattern should reach the master through strip 1"
            );
            assert!(
                stereo,
                "the patch pans its reverb and delay to different sides"
            );
            Ok(())
        })
        .unwrap();
    }
}

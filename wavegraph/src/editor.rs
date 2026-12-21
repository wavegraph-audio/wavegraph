//! Live pattern editing and output monitoring for an in-process instrument.
mod drums;
use crate::sequencer::performance_events::PublishedEvents;
use crate::{
    Arrangement, ArrangementPlayback, Control, MidiCommand, Note, Pattern, Scene, Step,
    TrackBinding, TrackId, Waveform, scope,
    telemetry::{Measurements, SignalTap, TapBlock},
};
use alloc::sync::Arc;
pub use drums::BankEdit;
use drums::DrumSlot;
use std::io;
use tokio::sync::watch;
use wavegraph_303::Performance as BassPerformance;
use wavegraph_909::Controls as DrumControls;
use wavegraph_audio::Block;
use wavegraph_compiler::Node;
use wavegraph_core::component::ComponentStore;
use wavegraph_instrument::{InstrumentDefinition, Message as Input, Setting, Snapshot};

/// Sounding slot and position of one bank in the last submitted audio block.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SlotPlayback {
    /// Zero-based bank slot.
    pub slot: u8,
    /// Zero-based sixteenth within the sounding clip.
    pub step: u8,
}

/// Meters and transport position from the most recently submitted PCM block.
/// Device buffering can place this ahead of the loudspeakers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub(crate) checkpoint: u64,
    /// Zero-based sixteenth since the last Start. Present while the transport plays.
    pub step: Option<u64>,
    /// Held sixteenth while the editor transport is paused.
    pub paused_step: Option<u64>,
    /// Absolute left and right master peaks, normalized to full scale.
    pub peaks: [f32; 2],
    /// Four pre-fader input peaks of the first mixer4, zero without a mixer.
    pub mixer_peaks: [f32; 4],
    /// Fraction of gain removed by the first master's compressor and limiter, excluding makeup.
    pub master_reduction: f32,
    /// Entity-keyed observations of the same submitted block.
    pub measurements: Measurements,
    /// Latest bar-quantized scene and performance recording feedback.
    pub arrangement: Option<ArrangementPlayback>,
    pub(crate) take_events: Option<PublishedEvents>,
    pub(crate) slots: heapless::Vec<(u8, SlotPlayback), 256>,
    pub(crate) controls: Vec<(u8, Snapshot)>,
}

impl Playback {
    /// Editable program and effective control ownership of a 303 in this block.
    #[must_use]
    pub fn bass_performance(&self, node: u8) -> Option<BassPerformance> {
        self.get(node).copied()
    }

    /// Sounding controls of a 909 in this block.
    #[must_use]
    pub fn tr909_controls(&self, node: u8) -> Option<DrumControls> {
        self.get(node).copied()
    }

    /// Read this instance's submitted sound using its catalog faceplate.
    #[must_use]
    pub fn instrument_controls(&self, node: u8) -> Option<&Snapshot> {
        self.controls
            .iter()
            .find(|(id, _)| *id == node)
            .map(|(_, state)| state)
    }

    /// Sounding clip and local step of a banked instrument.
    #[must_use]
    pub fn slot(&self, node: u8) -> Option<SlotPlayback> {
        self.slots
            .iter()
            .find(|(id, _)| *id == node)
            .map(|&(_, pos)| pos)
    }
}

impl ComponentStore<u8, BassPerformance> for Playback {
    fn get(&self, node: u8) -> Option<&BassPerformance> {
        self.instrument_controls(node)?.get()
    }
}

impl ComponentStore<u8, DrumControls> for Playback {
    fn get(&self, node: u8) -> Option<&DrumControls> {
        self.instrument_controls(node)?
            .get::<wavegraph_909::KitSound>()
            .map(|s| &s.controls)
    }
}

/// One complete step in a batch of bank edits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BankStep {
    /// Native instrument node.
    pub node: u8,
    /// Zero-based slot.
    pub slot: u8,
    /// Sixteenth within the clip.
    pub index: usize,
    /// Notes sounding on this step.
    pub notes: Step,
    /// Outgoing 303 slide.
    pub slide: bool,
}

/// Slot and sequencer enable for one lane of a rack scene.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SceneLane {
    /// Native instrument node.
    pub node: u8,
    /// Zero-based slot.
    pub slot: u8,
    /// Whether the sequencer plays this lane.
    pub enabled: bool,
}

/// A scene selection that survives rebinding the project's audio graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackSceneLane {
    /// Stable musical track in the project.
    pub track: TrackId,
    /// Zero-based slot in the track's pattern bank.
    pub slot: u8,
    /// Whether the sequencer plays the track.
    pub enabled: bool,
}

#[derive(Debug, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Bounded scene snapshots stay inline so consuming a command never frees scene storage on the audio thread."
)]
pub(crate) enum Command {
    #[cfg(feature = "phrases")]
    Live(u8, crate::live::Edit),
    Checkpoint(u64),
    #[cfg(feature = "media-player")]
    PlayMedia(u8, crate::media_player::Recording),
    Effect(u8, crate::rack::Edit),
    Instrument(u8, Input),
    TrackControl(u8, u8, u8),
    BassPreset {
        nodes: [u8; 3],
        input: u8,
        preset: wavegraph_303::FactoryPreset,
    },
    BankSteps(Vec<(BankStep, u8)>, Option<(u32, Arrangement)>),
    ImportSlots(Vec<(u8, u8, crate::SlotSnapshot)>, u32, Arrangement),
    ReplaceSlot {
        node: u8,
        slot: u8,
        saved: crate::SlotSnapshot,
        select: Option<u64>,
    },
    Scene(Scene, u64),
    Arrangement(u32, Arrangement),
    StoreScene(u8, Scene),
    LaunchScene(u8, u64),
    RecordTake {
        intent: u64,
        release_loop: bool,
        buffer: Arc<crate::TakeEvents>,
    },
    TakeEvents(PublishedEvents),
    LockTake(bool),
    FollowTake(bool),
    TakeLoop(Option<crate::LoopBars>),
    ToggleTake,
    Midi(MidiCommand),
    Pause(bool),
    ToggleTransport,
    Tempo(u16),
    ShuffleAmount(wavegraph_sequencer::Shuffle),
    TrackShuffle(u8, bool),
    LoopSteps {
        node: u8,
        slot: u8,
        steps: u8,
    },
    Step {
        node: u8,
        slot: u8,
        index: usize,
        notes: Step,
        drum_mask: u8,
    },
    Slide {
        node: u8,
        slot: u8,
        index: usize,
        slide: bool,
    },
    Select {
        node: u8,
        slot: u8,
        intent: u64,
    },
}

/// Latest submitted playback state for an event loop or another Tokio task.
/// Each subscriber has its own read position. A slow reader sees the latest
/// state and can skip intermediate blocks. Reads return owned snapshots.
#[derive(Clone, Debug)]
pub struct PlaybackUpdates(watch::Receiver<Playback>);

impl PlaybackUpdates {
    /// Copy the current state and mark it seen by this subscriber.
    #[must_use]
    pub fn current(&mut self) -> Playback {
        self.0.borrow_and_update().clone()
    }

    /// Wait for new state, or return `None` when the output has closed.
    pub async fn changed(&mut self) -> Option<Playback> {
        self.0.changed().await.ok()?;
        Some(self.current())
    }
}

#[derive(Debug)]
pub(crate) struct EditorBank {
    pub node: u8,
    pub slots: Vec<Pattern>,
    pub shuffle: bool,
    pub originals: Vec<u8>,
    pub loop_steps: Vec<u8>,
    pub selected: u8,
}

/// Initial observations and editable patterns captured when binding the graph.
pub(crate) struct EditorSetup {
    pub tracks: Vec<TrackBinding>,
    pub patterns: Vec<Pattern>,
    pub taps: Vec<SignalTap>,
    pub controls: Vec<(u8, Snapshot)>,
    pub effect_settings: Vec<(u8, crate::rack::EffectSettings)>,
}

/// An in-process pattern editor with metering and waveform capture.
///
/// Each session has at most one editor. Borrow it on the UI thread to draw the
/// last successfully queued edits. The DSP applies them at a block boundary.
/// When the control queue is full, edits return [`io::ErrorKind::WouldBlock`]
/// and the editor retains the previous value.
///
/// # Examples
///
/// ```rust,no_run
/// use wavegraph::{Host, OutputMode, RACK_3389};
///
/// fn main() -> std::io::Result<()> {
///     let (host, mut editor) = Host::start_with_editor(RACK_3389, 122, OutputMode::Device)?;
///     editor.set_tempo(128)?;
///     let bass = editor.patterns()[0].node;
///     editor.set_step(bass, 0, &[])?; // Rest on the first sixteenth.
///     editor.toggle_transport()?; // Start with the edited pattern.
///     host.shutdown()
/// }
/// ```
#[derive(Debug)]
pub struct Editor {
    checkpoint: u64,
    take_events: PublishedEvents,
    catalog: crate::InstrumentCatalog,
    tracks: Vec<TrackBinding>,
    control: Control,
    playback: watch::Receiver<Playback>,
    waveform: scope::Latest,
    waveforms: scope::Waveforms,
    patterns: Vec<Pattern>,
    banks: Vec<EditorBank>,
    drum_slots: Vec<(u8, Vec<DrumSlot>)>,
    tempo: u16,
    shuffle: wavegraph_sequencer::Shuffle,
    nodes: Vec<Node>,
    effect_settings: Vec<(u8, crate::rack::EffectSettings)>,
    arrangement: Option<Arrangement>,
    arrangement_generation: u32,
    followed_scene: Option<u16>,
    selection_intent: u64,
    recording_intent: u64,
}

impl Editor {
    pub(crate) fn new(
        control: Control,
        catalog: crate::InstrumentCatalog,
        setup: EditorSetup,
        tempo: u16,
        nodes: Vec<Node>,
        mut banks: Vec<EditorBank>,
    ) -> (Self, Monitor) {
        let EditorSetup {
            tracks,
            mut patterns,
            taps,
            controls,
            effect_settings,
        } = setup;
        let drum_slots = patterns
            .iter()
            .filter_map(|pattern| {
                let map = catalog.find(&pattern.kind)?.notes.drum_map()?;
                let slots = banks
                    .iter()
                    .find(|bank| bank.node == pattern.node)
                    .map_or_else(
                        || vec![DrumSlot::new(&pattern.steps, map)],
                        |bank| {
                            bank.slots
                                .iter()
                                .map(|p| DrumSlot::new(&p.steps, map))
                                .collect()
                        },
                    );
                Some((pattern.node, slots))
            })
            .collect();
        for bank in &mut banks {
            let current = patterns
                .iter_mut()
                .find(|p| p.node == bank.node)
                .expect("bound bank");
            core::mem::swap(current, &mut bank.slots[0]);
        }
        let (state, playback) = watch::channel(Playback {
            controls,
            ..Playback::default()
        });
        let waveform = scope::Latest::default();
        let capture = scope::Capture::new(waveform.clone());
        let waveforms = scope::Waveforms::new(taps);
        let captures = waveforms.captures();
        (
            Self {
                take_events: PublishedEvents::default(),
                catalog,
                tracks,
                checkpoint: 0,
                control,
                playback,
                waveform,
                waveforms,
                patterns,
                banks,
                drum_slots,
                tempo,
                shuffle: wavegraph_sequencer::Shuffle::default(),
                nodes,
                effect_settings,
                arrangement: None,
                arrangement_generation: 0,
                followed_scene: None,
                selection_intent: 0,
                recording_intent: 0,
            },
            Monitor {
                state,
                capture,
                captures,
            },
        )
    }

    /// The definitions used for this session's inventory and WGL graph.
    #[must_use]
    pub fn catalog(&self) -> crate::InstrumentCatalog {
        self.catalog
    }

    /// Look up the definition for a bound instance, including its authored faceplate.
    #[must_use]
    pub fn definition(
        &self,
        instance: crate::InstrumentId<&str>,
    ) -> Option<&'static InstrumentDefinition> {
        self.instrument_binding(instance)?;
        self.catalog.find(instance.kind)
    }

    fn instance_node(&self, id: crate::InstrumentId<&str>) -> io::Result<u8> {
        self.instrument_binding(id).map(|b| b.voice).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "unknown instrument instance")
        })
    }

    fn set_node_parameter(&self, node: u8, setting: Setting) -> io::Result<()> {
        let kind = &self.nodes[usize::from(node)].kind;
        if !self
            .catalog
            .find(kind)
            .is_some_and(|d| (d.accepts)(setting))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid instrument setting",
            ));
        }
        self.control
            .enqueue(Command::Instrument(node, Input::Set(setting)))
    }

    /// Apply a faceplate gesture in native units to the instance captured on press.
    ///
    /// # Errors
    /// Reports invalid instances or values, a full command queue, or a closed host.
    pub fn set_instrument_parameter(
        &self,
        id: crate::InstrumentId<&str>,
        setting: Setting,
    ) -> io::Result<()> {
        self.set_node_parameter(self.instance_node(id)?, setting)
    }

    /// Recall an instrument's own sound on a single instance.
    ///
    /// # Errors
    /// Reports an unknown instance or preset, or a command queue failure.
    pub fn recall_instrument_preset(
        &self,
        id: crate::InstrumentId<&str>,
        preset: usize,
    ) -> io::Result<()> {
        let node = self.instance_node(id)?;
        if self
            .catalog
            .find(id.kind)
            .and_then(|d| (d.preset)(preset))
            .is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown instrument preset",
            ));
        }
        self.control
            .enqueue(Command::Instrument(node, Input::Preset(preset)))
    }

    /// Save all bound instrument sounds from one submitted block. The checkpoint orders
    /// this request after preceding edits, including edits made while stopped.
    /// A caller-owned Session must be running its output loop while this awaits.
    ///
    /// # Errors
    /// Reports a full queue, a stopped output worker, or a missing observation.
    pub async fn save_instruments(&mut self) -> io::Result<Vec<crate::SavedInstrument>> {
        self.submitted_edits()?.await?;
        let block = self.playback();
        self.tracks
            .iter()
            .map(|track| {
                let snapshot = block
                    .instrument_controls(track.voice)
                    .ok_or_else(|| io::Error::other("instrument sound unavailable"))?;
                Ok(crate::SavedInstrument {
                    instance: track.instrument.to_string(),
                    sound: snapshot.save(),
                })
            })
            .collect()
    }

    /// MIDI performance commands and optional RPC for the same session.
    #[must_use]
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// All declared musical tracks in ascending track-ID order. IDs may have gaps.
    #[must_use]
    pub fn track_bindings(&self) -> &[TrackBinding] {
        &self.tracks
    }

    /// Resolve a musical track to its current instrument, strip, and mixer input.
    #[must_use]
    pub fn track_binding(&self, track: TrackId) -> Option<TrackBinding> {
        self.tracks.iter().find(|b| b.id == track).copied()
    }

    /// Look up the track currently assigned a project instrument, such as
    /// `InstrumentId::parse("tb303.2")`. Patch aliases can change between binds.
    #[must_use]
    pub fn instrument_binding(
        &self,
        instrument: crate::InstrumentId<&str>,
    ) -> Option<TrackBinding> {
        self.tracks
            .iter()
            .find(|b| b.instrument == instrument)
            .copied()
    }

    /// Patch alias for a native node in this editor's graph.
    #[must_use]
    pub fn node_alias(&self, node: u8) -> Option<&str> {
        self.nodes.get(usize::from(node)).map(|n| n.alias.as_str())
    }

    /// The validated settings used to construct an effect in this graph.
    /// These describe its initial patch state, including omitted options.
    #[must_use]
    pub fn initial_effect(&self, node: u8) -> Option<crate::rack::EffectSettings> {
        self.effect_settings
            .iter()
            .find(|(id, _)| *id == node)
            .map(|(_, settings)| *settings)
    }

    fn require_track(&self, track: TrackId) -> io::Result<TrackBinding> {
        self.track_binding(track)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown musical track"))
    }

    /// Send a seven-bit controller edit directly to this track's assigned instrument.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown track or invalid MIDI data. Queue errors
    /// are reported as for [`Self::set_303_parameter`].
    pub fn set_track_control(&self, track: TrackId, controller: u8, value: u8) -> io::Result<()> {
        let binding = self.require_track(track)?;
        if controller > 127 || value > 127 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid controller data",
            ));
        }
        self.control
            .enqueue(Command::TrackControl(binding.voice, controller, value))
    }

    /// Recall a 303 preset on the track's assigned voice, strip, and mixer input.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown track or a non-303 instrument.
    /// Queue errors are reported as for [`Self::load_303_preset`].
    pub fn load_track_303_preset(
        &self,
        track: TrackId,
        preset: wavegraph_303::FactoryPreset,
    ) -> io::Result<()> {
        let binding = self.require_track(track)?;
        if self.nodes[usize::from(binding.voice)].kind != "tb303" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "track has no 303",
            ));
        }
        self.control.enqueue(Command::BassPreset {
            nodes: [binding.voice, binding.strip, binding.mixer],
            input: binding.input,
            preset,
        })
    }

    /// Set one absolute 303 control in its native units at the next block boundary.
    /// Moving the control takes it over through the current clip's repeats.
    /// Selecting its sounding value again preserves the current owner.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown 303, a non-parameter event, or an
    /// out-of-range setting. A full queue returns WouldBlock and a closed host
    /// returns BrokenPipe.
    pub fn set_303_parameter(
        &self,
        alias: &str,
        message: wavegraph_303::Message,
    ) -> io::Result<()> {
        let node =
            self.control.graph().node(alias).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "unknown 303 instrument")
            })?;
        self.set_bass_parameter(node.id, message)
    }

    /// Set one absolute control on the track's assigned 303.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown track. Parameter and queue errors follow
    /// [`Self::set_303_parameter`].
    pub fn set_track_303_parameter(
        &self,
        track: TrackId,
        message: wavegraph_303::Message,
    ) -> io::Result<()> {
        self.set_bass_parameter(self.require_track(track)?.voice, message)
    }

    fn set_bass_parameter(&self, node: u8, message: wavegraph_303::Message) -> io::Result<()> {
        if self.nodes[usize::from(node)].kind != "tb303"
            || wavegraph_303::Parameter::from_message(message).is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid 303 parameter setting",
            ));
        }
        self.set_node_parameter(
            node,
            message.catalog_setting().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid 303 parameter")
            })?,
        )
    }

    /// Apply a native edit to the instrument instance captured by a control.
    ///
    /// # Errors
    /// Returns InvalidInput for an unbound instance. Parameter validation and
    /// queue errors follow [`Self::set_303_parameter`].
    pub fn set_instrument_303_parameter(
        &self,
        instrument: crate::InstrumentId<&str>,
        message: wavegraph_303::Message,
    ) -> io::Result<()> {
        let binding = self.instrument_binding(instrument).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "unknown instrument instance")
        })?;
        self.set_bass_parameter(binding.voice, message)
    }

    /// Apply a native sound edit to the captured 909 instance on the next block.
    ///
    /// # Errors
    /// Returns InvalidInput for an unbound instance, another instrument type, or an
    /// out-of-range setting. A full queue returns WouldBlock and a closed host returns BrokenPipe.
    pub fn set_instrument_909_parameter(
        &self,
        instrument: crate::InstrumentId<&str>,
        setting: wavegraph_909::Setting,
    ) -> io::Result<()> {
        let binding = self
            .instrument_binding(instrument)
            .filter(|b| self.nodes[usize::from(b.voice)].kind == "tr909" && setting.is_valid())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid 909 instrument or setting",
                )
            })?;
        self.set_node_parameter(binding.voice, setting.catalog_setting())
    }

    /// Recall a factory 303 sound on a voice, its strip, and one mixer input.
    /// All three nodes receive the same selection at the next block boundary.
    ///
    /// # Errors
    /// Returns InvalidInput for an incompatible node or mixer input, WouldBlock
    /// for a full command queue, and BrokenPipe after shutdown.
    pub fn load_303_preset(
        &self,
        voice: &str,
        strip: &str,
        mixer: &str,
        input: u8,
        preset: wavegraph_303::FactoryPreset,
    ) -> io::Result<()> {
        let node = |alias, kinds: &[&str]| {
            self.nodes
                .iter()
                .position(|n| n.alias == alias && kinds.contains(&n.kind.as_str()))
                .and_then(|i| u8::try_from(i).ok())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("invalid preset target {alias}"),
                    )
                })
        };
        if input >= 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid mixer input",
            ));
        }
        let nodes = [
            node(voice, &["tb303"])?,
            node(strip, &["strip", "strip4"])?,
            node(mixer, &["mixer4"])?,
        ];
        self.control.enqueue(Command::BassPreset {
            nodes,
            input,
            preset,
        })
    }

    /// Queue a native effect edit for a patch alias, including while paused.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown alias or incompatible edit, WouldBlock
    /// for a full queue and BrokenPipe after shutdown.
    pub fn edit_effect(&self, alias: &str, edit: crate::rack::Edit) -> io::Result<()> {
        let node =
            self.control.graph().node(alias).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "unknown effect alias")
            })?;
        self.edit_effect_at(node.id, edit)
    }

    /// Queue a native effect edit for a node resolved in this editor's graph.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown node or incompatible edit. Queue
    /// errors follow [`Self::edit_effect`].
    pub fn edit_effect_at(&self, node: u8, edit: crate::rack::Edit) -> io::Result<()> {
        if !self
            .nodes
            .get(usize::from(node))
            .is_some_and(|n| edit.accepts(&n.kind))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "effect edit does not match node",
            ));
        }
        self.control.enqueue(Command::Effect(node, edit))
    }

    /// Pause at the next block boundary, or resume at the same musical tick.
    /// Held sequenced notes are released. Clip cursors and automation survive
    /// the pause. Use [`Self::toggle_transport`] to start a stopped sequencer
    /// or [`MidiCommand::Play`] to restart from the beginning.
    ///
    /// # Errors
    /// Returns WouldBlock for a full command queue or BrokenPipe after shutdown.
    pub fn set_paused(&self, paused: bool) -> io::Result<()> {
        self.control.enqueue(Command::Pause(paused))
    }

    /// Start a stopped sequencer on step one, pause playback, or resume in place.
    /// The DSP resolves each toggle in order at a block boundary.
    ///
    /// # Errors
    /// Returns WouldBlock for a full command queue or BrokenPipe after shutdown.
    pub fn toggle_transport(&self) -> io::Result<()> {
        self.control.enqueue(Command::ToggleTransport)
    }

    /// Tempo in BPM, including the most recently queued tempo change.
    #[must_use]
    pub fn tempo(&self) -> u16 {
        self.tempo
    }

    /// Change the tempo at a block boundary while preserving transport phase.
    ///
    /// # Errors
    /// Returns InvalidInput outside 30–300 BPM, WouldBlock for a full queue,
    /// or BrokenPipe after shutdown.
    pub fn set_tempo(&mut self, bpm: u16) -> io::Result<()> {
        if !(30..=300).contains(&bpm) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tempo must be between 30 and 300 BPM",
            ));
        }
        self.control.enqueue(Command::Tempo(bpm))?;
        self.tempo = bpm;
        Ok(())
    }

    /// Global shuffle amount, from straight at zero to triplet feel at 100.
    #[must_use]
    pub const fn shuffle_amount(&self) -> u8 {
        self.shuffle.amount()
    }

    /// Change the timing of shuffle-enabled tracks from the next eighth note.
    ///
    /// # Errors
    /// Returns InvalidInput outside 0..=100, WouldBlock for a full queue,
    /// or BrokenPipe after shutdown.
    pub fn set_shuffle_amount(&mut self, amount: u8) -> io::Result<()> {
        let shuffle = wavegraph_sequencer::Shuffle::new(amount).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "shuffle must be between 0 and 100",
            )
        })?;
        if shuffle != self.shuffle {
            self.control.enqueue(Command::ShuffleAmount(shuffle))?;
            self.shuffle = shuffle;
        }
        Ok(())
    }

    /// Whether a banked musical track uses the global shuffle amount.
    #[must_use]
    pub fn track_shuffle(&self, track: TrackId) -> Option<bool> {
        let node = self.track_binding(track)?.voice;
        self.banks
            .iter()
            .find(|b| b.node == node)
            .map(|b| b.shuffle)
    }

    /// Set shuffle for all pattern slots on one banked track at the next eighth.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown or unbanked track. Queue errors are
    /// reported as for [`Self::set_shuffle_amount`].
    pub fn set_track_shuffle(&mut self, track: TrackId, enabled: bool) -> io::Result<()> {
        let node = self.require_track(track)?.voice;
        let bank = self
            .banks
            .iter_mut()
            .find(|b| b.node == node)
            .ok_or_else(unknown_slot)?;
        if bank.shuffle != enabled {
            self.control.enqueue(Command::TrackShuffle(node, enabled))?;
            bank.shuffle = enabled;
        }
        Ok(())
    }

    /// Replace the notes at one zero-based step. An empty slice makes a rest.
    ///
    /// # Errors
    /// Returns InvalidInput for invalid addresses or notes, WouldBlock for a full
    /// queue or BrokenPipe after shutdown. An error preserves the previous step.
    pub fn set_step(&mut self, node: u8, index: usize, notes: &[Note]) -> io::Result<()> {
        self.set_slot_step(node, self.selected_slot(node).unwrap_or(0), index, notes)
    }

    /// Edit a specific slot, including a sounding slot with a launch pending.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::set_step`], including for an absent slot.
    pub fn set_slot_step(
        &mut self,
        node: u8,
        slot: u8,
        index: usize,
        notes: &[Note],
    ) -> io::Result<()> {
        let pattern = self.slot_pattern(node, slot).ok_or_else(unknown_slot)?;
        let notes = Step::from_slice(notes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many notes"))?;
        pattern.validate_with(self.catalog, index, &notes)?;
        let drum_mask = self.drum_slot(node, slot).map_or(0, |grid| {
            grid.retain_mask(index, &pattern.steps[index], &notes)
        });
        self.queue_step(node, slot, index, notes, drum_mask)
    }

    fn queue_step(
        &mut self,
        node: u8,
        slot: u8,
        index: usize,
        notes: Step,
        drum_mask: u8,
    ) -> io::Result<()> {
        self.control.enqueue(Command::Step {
            node,
            slot,
            index,
            notes: notes.clone(),
            drum_mask,
        })?;
        self.slot_pattern_mut(node, slot).steps[index] = notes;
        self.store_drum_mask(node, slot, index, drum_mask);
        Ok(())
    }

    /// Set the outgoing slide into the following step when both contain notes.
    ///
    /// # Errors
    /// Returns InvalidInput for a non-bass node or absent step, WouldBlock
    /// for a full queue, or BrokenPipe after shutdown.
    pub fn set_slide(&mut self, node: u8, index: usize, slide: bool) -> io::Result<()> {
        self.set_slot_slide(node, self.selected_slot(node).unwrap_or(0), index, slide)
    }

    /// Edit an outgoing slide in a specific bank slot.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::set_slide`], including for an absent slot.
    pub fn set_slot_slide(
        &mut self,
        node: u8,
        slot: u8,
        index: usize,
        slide: bool,
    ) -> io::Result<()> {
        self.slot_pattern(node, slot)
            .filter(|p| {
                self.catalog
                    .find(&p.kind)
                    .is_some_and(|d| matches!(d.notes, wavegraph_instrument::Notes::Bass))
                    && index < p.steps.len()
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown bass step"))?;
        self.control.enqueue(Command::Slide {
            node,
            slot,
            index,
            slide,
        })?;
        self.slot_pattern_mut(node, slot).slide[index] = slide;
        Ok(())
    }

    /// Length of this slot's playback loop in sixteenth notes.
    #[must_use]
    pub fn slot_loop_steps(&self, node: u8, slot: u8) -> Option<u8> {
        self.banks
            .iter()
            .find(|b| b.node == node)?
            .loop_steps
            .get(usize::from(slot))
            .copied()
    }

    /// Move the loop end without erasing the steps beyond it.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown slot or a length outside 1..=64,
    /// WouldBlock for a full queue, or BrokenPipe after shutdown.
    pub fn set_slot_loop_steps(&mut self, node: u8, slot: u8, steps: u8) -> io::Result<()> {
        if !(1..=64).contains(&steps) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "loop length must be 1 to 64 steps",
            ));
        }
        let bank = self
            .banks
            .iter_mut()
            .find(|b| b.node == node)
            .ok_or_else(unknown_slot)?;
        let current = bank
            .loop_steps
            .get_mut(usize::from(slot))
            .ok_or_else(unknown_slot)?;
        if *current != steps {
            self.control
                .enqueue(Command::LoopSteps { node, slot, steps })?;
            *current = steps;
            let pattern = self.slot_pattern_mut(node, slot);
            let grid = usize::from(steps).next_multiple_of(16);
            if grid > pattern.steps.len() {
                pattern.steps.resize(grid, Step::new());
                pattern.slide.resize(grid, false);
            }
        }
        Ok(())
    }

    /// Request the zero-based slot for the next bar, or select it immediately while stopped.
    /// The last request wins. Selecting the sounding slot cancels a pending launch.
    ///
    /// # Errors
    /// Returns InvalidInput for an absent bank or slot, WouldBlock for a full queue,
    /// or BrokenPipe after shutdown. A failed send preserves the previous selection.
    pub fn select_slot(&mut self, node: u8, slot: u8) -> io::Result<()> {
        self.check_bank(node, slot)?;
        if self.selected_slot(node) != Some(slot) {
            let intent = self.selection_intent.wrapping_add(1);
            self.control
                .enqueue(Command::Select { node, slot, intent })?;
            self.selection_intent = intent;
            self.show_slot(node, slot);
        }
        Ok(())
    }

    /// Select a clip in a musical track's pattern bank.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown track. Slot validation and queue errors
    /// follow [`Self::select_slot`].
    pub fn select_track_slot(&mut self, track: TrackId, slot: u8) -> io::Result<()> {
        self.select_slot(self.require_track(track)?.voice, slot)
    }

    fn check_bank(&self, node: u8, slot: u8) -> io::Result<()> {
        self.banks
            .iter()
            .any(|b| b.node == node && usize::from(slot) < b.slots.len())
            .then_some(())
            .ok_or_else(unknown_slot)
    }

    /// Snapshot a slot's source MIDI, edits, and loop by reference to its original bank.
    #[must_use]
    pub fn snapshot_slot(&self, node: u8, slot: u8) -> Option<crate::SlotSnapshot> {
        let bank = self.banks.iter().find(|b| b.node == node)?;
        let pattern = self.slot_pattern(node, slot)?;
        Some(crate::SlotSnapshot {
            original: *bank.originals.get(usize::from(slot))?,
            loop_steps: bank.loop_steps[usize::from(slot)],
            drum_masks: self
                .drum_slot(node, slot)
                .map_or_else(Vec::new, |grid| grid.masks[..pattern.steps.len()].to_vec()),
            steps: pattern.steps.clone(),
            slide: pattern.slide.clone(),
        })
    }

    /// Original clip supplying sub-step MIDI and the factory name of a slot.
    #[must_use]
    pub fn slot_original(&self, node: u8, slot: u8) -> Option<u8> {
        self.banks
            .iter()
            .find(|b| b.node == node)?
            .originals
            .get(usize::from(slot))
            .copied()
    }

    /// Replace all slot data and optionally launch the destination in the same command.
    ///
    /// # Errors
    /// Returns InvalidInput for an incompatible snapshot, or a control queue error.
    pub fn replace_slot(
        &mut self,
        node: u8,
        slot: u8,
        saved: &crate::SlotSnapshot,
        launch: bool,
    ) -> io::Result<()> {
        self.check_saved_slot(node, slot, saved)?;
        let intent = launch.then(|| self.selection_intent.wrapping_add(1));
        self.control.enqueue(Command::ReplaceSlot {
            node,
            slot,
            saved: saved.clone(),
            select: intent,
        })?;
        self.show_saved_slot(node, slot, saved);
        if let Some(intent) = intent {
            self.selection_intent = intent;
            self.show_slot(node, slot);
        }
        Ok(())
    }

    fn check_saved_slot(&self, node: u8, slot: u8, saved: &crate::SlotSnapshot) -> io::Result<()> {
        let bank = self
            .banks
            .iter()
            .find(|b| b.node == node && usize::from(slot) < b.slots.len())
            .ok_or_else(unknown_slot)?;
        saved.validate_with(
            self.catalog,
            &self.nodes[usize::from(node)].kind,
            bank.slots.len(),
        )
    }

    fn show_saved_slot(&mut self, node: u8, slot: u8, saved: &crate::SlotSnapshot) {
        let bank = self
            .banks
            .iter_mut()
            .find(|b| b.node == node)
            .expect("validated bank");
        bank.originals[usize::from(slot)] = saved.original;
        bank.loop_steps[usize::from(slot)] = saved.loop_steps;
        let pattern = self.slot_pattern_mut(node, slot);
        pattern.steps.clone_from(&saved.steps);
        pattern.slide.clone_from(&saved.slide);
        self.restore_drum_masks(node, slot, &saved.drum_masks);
    }

    /// Restore source clips and edits together with an imported arrangement in one block.
    ///
    /// # Errors
    /// An invalid slot or scene, or a full command queue, leaves the bank unchanged.
    pub fn import_slots(
        &mut self,
        slots: Vec<(u8, u8, crate::SlotSnapshot)>,
        song: Arrangement,
    ) -> io::Result<()> {
        self.validate_arrangement(&song)?;
        for (node, slot, saved) in &slots {
            self.check_saved_slot(*node, *slot, saved)?;
        }
        let generation = self.arrangement_generation.wrapping_add(1);
        self.control
            .enqueue(Command::ImportSlots(slots.clone(), generation, song))?;
        for (node, slot, saved) in slots {
            self.show_saved_slot(node, slot, &saved);
        }
        self.arrangement = Some(song);
        self.arrangement_generation = generation;
        self.take_events = PublishedEvents::default();
        self.followed_scene = None;
        self.recording_intent = 0;
        Ok(())
    }

    fn show_slot(&mut self, node: u8, slot: u8) {
        let bank = self
            .banks
            .iter_mut()
            .find(|b| b.node == node)
            .expect("validated bank");
        if bank.selected != slot {
            let live = self
                .patterns
                .iter_mut()
                .find(|p| p.node == node)
                .expect("validated pattern");
            core::mem::swap(live, &mut bank.slots[usize::from(bank.selected)]);
            core::mem::swap(live, &mut bank.slots[usize::from(slot)]);
            bank.selected = slot;
        }
    }

    /// Apply a complete bank import at one audio block boundary.
    ///
    /// # Errors
    /// Invalid slots, steps, pitches, slides or a full queue leave every lane intact.
    pub fn apply_bank_steps(&mut self, edits: Vec<BankStep>) -> io::Result<()> {
        self.apply_bank(edits.into_iter().map(BankEdit::Notes), None)
    }

    /// Import bank edits and their scene memories as one audio-side transaction.
    ///
    /// # Errors
    /// Invalid edits, incomplete scenes, or a full queue leave the previous
    /// bank and arrangement intact. Returns the same errors as
    /// [`Self::apply_bank_steps`] and [`Self::set_arrangement`].
    pub fn apply_bank_steps_and_arrangement(
        &mut self,
        edits: Vec<BankStep>,
        song: Arrangement,
    ) -> io::Result<()> {
        self.apply_bank(edits.into_iter().map(BankEdit::Notes), Some(song))
    }

    /// Import mixed drum and melodic edits and their scene memories in one audio block.
    ///
    /// # Errors
    /// Invalid lanes, notes, addresses, or scenes and a full queue leave the bank intact.
    pub fn apply_bank_edits_and_arrangement(
        &mut self,
        edits: Vec<BankEdit>,
        song: Arrangement,
    ) -> io::Result<()> {
        self.apply_bank(edits.into_iter(), Some(song))
    }

    fn apply_bank(
        &mut self,
        edits: impl ExactSizeIterator<Item = BankEdit>,
        song: Option<Arrangement>,
    ) -> io::Result<()> {
        let mut prepared = Vec::with_capacity(edits.len());
        for change in edits {
            let (edit, drum_mask) = match change {
                BankEdit::Notes(step) => (step, 0),
                BankEdit::Drums {
                    node,
                    slot,
                    index,
                    edits,
                } => {
                    let grid = self.drum_slot(node, slot).ok_or_else(unknown_slot)?;
                    let (notes, mask) = grid.project(index, edits)?;
                    (
                        BankStep {
                            node,
                            slot,
                            index,
                            notes,
                            slide: false,
                        },
                        mask,
                    )
                }
            };
            self.check_bank(edit.node, edit.slot)?;
            let pattern = self
                .slot_pattern(edit.node, edit.slot)
                .ok_or_else(unknown_slot)?;
            pattern.validate_with(self.catalog, edit.index, &edit.notes)?;
            if edit.slide
                && !self
                    .catalog
                    .find(&pattern.kind)
                    .is_some_and(|d| matches!(d.notes, wavegraph_instrument::Notes::Bass))
            {
                return Err(unknown_slot());
            }
            prepared.push((edit, drum_mask));
        }
        if let Some(song) = &song {
            self.validate_arrangement(song)?;
        }
        let generation = self.arrangement_generation.wrapping_add(1);
        if !prepared.is_empty() || song.is_some() {
            self.control.enqueue(Command::BankSteps(
                prepared.clone(),
                song.map(|song| (generation, song)),
            ))?;
            for (edit, mask) in prepared {
                self.store_drum_mask(edit.node, edit.slot, edit.index, mask);
                let pattern = self.slot_pattern_mut(edit.node, edit.slot);
                pattern.steps[edit.index] = edit.notes;
                pattern.slide[edit.index] = edit.slide;
            }
            if let Some(song) = song {
                self.arrangement = Some(song);
                self.arrangement_generation = generation;
                self.take_events = PublishedEvents::default();
                self.followed_scene = None;
                self.recording_intent = 0;
            }
        }
        Ok(())
    }

    /// Launch the supplied scene lanes together at the next bar, or immediately when stopped.
    ///
    /// # Errors
    /// Rejects unknown slots, duplicate instruments and a full control queue atomically.
    pub fn launch_scene(&mut self, lanes: impl IntoIterator<Item = SceneLane>) -> io::Result<()> {
        let scene = Scene::new(lanes)?;
        for lane in scene.lanes() {
            self.check_bank(lane.node, lane.slot)?;
        }
        self.enqueue_scene(scene)
    }

    /// Bind project track selections for a launch or an [`Arrangement`] in this session.
    ///
    /// # Errors
    /// Returns InvalidInput for an unknown or repeated track or an absent slot.
    pub fn resolve_track_scene(
        &self,
        lanes: impl IntoIterator<Item = TrackSceneLane>,
    ) -> io::Result<Scene> {
        Scene::try_new(lanes.into_iter().map(|lane| {
            let node = self.require_track(lane.track)?.voice;
            self.check_bank(node, lane.slot)?;
            Ok(SceneLane {
                node,
                slot: lane.slot,
                enabled: lane.enabled,
            })
        }))
    }

    /// Launch the selected tracks together at the next bar, or immediately while stopped.
    ///
    /// # Errors
    /// Rejects unknown tracks, invalid slots, duplicate lanes, and a full control queue atomically.
    pub fn launch_track_scene(
        &mut self,
        lanes: impl IntoIterator<Item = TrackSceneLane>,
    ) -> io::Result<()> {
        self.enqueue_scene(self.resolve_track_scene(lanes)?)
    }

    fn enqueue_scene(&mut self, scene: Scene) -> io::Result<()> {
        let intent = self.selection_intent.wrapping_add(1);
        self.control.enqueue(Command::Scene(scene, intent))?;
        self.selection_intent = intent;
        for lane in scene.lanes() {
            self.show_slot(lane.node, lane.slot);
        }
        Ok(())
    }

    /// Install four scene memories and an optional recorded performance.
    /// The current clips keep playing; launching or recording is a separate action.
    /// Each memory and the take's opening snapshot must contain every bank once.
    ///
    /// # Errors
    /// Returns InvalidInput for an incomplete scene, absent bank/slot, or a take longer than 32 bars,
    /// WouldBlock for a full queue, or BrokenPipe after shutdown.
    pub fn set_arrangement(&mut self, song: Arrangement) -> io::Result<()> {
        self.validate_arrangement(&song)?;
        let generation = self.arrangement_generation.wrapping_add(1);
        self.control
            .enqueue(Command::Arrangement(generation, song))?;
        self.arrangement = Some(song);
        self.arrangement_generation = generation;
        self.take_events = PublishedEvents::default();
        self.followed_scene = None;
        self.recording_intent = 0;
        Ok(())
    }

    fn validate_arrangement(&self, song: &Arrangement) -> io::Result<()> {
        for scene in song
            .scenes
            .iter()
            .chain(core::iter::once(&song.take.initial))
        {
            self.validate_scene(scene)?;
        }
        if song.take.bars > wavegraph_sequencer::song::MAX_BARS {
            return Err(unknown_slot());
        }
        Ok(())
    }

    fn validate_scene(&self, scene: &Scene) -> io::Result<()> {
        if scene.lanes().len() != self.banks.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an arrangement scene must select every bank",
            ));
        }
        for lane in scene.lanes() {
            self.check_bank(lane.node, lane.slot)?;
        }
        Ok(())
    }

    /// Current scene memories, including the latest take published with audio.
    #[must_use]
    pub fn arrangement(&self) -> Option<Arrangement> {
        let mut song = self.arrangement?;
        if let Some(state) = self.arrangement_playback()
            && let Some(take) = state.progress.take()
        {
            song.take = take;
        }
        Some(song)
    }

    /// Latest arrangement feedback for this configuration.
    #[must_use]
    pub fn arrangement_playback(&self) -> Option<ArrangementPlayback> {
        self.playback
            .borrow()
            .arrangement
            .filter(|state| state.generation == self.arrangement_generation)
    }

    /// Generation of the currently installed arrangement, if present.
    /// Match this against asynchronous [`ArrangementPlayback`] before displaying it.
    #[must_use]
    pub fn arrangement_generation(&self) -> Option<u32> {
        self.arrangement
            .as_ref()
            .map(|_| self.arrangement_generation)
    }

    /// Replace a scene memory while preserving the running take and transport.
    ///
    /// # Errors
    /// Returns InvalidInput for an absent arrangement, scene, bank, or slot,
    /// WouldBlock for a full queue, or BrokenPipe after shutdown.
    pub fn store_arrangement_scene(&mut self, id: u8, scene: Scene) -> io::Result<()> {
        self.validate_scene(&scene)?;
        let mut song = self.arrangement().ok_or_else(unknown_slot)?;
        let old = song
            .scenes
            .get_mut(usize::from(id))
            .ok_or_else(unknown_slot)?;
        *old = scene;
        self.control.enqueue(Command::StoreScene(id, scene))?;
        self.arrangement = Some(song);
        Ok(())
    }

    /// Launch one scene memory at the next downbeat. The last request wins.
    /// Recorded takes store the launch that actually reaches the downbeat.
    ///
    /// # Errors
    /// Returns InvalidInput for an absent arrangement or scene, WouldBlock for
    /// a full queue, or BrokenPipe after shutdown.
    pub fn launch_arrangement_scene(&mut self, id: u8) -> io::Result<()> {
        let song = self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        let scene = *song.scenes.get(usize::from(id)).ok_or_else(unknown_slot)?;
        let intent = self.selection_intent.wrapping_add(1);
        self.control.enqueue(Command::LaunchScene(id, intent))?;
        self.selection_intent = intent;
        for lane in scene.lanes() {
            self.show_slot(lane.node, lane.slot);
        }
        Ok(())
    }

    /// Toggle performance recording. Starts or resumes transport when arming.
    /// Recording begins on the next downbeat and holds up to 32 bars.
    ///
    /// # Errors
    /// Returns InvalidInput without an arrangement, WouldBlock for a full queue,
    /// or BrokenPipe after shutdown.
    pub fn record_take(&mut self) -> io::Result<()> {
        self.queue_recording(false)
    }

    /// Toggle recording even while the previous take is looping. The audio
    /// thread releases the loop and handles the record key in one operation.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::record_take`].
    pub fn record_over_take(&mut self) -> io::Result<()> {
        self.queue_recording(true)
    }

    fn queue_recording(&mut self, release_loop: bool) -> io::Result<()> {
        self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        let intent = self.recording_intent.wrapping_add(1);
        self.control.enqueue(Command::RecordTake {
            intent,
            release_loop,
            buffer: Arc::new(crate::TakeEvents::recording(
                self.banks.len(),
                self.banks
                    .iter()
                    .filter(|b| self.nodes[usize::from(b.node)].kind == "tb303")
                    .map(|b| b.node),
            )),
        })?;
        self.recording_intent = intent;
        Ok(())
    }

    /// Per-instrument launches and native bass movements in the last completed take.
    #[must_use]
    pub fn take_events(&self) -> Arc<crate::TakeEvents> {
        let playback = self.playback.borrow();
        if playback
            .arrangement
            .is_some_and(|a| a.generation == self.arrangement_generation)
            && let Some(data) = &playback.take_events
            && data.revision == self.take_events.revision
        {
            return Arc::clone(&data.events);
        }
        Arc::clone(&self.take_events.events)
    }

    /// Replace instrument events without changing any scene, transport locator, or other bar.
    ///
    /// # Errors
    /// Rejects invalid slots or automation, events outside the take, recording in
    /// progress, or a full command queue without changing the previous events.
    pub fn set_take_events(&mut self, events: crate::TakeEvents) -> io::Result<()> {
        let bars = self.arrangement().ok_or_else(unknown_slot)?.take.bars;
        if !self.can_save_arrangement() {
            return Err(io::Error::other("Finish recording before editing the take"));
        }
        let mut previous = None;
        for launch in &events.launches {
            let key = (launch.bar, launch.node);
            self.check_bank(launch.node, launch.slot)?;
            if launch.bar >= bars || previous.is_some_and(|p| p >= key) {
                return Err(unknown_slot());
            }
            previous = Some(key);
        }
        let mut lanes = alloc::collections::BTreeSet::new();
        for lane in &events.motion {
            if !lanes.insert((lane.node, lane.parameter.cc()))
                || !self
                    .nodes
                    .get(usize::from(lane.node))
                    .is_some_and(|n| n.kind == "tb303")
            {
                return Err(unknown_slot());
            }
            let valid = |v| {
                wavegraph_303::Parameter::from_message(v) == Some(lane.parameter)
                    && wavegraph_303::Program::default().set(v)
            };
            if !lane.initial.is_some_and(valid) || lane.points.is_empty() {
                return Err(unknown_slot());
            }
            let mut last = None;
            for p in &lane.points {
                if p.tick >= u16::from(bars) * crate::BAR_TICKS
                    || last.is_some_and(|t| t >= p.tick)
                    || !valid(p.setting)
                {
                    return Err(unknown_slot());
                }
                last = Some(p.tick);
            }
        }
        let data = PublishedEvents {
            revision: self.take_events.revision.wrapping_add(1),
            events: Arc::new(events),
        };
        self.control.enqueue(Command::TakeEvents(data.clone()))?;
        self.take_events = data;
        Ok(())
    }

    /// Whether a save can include the latest completed recording.
    /// A REC command awaiting submitted audio prevents saving an older take.
    #[must_use]
    pub fn can_save_arrangement(&self) -> bool {
        self.arrangement_playback()
            .map_or(self.recording_intent == 0, |state| {
                state.recording_intent == self.recording_intent && !state.recording
            })
    }

    /// Loop the recorded take, or return to manual scene launching.
    /// An empty or still-recording take cannot be locked.
    ///
    /// # Errors
    /// Returns InvalidInput without an arrangement, WouldBlock for a full queue,
    /// or BrokenPipe after shutdown.
    pub fn lock_take(&self, locked: bool) -> io::Result<()> {
        self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        self.control.enqueue(Command::LockTake(locked))
    }

    /// Choose whether to replay a completed take, including one still being
    /// recorded. Manual launches remain available while the take is empty.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::lock_take`].
    pub fn follow_take(&self, enabled: bool) -> io::Result<()> {
        self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        self.control.enqueue(Command::FollowTake(enabled))
    }

    /// Set inclusive bar locators for Song playback. With `None`, play to the
    /// end of the take and stop. Locator edits take effect on a downbeat.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::lock_take`].
    pub fn set_take_loop(&self, bars: Option<crate::LoopBars>) -> io::Result<()> {
        self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        self.control.enqueue(Command::TakeLoop(bars))
    }

    /// Toggle arrangement looping in audio command order, including rapid clicks.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::lock_take`].
    pub fn toggle_take(&self) -> io::Result<()> {
        self.arrangement.as_ref().ok_or_else(unknown_slot)?;
        self.control.enqueue(Command::ToggleTake)
    }

    /// Follow a submitted block's arrangement launches in the editable bank selection.
    /// Call from the UI update when using arrangement playback.
    /// Returns a newly applied scene, or `None` for repeated or superseded feedback.
    pub fn follow_arrangement(&mut self, playback: &Playback) -> Option<Scene> {
        let state = playback
            .arrangement
            .filter(|s| s.generation == self.arrangement_generation)?;
        if state.selection_intent != self.selection_intent {
            return None;
        }
        let scene = state.progress.scene();
        let revision = state.progress.scene_revision();
        let changed = self.followed_scene != Some(revision);
        if changed {
            self.followed_scene = Some(revision);
            for lane in scene.lanes() {
                self.show_slot(lane.node, lane.slot);
            }
        }
        if state.progress.playing_take && playback.step.is_some() {
            for &(node, position) in &playback.slots {
                if self.selected_slot(node) != Some(position.slot) {
                    self.show_slot(node, position.slot);
                }
            }
        }
        changed.then_some(scene)
    }

    /// The most recently requested slot, including a launch waiting for the downbeat.
    #[must_use]
    pub fn selected_slot(&self, node: u8) -> Option<u8> {
        self.banks
            .iter()
            .find(|b| b.node == node)
            .map(|b| b.selected)
    }

    /// View any slot, including edits made on previous visits. An unbanked instrument has only slot zero.
    #[must_use]
    pub fn slot_pattern(&self, node: u8, slot: u8) -> Option<&Pattern> {
        if let Some(bank) = self.banks.iter().find(|b| b.node == node) {
            if bank.selected != slot {
                return bank.slots.get(usize::from(slot));
            }
        } else if slot != 0 {
            return None;
        }
        self.patterns.iter().find(|p| p.node == node)
    }

    fn slot_pattern_mut(&mut self, node: u8, slot: u8) -> &mut Pattern {
        if let Some(bank) = self
            .banks
            .iter_mut()
            .find(|b| b.node == node && b.selected != slot)
        {
            return &mut bank.slots[usize::from(slot)];
        }
        self.patterns
            .iter_mut()
            .find(|p| p.node == node)
            .expect("validated pattern")
    }

    /// Requested pattern for each instrument, including all successfully queued edits.
    #[must_use]
    pub fn patterns(&self) -> &[Pattern] {
        &self.patterns
    }

    /// A node's literal constructor option from the source patch.
    #[must_use]
    pub fn option(&self, alias: &str, key: &str) -> Option<&str> {
        self.nodes
            .iter()
            .find(|n| n.alias == alias)?
            .options
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.as_str())
    }

    /// Actual editable program, ownership and effective settings of a bound 303.
    /// Available at bind time. Queued MIDI, preset and clip edits are reflected
    /// when the output accepts their audio block.
    #[must_use]
    pub fn bass_performance(&self, alias: &str) -> Option<BassPerformance> {
        let node = self.control.graph().node(alias)?.id;
        self.playback.borrow().bass_performance(node)
    }

    /// Read the latest submitted 909 settings by project instrument ID.
    #[must_use]
    pub fn instrument_909_controls(
        &self,
        instrument: crate::InstrumentId<&str>,
    ) -> Option<DrumControls> {
        let node = self.instrument_binding(instrument)?.voice;
        self.playback.borrow().tr909_controls(node)
    }

    /// Snapshot of the latest submitted block. Reading never waits for another block.
    #[must_use]
    pub fn playback(&self) -> Playback {
        self.playback.borrow().clone()
    }

    /// Subscribe to changes after the current submitted playback state. Clocked
    /// silence with unchanged position and levels leaves the subscriber asleep.
    #[must_use]
    pub fn subscribe_playback(&self) -> PlaybackUpdates {
        let mut rx = self.playback.clone();
        rx.mark_unchanged();
        PlaybackUpdates(rx)
    }

    /// Wait for feedback from a block containing all edits already accepted.
    /// A snapshot can then include a knob moved immediately before Save.
    ///
    /// # Errors
    /// Reports a full command queue or a DSP that stopped before publication.
    pub fn submitted_edits(
        &mut self,
    ) -> io::Result<impl Future<Output = io::Result<()>> + Send + 'static + use<>> {
        let token = self.checkpoint.wrapping_add(1);
        self.control.enqueue(Command::Checkpoint(token))?;
        self.checkpoint = token;
        let mut state = self.playback.clone();
        Ok(async move {
            state
                .wait_for(|p| p.checkpoint.wrapping_sub(token) < (1 << 63))
                .await
                .map_err(io::Error::other)?;
            Ok(())
        })
    }

    /// Copy the latest complete waveform without waiting. Returns `None`
    /// before the first sweep or while the host is publishing a new one.
    #[must_use]
    pub fn waveform(&self) -> Option<Waveform> {
        self.waveform_at(SignalTap::Main)
    }

    /// Latest independent sweep of a pre-fader input to the first `mixer4`.
    /// Inputs are numbered 0–3 in patch order. Returns `None` for an absent
    /// input or when a complete sweep is unavailable.
    #[must_use]
    pub fn mixer_waveform(&self, input: usize) -> Option<Waveform> {
        let node = self
            .control
            .graph()
            .nodes
            .iter()
            .find(|n| n.kind == "mixer4")?
            .id;
        self.waveform_at(SignalTap::Inlet {
            node,
            port: u8::try_from(input).ok()?,
        })
    }

    /// Copy a selected signal's latest completed sweep without waiting for the publisher.
    /// Returns `None` for an unobserved signal or an unavailable sweep.
    #[must_use]
    pub fn waveform_at(&self, tap: SignalTap) -> Option<Waveform> {
        let latest = if tap == SignalTap::Main {
            &self.waveform
        } else {
            self.waveforms.get(tap)?
        };
        *latest.try_lock().ok()?
    }
}

fn unknown_slot() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "unknown pattern node or slot")
}

#[derive(Debug)]
pub(crate) struct Monitor {
    state: watch::Sender<Playback>,
    capture: scope::Capture,
    captures: Vec<(SignalTap, scope::Capture)>,
}

impl Monitor {
    pub(crate) fn submit(&mut self, playback: &Playback, samples: &Block, taps: &[TapBlock]) {
        self.capture.submit_master(samples);
        for ((tap, capture), block) in self.captures.iter_mut().zip(taps) {
            debug_assert_eq!(*tap, block.tap);
            capture.submit(block.samples.iter().copied());
        }
        self.state.send_if_modified(|previous| {
            if &*previous == playback {
                return false;
            }
            previous.step = playback.step;
            previous.checkpoint = playback.checkpoint;
            previous.paused_step = playback.paused_step;
            previous.slots.clone_from(&playback.slots);
            for ((_, to), (_, from)) in previous.controls.iter_mut().zip(&playback.controls) {
                to.clone_from(from);
            }
            previous.arrangement = playback.arrangement;
            previous.take_events.clone_from(&playback.take_events);
            previous.peaks = playback.peaks;
            previous.mixer_peaks = playback.mixer_peaks;
            previous.master_reduction = playback.master_reduction;
            previous.measurements.copy_from(&playback.measurements);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OutputMode, PatternBank, PatternClip, Session};
    use tokio::sync::mpsc;

    #[test]
    fn arrangement_feedback_preserves_newer_intentions_and_follows_repeated_launches()
    -> io::Result<()> {
        use wavegraph_sequencer::song::{Jam, Player};
        let bank = PatternBank {
            alias: "bass".into(),
            clips: (0..2)
                .map(|_| PatternClip {
                    steps: vec![Step::new(); 16],
                    slide: vec![false; 16],
                    events: Vec::new(),
                })
                .collect(),
        };
        let (_session, mut editor) = Session::with_pattern_banks(
            crate::compile("node bass tb303\noutput left bass.out\noutput right bass.out")?,
            122,
            OutputMode::Headless,
            vec![bank],
        )?;
        let a = Scene::new([SceneLane {
            node: 0,
            slot: 0,
            enabled: true,
        }])?;
        let b = Scene::new([SceneLane {
            node: 0,
            slot: 1,
            enabled: false,
        }])?;
        let song = Arrangement::new([a, b, a, b], a);
        let (tx, mut rx) = mpsc::channel(4);
        editor.control.commands = tx;
        editor.set_arrangement(song)?;
        rx.try_recv().map_err(io::Error::other)?;
        let mut jam = Jam::new(song);
        let mut player = Player::default();
        jam.launch(0, 1);
        player.setup(&jam, 1, false);
        player.downbeat(&jam, || a);
        let old = Playback {
            arrangement: Some(ArrangementPlayback {
                generation: 1,
                selection_intent: 0,
                progress: player.progress,
                recording_intent: 0,
                recording: false,
                locked: false,
            }),
            ..Playback::default()
        };
        assert_eq!(editor.follow_arrangement(&old), Some(a));
        editor.select_slot(0, 1)?;
        assert_eq!(editor.follow_arrangement(&old), None);
        assert_eq!(editor.selected_slot(0), Some(1));
        jam.follow(player.progress);
        jam.launch(0, 1);
        player.setup(&jam, 1, false);
        player.downbeat(&jam, || b);
        let repeated = Playback {
            arrangement: Some(ArrangementPlayback {
                generation: 1,
                selection_intent: 1,
                progress: player.progress,
                recording_intent: 0,
                recording: false,
                locked: false,
            }),
            ..Playback::default()
        };
        assert_eq!(editor.follow_arrangement(&repeated), Some(a));
        assert_eq!(editor.selected_slot(0), Some(0));
        editor.launch_arrangement_scene(1)?;
        assert_eq!(editor.follow_arrangement(&repeated), None);
        assert_eq!(editor.selected_slot(0), Some(1));
        let mut stale = repeated;
        stale.arrangement.as_mut().expect("fixture").generation = 0;
        assert_eq!(editor.follow_arrangement(&stale), None);
        let (state, receiver) = watch::channel(old);
        editor.playback = receiver;
        editor.record_take()?;
        assert!(!editor.can_save_arrangement());
        editor.record_take()?;
        let mut completed = editor.playback();
        completed
            .arrangement
            .as_mut()
            .expect("fixture")
            .recording_intent = 1;
        state.send(completed.clone()).map_err(io::Error::other)?;
        assert!(!editor.can_save_arrangement());
        completed
            .arrangement
            .as_mut()
            .expect("fixture")
            .recording_intent = 2;
        state.send(completed).map_err(io::Error::other)?;
        assert!(editor.can_save_arrangement());
        Ok(())
    }

    #[test]
    fn whole_bank_import_is_atomic_and_supports_more_than_four_instruments() -> io::Result<()> {
        let mut source = String::new();
        let banks = (0..5)
            .map(|i| {
                source.push_str(&format!("node bass{i} tb303\n"));
                PatternBank {
                    alias: format!("bass{i}"),
                    clips: (0..2)
                        .map(|_| PatternClip {
                            steps: vec![Step::new(); 16],
                            slide: vec![false; 16],
                            events: Vec::new(),
                        })
                        .collect(),
                }
            })
            .collect();
        source.push_str("output left bass0.out\noutput right bass4.out");
        let (_session, mut editor) = Session::with_pattern_banks(
            crate::compile(&source)?,
            122,
            OutputMode::Headless,
            banks,
        )?;
        let scene = Scene::new((0..5).map(|node| SceneLane {
            node,
            slot: 0,
            enabled: true,
        }))?;
        let song = Arrangement::new([scene; 4], scene);
        let (tx, mut rx) = mpsc::channel(1);
        editor.control.commands = tx;
        editor.set_arrangement(song)?;
        rx.try_recv().map_err(io::Error::other)?;
        let incomplete = Scene::new([SceneLane {
            node: 0,
            slot: 0,
            enabled: true,
        }])?;
        assert!(
            editor
                .set_arrangement(Arrangement::new([incomplete; 4], scene))
                .is_err()
        );
        let replacement = Scene::new((0..5).map(|node| SceneLane {
            node,
            slot: 1,
            enabled: true,
        }))?;
        let next = Arrangement::new([replacement; 4], replacement);
        let edits = vec![BankStep {
            node: 4,
            slot: 0,
            index: 0,
            notes: Step::from_slice(&[Note {
                number: 60,
                velocity: 100,
            }])
            .map_err(|_| io::Error::other("one-note fixture exceeds a step"))?,
            slide: false,
        }];
        editor.set_tempo(123)?;
        assert_eq!(
            editor
                .apply_bank_steps_and_arrangement(edits.clone(), next)
                .expect_err("queue full")
                .kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(editor.slot_pattern(4, 0).expect("fifth bank").steps[0].is_empty());
        assert_eq!(editor.arrangement(), Some(song));
        rx.try_recv().map_err(io::Error::other)?;
        editor.apply_bank_steps_and_arrangement(edits, next)?;
        assert_eq!(
            editor.slot_pattern(4, 0).expect("fifth bank").steps[0][0].number,
            60
        );
        assert_eq!(editor.arrangement(), Some(next));
        assert!(matches!(
            rx.try_recv().map_err(io::Error::other)?,
            Command::BankSteps(_, Some(_))
        ));
        Ok(())
    }

    #[test]
    fn a_rejected_drum_edit_preserves_the_lane_and_its_slot() -> io::Result<()> {
        use wavegraph_sequencer::drum::{DrumEdit, DrumStep};
        let clip = PatternClip {
            steps: vec![Step::new(); 16],
            slide: vec![false; 16],
            events: vec![],
        };
        let bank = PatternBank {
            alias: "kit".into(),
            clips: vec![clip.clone(), clip],
        };
        let patch = crate::compile("node kit tr909\noutput left kit.out\noutput right kit.out")?;
        let (_session, mut editor) =
            Session::with_pattern_banks(patch, 122, OutputMode::Headless, vec![bank])?;
        let (tx, mut rx) = mpsc::channel(1);
        editor.control.commands = tx;
        editor.set_drum_edit(0, 1, 3, 38, DrumEdit::Erase)?;
        let mut invalid = editor.snapshot_slot(0, 1).expect("kit slot");
        invalid.steps[3] = Step::from_slice(&[
            Note {
                number: 38,
                velocity: 99,
            },
            Note {
                number: 40,
                velocity: 99,
            },
        ])
        .map_err(|_| io::Error::other("two-note fixture"))?;
        assert_eq!(
            editor
                .replace_slot(0, 1, &invalid, false)
                .expect_err("two snare aliases on one explicit hit")
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let wrong_voice = DrumEdit::Hit(Note {
            number: 42,
            velocity: 90,
        });
        for (edit, reason) in [
            (wrong_voice, io::ErrorKind::InvalidInput),
            (DrumEdit::Inherit, io::ErrorKind::WouldBlock),
        ] {
            assert_eq!(
                editor
                    .set_drum_edit(0, 1, 3, 40, edit)
                    .expect_err("edit rejected")
                    .kind(),
                reason
            );
        }
        assert_eq!(
            editor.drum_step(0, 1, 3).expect("step").lanes[1],
            DrumEdit::Erase
        );
        assert_eq!(editor.drum_step(0, 0, 3), Some(DrumStep::INHERIT));
        rx.try_recv().map_err(io::Error::other)?;
        editor.set_drum_edit(0, 1, 3, 40, DrumEdit::Inherit)?;
        assert_eq!(editor.drum_step(0, 1, 3), Some(DrumStep::INHERIT));
        Ok(())
    }

    #[test]
    fn bank_edits_follow_their_slots_and_a_full_queue_preserves_selection() -> io::Result<()> {
        let empty = || PatternClip {
            steps: vec![Step::new(); 16],
            slide: vec![false; 16],
            events: Vec::new(),
        };
        let bank = PatternBank {
            alias: "lead".into(),
            clips: vec![empty(), empty()],
        };
        let patch = crate::compile(
            "node lead tb303 steps=60\noutput left lead.out\noutput right lead.out",
        )?;
        let (_session, mut editor) =
            Session::with_pattern_banks(patch, 122, OutputMode::Headless, vec![bank])?;
        // Hold the receiver so the second command encounters a deterministically full queue.
        let (tx, mut rx) = mpsc::channel(1);
        editor.control.commands = tx;
        let node = editor.patterns()[0].node;
        let note = Note {
            number: 38,
            velocity: 115,
        };
        editor.set_step(node, 5, &[note])?;
        assert_eq!(
            editor.select_slot(node, 1).expect_err("full queue").kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(editor.selected_slot(node), Some(0));
        rx.try_recv().map_err(io::Error::other)?;
        editor.select_slot(node, 1)?;
        assert!(editor.patterns()[0].steps[5].is_empty());
        rx.try_recv().map_err(io::Error::other)?;
        editor.set_slot_slide(node, 0, 5, true)?;
        rx.try_recv().map_err(io::Error::other)?;
        editor.select_slot(node, 0)?;
        assert_eq!(editor.patterns()[0].steps[5].as_slice(), &[note]);
        assert!(editor.patterns()[0].slide[5]);
        assert!(editor.select_slot(node, 2).is_err());
        Ok(())
    }
}

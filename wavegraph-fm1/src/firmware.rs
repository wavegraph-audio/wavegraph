//! RTICX tasks for the FM-1 panel, audio DMA, scope capture and display.
#![allow(
    missing_docs,
    reason = "RTICX generates public task traits and initializers."
)]

mod render;

use crate::{
    bass::{Control, Controls},
    capture::Trace,
    envelope::{EnvelopeControls, EnvelopeTarget},
    fx::{Fx, INSERT_SLOTS, Insert},
    instrument::{Part, SawControls, Track, Voice},
    keys::PolyKey,
    mixer::Mixer,
    panel::{CHANNELS, Channel, MemoryView, Navigation, PresetRole, View},
    sequencer::{
        BankPosition, DrumLamp, Position, SeqPage, Sequencer, Transport, pattern::Automation,
    },
    wavetable::Program as WaveProgram,
};
use fm1_audio::MasterLevel;
use wavegraph_arp::Chord;
use wavegraph_monosynth::FilterEnvelopeSource;
use wavegraph_voices::VoiceMode;

// Publish the chord and its settings under one lock. Only changed, armed
// channels copy chord storage between the input and audio tasks.
pub struct Performance {
    settings: Settings,
    revision: u32,
    chords: &'static mut [Chord; CHANNELS],
    // Accumulate edits until the single render slot is available for its next job.
    pending_tracks: u8,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Settings {
    tracks: [Track; CHANNELS],
    memory: MemoryView,
    nav: Navigation,
    quick_mix: bool,
    mixer: Mixer,
    seq: Sequencer,
    fx: Fx,
    master: MasterLevel,
}

impl Settings {
    fn sync_panel(&mut self, next: &Self) -> bool {
        let Self {
            tracks: _,
            memory,
            nav,
            quick_mix,
            mixer,
            seq,
            fx,
            master,
        } = self;
        if *nav == next.nav
            && *memory == next.memory
            && *quick_mix == next.quick_mix
            && *mixer == next.mixer
            && *seq == next.seq
            && *fx == next.fx
            && *master == next.master
        {
            return false;
        }
        *nav = next.nav;
        *memory = next.memory;
        *quick_mix = next.quick_mix;
        *mixer = next.mixer;
        *seq = next.seq;
        *fx = next.fx;
        *master = next.master;
        true
    }

    // Reuse the instrument assignment path at boot. A constant four-track
    // snapshot stores a second copy of the starting sounds in app.bin.
    #[inline(never)]
    fn initial() -> Self {
        Self {
            tracks: Track::rack(Navigation::INITIAL.rack.assignments),
            memory: MemoryView::default(),
            nav: Navigation::INITIAL,
            quick_mix: false,
            mixer: Mixer::INITIAL,
            seq: Sequencer::INITIAL,
            fx: Fx::INITIAL,
            master: MasterLevel::MIN,
        }
    }

    fn labels(&self, half_gain: bool) -> Labels {
        let channel = self.nav.focus;
        let track = &self.tracks[channel.index()];
        let synth = track.synth_controls();
        Labels {
            channel,
            quick_mix: self.quick_mix,
            clip_options: self.nav.clip_request.options,
            beat_steps: if self.nav.view == View::BeatFx(crate::fx::BeatEffect::Slicer) {
                self.nav.slicer_steps[channel.index()]
            } else {
                self.nav.beat_steps[channel.index()]
            },
            assignments: self.nav.rack.assignments.map(|assignment| assignment.part),
            voice: track.voice,
            lfo: track.lfo,
            arp: track.arp,
            focus: track.assignment.part,
            bass: track.bass,
            bass_control: self.nav.bass_control(),
            bass_preset: track.bass_preset.index,
            mode: track.polyphony.mode,
            memory: self.memory,
            fm: track.fm,
            hoover: track.hoover_patch(),
            guitar: track.guitar().0,
            guitar_mode: track.guitar_mode(),
            hoover_page: track.hoover_page(),
            drums808: track.drums808,
            decay909: track.decay909,
            drum_mix: track.drum_mix(),
            sampler: track.sample_program(),
            slice: if track.amen_slices() {
                let pads = track.sample_pads();
                pads.selected.map(|i| (i, pads.trims[usize::from(i)]))
            } else {
                None
            },
            saw: track.saw,
            wave: track.wave_program(),
            envelope_target: track.envelope_target,
            poly_keys: track.poly_keys,
            preset_since: self.nav.picker_feedback.map(|feedback| feedback.since),
            preset_role: self.nav.preset_role(),
            view: self.nav.view,
            inserts: track.inserts,
            insert_slot: self.nav.insert_slot(),
            mixer: self.mixer,
            solo: self.nav.solo,
            seq: self.seq,
            fx: self.fx,
            envelope: if matches!(track.assignment.part, Part::Mono | Part::Polysynth)
                && track.envelope_target == EnvelopeTarget::Modulation
                && synth.source == FilterEnvelopeSource::Filter
            {
                synth.envelope
            } else {
                track.voice_envelope
            },
            filter_source: synth.source,
            filter_depth: synth.depth,
            osc_shape: synth.shape,
            pwm_rate: synth.pwm_rate,
            half_gain,
            voice_tap: track.voice_tap,
        }
    }

    fn sel_lamp(&self) -> bool {
        match self.nav.view {
            View::Mixer | View::Channel => self.mixer.0[self.nav.focus.index()].enabled,
            View::BeatFx(crate::fx::BeatEffect::Echo) => {
                self.fx.echo_input_open && self.fx.delay.enabled
            }
            View::BeatFx(crate::fx::BeatEffect::Flanger) => {
                self.fx.flanger_target == Some(self.nav.focus)
            }
            View::BeatFx(crate::fx::BeatEffect::Slicer) => {
                self.fx.slicers[self.nav.focus.index()].enabled
            }
            View::BeatFx(crate::fx::BeatEffect::Filter) => {
                self.nav.filter_picks[self.nav.focus.index()].enabled
            }
            View::Lfo => self.tracks[self.nav.focus.index()].lfo.enabled,
            View::Arp => self.tracks[self.nav.focus.index()].arp.enabled,
            View::Fx => self.nav.insert_slot().is_some_and(|slot| {
                self.tracks[self.nav.focus.index()].inserts[usize::from(slot)].enabled()
            }),
            View::MasterFx(Some(row)) => self.fx.enabled(row),
            View::Envelope if self.nav.part() == Part::Hoover => {
                self.tracks[self.nav.focus.index()].hoover_page()
                    != crate::instrument::HooverPage::Times
            }
            View::Envelope
                if matches!(
                    self.nav.part(),
                    Part::Mono
                        | Part::Polysynth
                        | Part::Supersaw
                        | Part::Wavetable
                        | Part::Fm
                        | Part::Sampler
                ) =>
            {
                self.tracks[self.nav.focus.index()].envelope_target != EnvelopeTarget::Amp
            }
            View::Envelope if self.nav.part().is_kit() => self.tracks[self.nav.focus.index()]
                .drum_mix()
                .page
                .level_offset()
                .is_some(),
            View::Scope => self.seq.enabled[self.nav.focus.index()],
            View::SampleEdit | View::Envelope => self.tracks[self.nav.focus.index()].voice_tap,
            View::Sequencer => match self.seq.page {
                Some(SeqPage::Generate) => self.seq.preview_bars != 0,
                Some(SeqPage::Step | SeqPage::Jam | SeqPage::Take) => false,
                _ => self.seq.enabled[self.seq.channel.index()],
            },
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Labels {
    pub(super) quick_mix: bool,
    pub(super) beat_steps: wavegraph_fx::StepPattern,
    pub(super) clip_options: crate::clipboard::Options,
    pub(super) channel: Channel,
    pub(super) assignments: [Part; CHANNELS],
    pub(super) voice: Voice,
    pub(super) lfo: crate::lfo::Controls,
    pub(super) arp: crate::arp::Controls,
    pub(super) focus: Part,
    pub(super) bass: Controls,
    pub(super) bass_control: Option<Control>,
    pub(super) bass_preset: u8,
    pub(super) mode: VoiceMode,
    pub(super) memory: MemoryView,
    pub(super) hoover_page: crate::instrument::HooverPage,
    pub(super) hoover: wavegraph_hoover::Patch,
    pub(super) guitar: wavegraph_guitar::Params,
    pub(super) guitar_mode: crate::instrument::GuitarMode,
    pub(super) fm: crate::fm::Controls,
    pub(super) drums808: wavegraph_808::Controls,
    pub(super) decay909: [u8; 3],
    pub(super) drum_mix: crate::instrument::DrumMix,
    pub(super) sampler: crate::sampler::Program,
    pub(super) slice: Option<(u8, [u8; 2])>,
    pub(super) saw: SawControls,
    pub(super) wave: WaveProgram,
    pub(super) envelope_target: EnvelopeTarget,
    pub(super) poly_keys: [PolyKey; wavegraph_voices::keyboard::POLYPHONY],
    pub(super) preset_since: Option<u32>,
    pub(super) preset_role: PresetRole,
    pub(super) view: View,
    pub(super) inserts: [Insert; INSERT_SLOTS],
    pub(super) insert_slot: Option<u8>,
    pub(super) mixer: Mixer,
    pub(super) solo: Option<Channel>,
    pub(super) seq: Sequencer,
    pub(super) fx: Fx,
    pub(super) envelope: EnvelopeControls,
    pub(super) filter_source: FilterEnvelopeSource,
    pub(super) filter_depth: u8,
    pub(super) osc_shape: u8,
    pub(super) pwm_rate: wavegraph_monosynth::PwmRate,
    pub(super) half_gain: bool,
    pub(super) voice_tap: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Motion {
    pub(super) clipboard: crate::clipboard::Status,
    pub(super) song: crate::sequencer::song::Progress,
    pub(super) position: Option<Position>,
    pub(super) beat_step: u8,
    pub(super) transport: Option<Transport>,
    pub(super) bass_automation: Option<(Channel, Automation)>,
    pub(super) banks: [BankPosition; CHANNELS],
    pub(super) peaks: [u8; CHANNELS],
    pub(super) arp_notes: [Option<u8>; CHANNELS],
    pub(super) reduction: u8,
    pub(super) drums: [[DrumLamp; 6]; CHANNELS],
    pub(super) wave_frames: [u16; CHANNELS],
}

impl Motion {
    pub(super) fn shape_offset(&self, channel: Channel) -> u8 {
        self.bass_automation
            .filter(|(c, _)| *c == channel)
            .map_or(0, |(_, a)| a.shape_offset)
    }

    /// Wake pages with discrete motion even when their audio trace is quiet.
    fn display_changed(&self, old: &Self, nav: &Navigation) -> bool {
        let i = nav.focus.index();
        match nav.view {
            View::Clipboard => self.clipboard != old.clipboard,
            View::Scope | View::SampleEdit if nav.part() == Part::Sampler => {
                self.clipboard.take != old.clipboard.take
            }
            View::Mixer | View::Channel => self.peaks != old.peaks,
            View::MasterFx(_) => self.reduction != old.reduction,
            View::Arp => self.arp_notes[i] != old.arp_notes[i],
            View::Fx => self.shape_offset(nav.focus) != old.shape_offset(nav.focus),
            View::BeatFx(
                crate::fx::BeatEffect::Slicer
                | crate::fx::BeatEffect::Flanger
                | crate::fx::BeatEffect::Filter,
            ) => self.beat_step != old.beat_step,
            View::BeatFx(crate::fx::BeatEffect::Echo) => {
                self.position.map(|p| p.step) != old.position.map(|p| p.step)
            }
            View::Sequencer => {
                self.banks != old.banks
                    || self.song != old.song
                    || self.position.map(|p| p.step) != old.position.map(|p| p.step)
            }
            View::Scope | View::Envelope if nav.part().is_kit() => self.drums[i] != old.drums[i],
            View::Scope if nav.part() == Part::Wavetable => {
                self.wave_frames[i] != old.wave_frames[i]
            }
            View::Scope if nav.part() == Part::Bass => self.bass_automation != old.bass_automation,
            _ => false,
        }
    }
}

/// Renderer and DMA service timings in 24 MHz TIMER4 ticks. Peaks cover this boot.
#[derive(Clone, Copy, Default)]
pub struct Timing {
    pub(super) boot: u32,
    pub(super) visible: bool,
    pub(super) refill: u32,
    pub(super) playing_refill: u32,
    pub(super) commit: u32,
    pub(super) irq: u32,
    pub(super) overruns: u32,
    pub(super) worker: u32,
    pub(super) ready: u32,
    pub(super) margin: Option<i32>,
    pub(super) scan_margin: Option<i32>,
    pub(super) starving: bool,
    pub(super) worker_stack: Option<u32>,
    pub(super) silences: u32,
    pub(super) discards: u32,
    pub(super) last_discard: u32,
    pub(super) last_edit: u32,
}

#[derive(Clone, Copy)]
pub struct Frame {
    pub(super) trace: Trace,
    pub(super) labels: Labels,
}

#[fm1_rticx::app(dispatchers = [SOFT0, SOFT1, SOFT2, SOFT3])]
mod app {
    use super::render::{RenderBlock, Renderer, ScopeClock};
    use wavegraph_fm1_core::{Driver, OutputHealth, Refilled, peer};
    wavegraph_fm1_core::dsp_worker!(static DSP: Renderer);
    use super::{Frame, Labels, Motion, Performance, Settings, Timing};
    use crate::{
        bumper::Bumper,
        capture::{Capture, FLAT, SLICER_SILENCE, Scale, ScopeUpdates},
        inserts::ChannelInserts,
        instrument::{
            AudioProcess, BUS_COUNT, DRY_HEADROOM, FxMixer, FxNode, GuitarMode, GuitarPlayer,
            Instrument, Master, Node, Note, Part, Programs, RoutedEvents,
        },
        keys::{
            BLACK_KEYS, DrumTap, KeyMap, Keys, MidiAction, MidiEvent, PanelPads, Piano, Press,
            STEP_KEYS, decode_input,
        },
        midi_out::OutputQueue,
        mixer::{Mixer, Sends},
        overload::Overloads,
        panel::{
            CHANNELS, Channel, EditButton, Navigation, PageButton, SaveButton, SceneKey, SelButton,
            View, pattern_lamps, pattern_press_lamp,
        },
        quick_mix::{self, MUTE_KEYS},
        remote::{Responder, Snapshot, TransportCommand, TransportInbox},
        screen::Screen,
        sequencer::{
            DrumKits, SeqPage, Sequencer,
            bank::{flash, transfer::Import},
            edit::{Address, BankAction, EDITS, Recorder},
            generate::Roll,
            pattern::Slot,
            save::{Phase, SaveStatus},
            song::{Progress, Song},
        },
    };
    use core::pin::pin;
    use fm1_audio::{FRAME_RATE, OUTPUT_FRAMES, Output, Refill, Stats};
    use fm1_controls::{
        Button, Encoder, Gesture, Leds, PianoKey, PianoTouch, PlayLedState, Scan, TapHold,
        TouchControls,
    };
    use fm1_rticx::{
        bsp::{
            Cpu0,
            display::{DisplayPort, SpiClock, on_spi1_interrupt},
            storage::StoragePort,
            time::{Timers, cycles, ticks},
            trs_midi::MidlyRx,
            usb_midi::{Identity, MidiDevice, PacketBuffer, UsbLog, on_usb0_interrupt},
        },
        rticx::asynchronous::{
            channel::{Receiver, Sender},
            make_channel,
        },
        time::{Clock, DeadlineClock, ExtU32, Timebase, Timer5, TimerSlot},
    };
    use futures_util::future::{Either, select};
    use heapless::Vec;
    use static_cell::{ConstStaticCell, StaticCell};
    use wavegraph_core::sample::I24;
    use wavegraph_dsp::{
        control::{Controller, EditQueue, Revision},
        mailbox,
    };
    use wavegraph_fx::{ChannelMixer, Delay, REVERB_SAMPLES, Reverb};
    use wavegraph_wavetable::Tuning;

    const SCANS: usize = 8;
    const SWEEPS: usize = 4;
    const MIDI_EVENTS: usize = 32;
    const PIANO_KEYS: usize = PianoKey::COUNT as usize;

    // Keep velocity and button edges from the same physical sweep together.
    pub struct Sweep {
        scan: Scan,
        touch: PianoTouch,
        tick: u32,
        now: u32,
        missed_releases: Option<u32>,
    }

    pub struct PanelFrame {
        sel: bool,
        echo_step_edited: bool,
        quick_mix: bool,
        faders: [(bool, u8); CHANNELS],
        scan: Scan,
        seq: Sequencer,
        nav: Navigation,
        pads: [PanelPads; CHANNELS],
        held: Vec<Press, PIANO_KEYS>,
    }

    const RATE_HZ: u32 = (FRAME_RATE.0 + FRAME_RATE.1 / 2) / FRAME_RATE.1;
    // Keep the native-rate dotted-eighth tap. Size the two companded rings
    // for the maximum supported delay (four beats at 30 BPM), rather than
    // retaining unused history at the expense of the CPU0 stack margin.
    const SHORT_ECHO: usize = RATE_HZ as usize * 3 / 8;
    const LONG_ECHO: usize = (RATE_HZ as usize * 8).div_ceil(16) + 1;
    const _: () = assert!((LONG_ECHO - 1) * 16 >= RATE_HZ as usize * 8);

    // Keep the strings outside the channel player union. Initialize each bank
    // in place so startup never needs a four-strip temporary on the stack.
    #[inline(never)]
    fn take_guitars() -> [&'static mut GuitarPlayer; CHANNELS] {
        static STRINGS: [StaticCell<GuitarPlayer>; CHANNELS] =
            [const { StaticCell::new() }; CHANNELS];
        STRINGS
            .each_ref()
            .map(|slot| slot.init_with(|| GuitarPlayer::Empty))
    }

    // The panel owns REC and STEP. Publish the same playing mode used by
    // live keys so the recorder can distinguish a chord from a slide.
    #[derive(Clone, Copy, Default)]
    pub struct KeySettings {
        map: KeyMap,
        house: bool,
        guitar: GuitarMode,
    }

    pub struct ScopeBlock {
        samples: [i32; OUTPUT_FRAMES],
        visible: bool,
        clock: ScopeClock,
        labels: Option<Labels>,
        gap: bool,
    }

    #[shared]
    struct Shared {
        settings: Performance,
        bumper: Bumper,
        leds: (Leds, [KeySettings; CHANNELS]),
        drum_steps: u16,
        frame: Frame,
        battery_low: bool,
        help_visible: bool,
        overloads: Overloads,
        timing: Timing,
        stream: (AudioState, Option<Playback>),
        flash: Option<Cpu0<StoragePort>>,
        save_phase: Phase,
        bank_writer: Option<flash::Writer>,
        bank_import: Import,
        motion: Motion,
        desired_gain: bool,
        midi_epoch: u32,
        outbox: OutputQueue,
        remote_snapshot: Snapshot,
        remote_transport: TransportInbox,
    }

    // RTICX keeps its main frame while interrupt tasks run. Initialize the graph
    // in a separate frame and hand the audio task its permanent SRAM storage.
    #[inline(never)]
    fn initialize_graph(
        guitars: [&'static mut GuitarPlayer; CHANNELS],
    ) -> &'static mut Instrument<'static> {
        // SAFETY: all voices read the same immutable phase table from upper flash.
        #[unsafe(link_section = ".fm1_assets")]
        static TUNING: Tuning = Tuning::new(FRAME_RATE.0, FRAME_RATE.1).expect("audio clock");
        static DRUMS: StaticCell<DrumKits> = StaticCell::new();
        static PLAYERS: [StaticCell<Node<'static>>; CHANNELS] =
            [const { StaticCell::new() }; CHANNELS];
        // Keep the four channel queues in SRAM throughout RTICX initialization.
        static EVENTS: ConstStaticCell<[RoutedEvents; CHANNELS]> =
            ConstStaticCell::new([const { RoutedEvents::new() }; CHANNELS]);
        static PROGRAMS: StaticCell<Programs> = StaticCell::new();
        static REVERB_STORAGE: ConstStaticCell<[i32; REVERB_SAMPLES]> =
            ConstStaticCell::new([0; REVERB_SAMPLES]);
        static DELAY_STORAGE: ConstStaticCell<[i16; SHORT_ECHO]> =
            ConstStaticCell::new([0; SHORT_ECHO]);
        static MID: ConstStaticCell<[u8; LONG_ECHO]> = ConstStaticCell::new([0; LONG_ECHO]);
        static LONG: ConstStaticCell<[u8; LONG_ECHO]> = ConstStaticCell::new([0; LONG_ECHO]);
        const PUMP_SAMPLES: usize = crate::bass::space::echo_samples(RATE_HZ);
        static PUMP: ConstStaticCell<[i16; PUMP_SAMPLES]> = ConstStaticCell::new([0; PUMP_SAMPLES]);
        const PLATE_SAMPLES: usize = crate::bass::space::plate_samples(RATE_HZ);
        static PLATE: ConstStaticCell<[f32; PLATE_SAMPLES]> =
            ConstStaticCell::new([0.0; PLATE_SAMPLES]);
        type Effects = (
            FxMixer,
            FxNode<Reverb<'static>>,
            FxNode<Delay<'static>>,
            Master<'static>,
        );
        static EFFECTS: StaticCell<Effects> = StaticCell::new();
        static INSERTS: StaticCell<ChannelInserts> = StaticCell::new();
        type Nodes = [&'static mut AudioProcess<'static>; 9];
        static NODES: StaticCell<Nodes> = StaticCell::new();
        let programs = PROGRAMS.init_with(|| Programs::decode().expect("built-in programs"));
        let drums = DRUMS.init_with(|| DrumKits::new(FRAME_RATE));
        let kernels = crate::simd::Kernels::detect();
        let mut guitars = guitars.into_iter();
        let [one, two, three, four] = PLAYERS.each_ref().map(|cell| {
            cell.init_with(|| {
                Node::new(
                    &TUNING,
                    drums,
                    FRAME_RATE.0 as f32 / FRAME_RATE.1 as f32,
                    kernels,
                    guitars.next().expect("one guitar per channel"),
                )
            })
        });
        let (mixer, reverb, delay, master) = EFFECTS.init_with(|| {
            (
                FxMixer(
                    ChannelMixer::new()
                        .with_boost()
                        .with_dry_headroom(DRY_HEADROOM),
                ),
                FxNode(Reverb::new(REVERB_STORAGE.take())),
                FxNode(
                    Delay::with_rate(DELAY_STORAGE.take(), FRAME_RATE)
                        .and_then(|d| d.with_long_taps(MID.take(), LONG.take()))
                        .expect("echo history"),
                ),
                Master::new(RATE_HZ, PUMP.take(), PLATE.take(), kernels),
            )
        });
        let inserts = INSERTS.init_with(|| ChannelInserts::new(RATE_HZ, kernels));
        let nodes =
            NODES.init_with(|| [one, two, three, four, mixer, reverb, delay, inserts, master]);
        static INSTRUMENT: StaticCell<Instrument<'static>> = StaticCell::new();
        let instrument = INSTRUMENT.init_with(|| {
            programs
                .bind(nodes, EVENTS.take(), FRAME_RATE, kernels)
                .expect("instrument ports")
        });
        for half in [true, false] {
            instrument
                .set_half_gain(half)
                .expect("both fixed routes fit");
        }
        instrument
    }

    // RTICX's entry frame remains live on the CPU0 user stack after init.
    // Drop boot-only temporaries before the supervisor stack starts serving IRQs.
    #[init]
    #[inline(never)]
    fn init() -> (Shared, TaskInits) {
        // SAFETY: RTICX init runs once on CPU0 with interrupts disabled.
        // The reset prefix held CPU1 before CRT and the linker reserves
        // its stacks and render slot for the lifetime of the application.
        let (board, startup) = unsafe { DSP.boot() };
        let boot = startup.status() as u32;
        let identity = Identity {
            vendor_id: 0x1209,
            product_id: 0x0001,
            manufacturer: "fm1-rust",
            product: "WaveGraph FM-1",
        };
        #[cfg(feature = "qualified-usb")]
        let board = crate::usb_midi::recover(board, identity);
        let mut storage = board.take_storage().expect("one flash port");
        let (patterns, song) = flash::mount(&mut storage);
        crate::assets::mount_samples();
        #[cfg(feature = "firmware-hub")]
        let power = board.take_power().expect("one power controller");
        let mut seq = Sequencer::INITIAL;
        seq.jam.song = song;
        if !patterns.available() {
            seq.save = SaveStatus::Unavailable;
        }
        let port = board.take_usb().expect("one USB device");
        #[cfg(not(feature = "qualified-usb"))]
        let usb = port.try_into_midi(identity).ok();
        #[cfg(feature = "qualified-usb")]
        let (usb, usb_capture) = crate::usb_midi::start(port, identity);
        #[cfg(feature = "qualified-usb")]
        static USB_STAGING: ConstStaticCell<fm1_audio::OutputBlock> =
            ConstStaticCell::new([[0; 2]; OUTPUT_FRAMES]);
        let timers = board.timers.with_panel_scan_rate();
        // Keep one high-resolution slot each for CPU1 startup, USB (including
        // Hub shutdown), and the save task. A 1 ms wait on Clock is zero ticks.
        static COARSE: ConstStaticCell<[TimerSlot; 4]> =
            ConstStaticCell::new([const { TimerSlot::EMPTY }; 4]);
        static PRECISE: ConstStaticCell<[TimerSlot; 3]> =
            ConstStaticCell::new([const { TimerSlot::EMPTY }; 3]);
        DeadlineClock::start_with_slots::<2>(board.timer2.into_alarm(), PRECISE.take());
        let timer = Clock::start_with_slots(timers, COARSE.take());
        let clock = timer.clock();
        // Keep the DMA-sized buses out of the task initializer and its stack.
        static BUSES: ConstStaticCell<[[I24; OUTPUT_FRAMES]; BUS_COUNT]> =
            ConstStaticCell::new([[I24::SILENCE; OUTPUT_FRAMES]; BUS_COUNT]);
        // Finish constructing the strings before allocating the graph's
        // stack frame. Nesting the two leaves almost no CPU0 boot margin
        // with a separate sampler program for every recording on each strip.
        let instrument = initialize_graph(take_guitars());
        // SAFETY: the reset prefix clears this linker-reserved SRAM, including
        // the StaticCell flag, before main. The unique slot moves between tasks.
        #[unsafe(link_section = ".wavegraph.job")]
        static SLOT: StaticCell<RenderBlock> = StaticCell::new();
        let slot = SLOT.init_with(|| RenderBlock::new(BUSES.take()));
        // Start the panel with the same rack before handing the slot to CPU1.
        // Only the panel needs the mounted song until its first publication.
        static INPUT_SETTINGS: StaticCell<Settings> = StaticCell::new();
        let initial = INPUT_SETTINGS.init_with(|| slot.settings);
        initial.seq = seq;

        static GATE: ConstStaticCell<mailbox::Mailbox<()>> =
            ConstStaticCell::new(mailbox::Mailbox::new());
        let (release, gate) = GATE.take().split();

        static EDITS: ConstStaticCell<EditQueue<bool>> = ConstStaticCell::new(EditQueue::new());
        // Start the muted graph now. StartAudio can wait for CPU1 while
        // the panel runs, or leave the display alive to report a boot fault.
        let (editor, driver) =
            startup.prime(slot, EDITS.take(), || Renderer::new(instrument, gate));
        let (raw, sweeps) = make_channel!(Sweep, SWEEPS);
        static LAMPS: ConstStaticCell<mailbox::Mailbox<Leds>> =
            ConstStaticCell::new(mailbox::Mailbox::new());
        let (publish, lamps) = LAMPS.take().split();
        let (scans, input) = make_channel!(PanelFrame, SCANS);
        let (wake_usb, outbound) = make_channel!((), 1);
        let (midi_out, midi_in) = make_channel!(MidiEvent, MIDI_EVENTS);
        // The RTICX entry frame lives on the user stack while interrupts run.
        // Keep full MIDI chords in SRAM alongside the key-owner tables.
        static CHORDS: ConstStaticCell<[wavegraph_arp::Chord; CHANNELS]> =
            ConstStaticCell::new([const { wavegraph_arp::Chord::new() }; CHANNELS]);
        static KEYS: ConstStaticCell<Keys<PIANO_KEYS>> = ConstStaticCell::new(Keys::new());
        static PIANO: ConstStaticCell<Piano<PIANO_KEYS>> = ConstStaticCell::new(Piano::new());
        static HELD: ConstStaticCell<Vec<Press, PIANO_KEYS>> = ConstStaticCell::new(Vec::new());
        static CAPTURE: StaticCell<Capture> = StaticCell::new();
        // Observe can be interrupted with one block in hand while two more
        // queue up. Transfer ownership of each buffer so ALNK0 never copies
        // an entire trace and label set under the channel's interrupt mask.
        static SCOPES: [StaticCell<ScopeBlock>; 3] = [const { StaticCell::new() }; 3];
        let (tap, blocks) = make_channel!(&'static mut ScopeBlock, 2);
        let (mut recycle, free) = make_channel!(&'static mut ScopeBlock, 3);
        for slot in &SCOPES {
            let block = slot.init_with(|| ScopeBlock {
                samples: [0; OUTPUT_FRAMES],
                visible: false,
                clock: ScopeClock::Voice { bass_cycle: None },
                labels: None,
                gap: false,
            });
            assert!(recycle.try_send(block).is_ok());
        }
        let (edit_wake, edit_requests) = make_channel!((), 1);
        // CPU0 tasks each own a sender. One pending wake covers every change
        // until Draw reads the next snapshot. CPU1 only uses the mailboxes.
        let (draw_wake, updates) = make_channel!((), 1);
        let mut controls = board.panel.into_touch_controls();
        controls.enable_battery();
        let mut leds = Leds::default();
        leds.set_play(PlayLedState::Red);
        leds.set(Button::Sel, initial.sel_lamp());
        (
            Shared {
                settings: Performance {
                    settings: *initial,
                    revision: 0,
                    chords: CHORDS.take(),
                    pending_tracks: 0,
                },
                bumper: Bumper::default(),
                leds: (leds, [KeySettings::default(); CHANNELS]),
                drum_steps: 0,
                frame: Frame {
                    trace: FLAT,
                    labels: initial.labels(false),
                },
                battery_low: false,
                help_visible: false,
                overloads: Overloads::default(),
                timing: Timing {
                    boot,
                    ..Timing::default()
                },
                stream: (AudioState::Idle, None),
                flash: Some(storage.into()),
                save_phase: Phase::Idle,
                bank_writer: Some(patterns),
                bank_import: Import::Idle,
                motion: Motion::default(),
                desired_gain: false,
                midi_epoch: 0,
                outbox: OutputQueue::default(),
                remote_snapshot: Snapshot::default(),
                remote_transport: TransportInbox::default(),
            },
            TaskInits {
                save_patterns: SavePatterns {},
                start_audio: StartAudio {
                    draw_wake: draw_wake.clone(),
                    port: Some(board.audio.into()),
                    driver,
                },
                audio: Audio {
                    draw_wake: draw_wake.clone(),
                    output_health: OutputHealth::default(),
                    silent_half: false,
                    paused: false,
                    deadline: None,
                    release,
                    half_gain: false,
                    pending_edit: None,
                    gated: false,
                    #[cfg(feature = "qualified-usb")]
                    usb_capture,
                    #[cfg(feature = "qualified-usb")]
                    usb_staging: USB_STAGING.take(),
                    wake_usb: usb.as_ref().map(|_| wake_usb),
                    playback: None,
                    tap,
                    free,
                    scope_updates: ScopeUpdates::default(),
                    stats: Stats::default(),
                },
                matrix: Matrix {
                    timer,
                    controls: controls.into(),
                    raw,
                    lamps,
                    leds,
                    missed_releases: None,
                },
                panel: Panel {
                    draw_wake: draw_wake.clone(),
                    sweeps,
                    publish,
                    piano: PIANO.take(),
                    nav: Navigation::INITIAL,
                    seq,
                    saved_song: song,
                    scans,
                    leds,
                    octave_chord: TapHold::new(2 * Timers::CRYSTAL_HZ),
                    edit_button: EditButton::default(),
                    step_exit: None,
                    sel_button: SelButton::default(),
                    home_button: TapHold::new(60),
                    save_button: SaveButton::default(),
                    quick_mix: quick_mix::button(),
                    faders: Mixer::INITIAL,
                    echo_step_edited: false,
                    pattern_pressed_at: None,
                    drum_taps: None,
                    recorder: Recorder::default(),
                    roll: None,
                },
                input: Input {
                    input,
                    alternate_sends: [Sends::GUITAR; CHANNELS],
                    last_drum_row: None,
                    midi: midi_in,
                    trs: board.trs_midi.into_rx().into_midly().into(),
                    keys: KEYS.take(),
                    held: HELD.take(),
                    edit_wake,
                    settings: initial,
                },
                edit: Edit {
                    editor,
                    requests: edit_requests,
                },
                observe: Observe {
                    draw_wake,
                    blocks,
                    recycle,
                    capture: CAPTURE.init_with(Capture::new),
                    previous: None,
                },
                usb: Usb {
                    device: usb.map(Cpu0::from),
                    #[cfg(feature = "firmware-hub")]
                    power: power.into(),
                    clock,
                    midi: midi_out,
                    outbound,
                    remote: Responder::new(),
                },
                draw: Draw {
                    updates,
                    port: Some(board.display.into()),
                    clock,
                },
            },
        )
    }

    #[post_init]
    fn start() {
        StartAudio::spawn(()).expect("one audio startup");
        Panel::spawn(()).expect("one panel task");
        Edit::spawn(()).expect("one edit task");
        Input::spawn(()).expect("one input task");
        Observe::spawn(()).expect("one scope task");
        Draw::spawn(()).expect("one display task");
        Usb::spawn(()).expect("one USB task");
    }

    // A sweep ends just as column 0 lights. If processing that sweep
    // delays the next 100 us tick, column 0 stays on too long and column
    // 1 (SEQ, D5, and OCT+) loses the same time before the next edge.
    // Let the scanner preempt both the panel task and the audio refill.
    #[task(binds = TIMER5, priority = 6)]
    struct Matrix {
        timer: Timer5,
        controls: Cpu0<TouchControls>,
        raw: Sender<'static, Sweep, SWEEPS>,
        lamps: mailbox::Receiver<'static, Leds>,
        leds: Leds,
        missed_releases: Option<u32>,
    }

    impl RticTask for Matrix {
        // SAFETY: startup copies the column handler to executable SRAM.
        #[unsafe(link_section = ".data.wavegraph_panel")]
        #[inline(never)]
        fn exec(&mut self) {
            self.timer.on_interrupt();
            // A late update leaves the previous lamps driven. Never wait
            // for the sequencer while a velocity probe shares an LED line.
            if let Some(leds) = self.lamps.try_recv() {
                self.leds = leds;
            }
            let Some((scan, touch)) = self.controls.scan(&self.leds) else {
                return;
            };

            // Each sweep takes 11 ticks. If the task falls four sweeps
            // behind, preserve key-ups until a later sweep can carry them.
            // A lost release could otherwise leave a note sounding forever.
            let sweep = Sweep {
                scan,
                touch,
                tick: ticks(),
                now: cycles(),
                missed_releases: self.missed_releases,
            };
            if self.raw.try_send(sweep).is_ok() {
                self.missed_releases = None;
            } else {
                let released = self.missed_releases.get_or_insert(0);
                for key in scan.released_keys() {
                    *released |= 1 << key.index();
                }
            }
        }
    }

    #[async_task(priority = 5, shared = [leds, drum_steps, motion, timing, battery_low, help_visible, save_phase, remote_transport, bank_import])]
    struct Panel {
        draw_wake: Sender<'static, (), 1>,
        sweeps: Receiver<'static, Sweep, SWEEPS>,
        publish: mailbox::Sender<'static, Leds>,
        piano: &'static mut Piano<PIANO_KEYS>,
        nav: Navigation,
        seq: Sequencer,
        saved_song: Song,
        scans: Sender<'static, PanelFrame, SCANS>,
        leds: Leds,
        octave_chord: TapHold,
        edit_button: EditButton,
        step_exit: Option<Channel>,
        sel_button: SelButton,
        home_button: TapHold,
        save_button: SaveButton,
        quick_mix: TapHold,
        faders: Mixer,
        echo_step_edited: bool,
        pattern_pressed_at: Option<u32>,
        drum_taps: Option<(Slot, wavegraph_909::Voice, [DrumTap; 16])>,
        recorder: Recorder,
        roll: Option<Roll>,
    }

    impl RticAsyncTask for Panel {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            while let Ok(sweep) = self.sweeps.recv().await {
                self.process(sweep);
                // Only complete lamp images cross the task boundary. If
                // catching up, the next sweep publishes the state again.
                let _ = self.publish.try_send(self.leds);
            }
        }
    }

    impl Panel {
        // A gap can hide both a chord and its release. Cancel pending
        // holds without interpreting an unseen release as a tap or save.
        #[inline(never)]
        fn cancel_gestures(&mut self) {
            self.home_button.cancel();
            self.quick_mix.cancel();
            self.octave_chord.cancel();
            self.sel_button = SelButton::default();
            self.save_button.cancel_hold();
            self.step_exit = None;
            self.drum_taps = None;
            self.seq.end_drum_gesture();
            self.shared().help_visible.lock(|flag| *flag = false);
            self.shared().timing.lock(|t| t.visible = false);
            let _ = self.draw_wake.try_send(());
        }

        // Only the column handler needs to run from SRAM. Keep the
        // once-per-sweep work in flash alongside the page handlers.
        #[inline(never)]
        fn process(
            &mut self,
            Sweep {
                scan,
                touch,
                tick,
                now,
                missed_releases,
            }: Sweep,
        ) {
            if missed_releases.is_some() {
                self.cancel_gestures();
            }
            let missed_releases = missed_releases.unwrap_or_default();
            let low = scan.battery_low() == Some(true);
            if self
                .shared()
                .battery_low
                .lock(|old| core::mem::replace(old, low) != low)
            {
                let _ = self.draw_wake.try_send(());
            }
            // Start with the UI button lamps each sweep, then add the physical key lamps.
            let (base, key_settings) = self.shared().leds.lock(|leds| *leds);
            self.leds = base;
            let song = self.shared().motion.lock(|m| m.song);
            self.seq.follow_song(song, &self.nav.rack);
            self.save_sequence(&scan, song);
            // This task owns the sequencer. Publishing through its ordinary
            // snapshot keeps remote transport changes across every later scan.
            if let Some(command) = self.shared().remote_transport.lock(TransportInbox::take) {
                self.recorder = Recorder::default();
                command.apply(&mut self.seq);
            }
            if self.seq.save != SaveStatus::Saving && scan.pressed(Button::Play) {
                self.seq.transport.toggle();
                if !self.seq.transport.playing() && self.seq.page == Some(SeqPage::Record) {
                    self.seq.back();
                }
            }
            let home = self.home_tap(&scan, tick);
            let page = [
                (Button::Fx, PageButton::Fx),
                (Button::Env, PageButton::Env),
                (Button::Lfo, PageButton::Lfo),
                (Button::Arp, PageButton::Arp),
                (Button::Seq, PageButton::Seq),
            ]
            .into_iter()
            .find(|(button, _)| scan.pressed(*button))
            .map(|(_, page)| page);
            let other_page =
                page.is_some() || scan.pressed(Button::Edit) || scan.pressed(Button::Rec);
            let release_glo = scan.released(Button::Glo);
            // The last detent may share a sweep with GLO-up. Finish it on the fader.
            let finishing_mix = self.quick_mix.is_held() && release_glo && !other_page && !home;
            let glo = if scan.is_down(Button::Glo) || release_glo {
                self.glo_page(&scan, tick, other_page)
            } else {
                None
            };
            let page = glo.or(page).or_else(|| home.then_some(PageButton::Home));
            let quick_mix = finishing_mix || self.quick_mix.is_held();
            // SEL and EDIT are five columns apart. If EDIT arrives first,
            // allow one full sweep for SEL before returning to the bank,
            // where the same drum key would start a new pattern.
            let in_step = self.seq.page == Some(SeqPage::Step)
                && page.is_none()
                && !scan.pressed(Button::Rec)
                && scan.encoder_delta(Encoder::Presets) == 0;
            let pressed = scan.pressed(Button::Edit);
            let settle = in_step && pressed && !scan.is_down(Button::Sel);
            let pending = self.step_exit == Some(self.nav.focus) && in_step;
            self.step_exit = settle.then_some(self.nav.focus);
            let previous_view = self.nav.view;
            let previous_channel = self.nav.focus;
            let previous_insert_slot = self.nav.insert_slot();
            let mut presets = scan.encoder_delta(Encoder::Presets);
            let down = scan.is_down(Button::Edit);
            let edit = if page.is_none()
                && (self.nav.instrument_swap.is_some() || (pressed && self.nav.can_swap()))
            {
                self.edit_button
                    .assignment(&mut self.nav, pressed, down, tick, &mut presets)
            } else {
                self.edit_button.update(
                    page.is_none() && self.seq.page == Some(SeqPage::Pattern),
                    pending || (pressed && !settle),
                    down,
                    tick,
                )
            };
            if page.is_some() && self.nav.instrument_swap.is_some() && presets != 0 {
                // A page shortcut also takes the final turn on the fixed channel.
                self.nav.turn(0, core::mem::take(&mut presets));
            }
            let other_page_button = page.is_some();
            if home && self.nav.at_instrument_home() {
                self.nav.press(PageButton::Seq);
                self.seq.open_jam_from_home();
            } else if let Some(button) = page.or(edit)
                && !(home && self.seq.back())
            {
                self.nav.press(button);
            }
            let select = scan.encoder_delta(Encoder::Select);
            if !home && !quick_mix && (select != 0 || presets != 0) {
                self.nav.turn(select, presets);
            }
            let algorithm = scan.encoder_delta(Encoder::Algorithm);
            if !quick_mix {
                self.nav.turn_algorithm(algorithm);
            }
            // Keep the detent time in the navigation snapshot even if the scan queue is full.
            let channel_changed = self.nav.focus != previous_channel;
            if home
                || channel_changed
                || self.nav.view != previous_view
                || self.nav.insert_slot() != previous_insert_slot
            {
                self.nav.picker_feedback = None;
            }
            self.nav.poll_pickers(
                tick,
                !home && !quick_mix && presets != 0,
                !home && !quick_mix && algorithm != 0,
            );
            if self.nav.view == View::Clipboard {
                self.clipboard_knobs(&scan);
            }
            let song_page = matches!(self.seq.page, Some(SeqPage::Jam | SeqPage::Take))
                && self.nav.view == View::Sequencer;
            let rec = scan.pressed(Button::Rec) && (song_page || !self.record_clipboard(&scan));
            if rec && self.nav.view != View::Sequencer {
                self.nav.press(PageButton::Seq);
            }
            let sel = if quick_mix
                || self.nav.view.is_mixer()
                || scan.is_down(Button::Sel)
                || scan.released(Button::Sel)
            {
                self.select_and_mix(&scan, quick_mix, tick)
            } else {
                false
            };
            if (self.nav.view == View::Sequencer) != self.seq.page.is_some() {
                self.seq.toggle_page();
            }
            if !home && !quick_mix && self.nav.view == View::Sequencer {
                self.turn_sequencer(&scan, select);
            }
            if (channel_changed || self.seq.page != Some(SeqPage::Generate))
                && (self.roll.is_some() || self.seq.preview_bars != 0)
            {
                self.cancel_roll();
            }
            if self.nav.view == View::Sequencer {
                self.edit_sequence(
                    &scan,
                    rec,
                    channel_changed,
                    edit.filter(|_| !other_page_button),
                    key_settings[self.nav.focus.index()].house,
                    self.seq.can_save(song),
                );
            }
            self.leds.set_play(if self.seq.transport.playing() {
                PlayLedState::Green
            } else {
                PlayLedState::Red
            });
            let recording_lamp = (self.nav.view == View::Clipboard
                || self.nav.clip_request.options.tape)
                && self.shared().motion.lock(|m| match m.clipboard.state {
                    crate::clipboard::State::Armed => tick & 16 == 0,
                    crate::clipboard::State::Recording | crate::clipboard::State::Dubbing => true,
                    _ => false,
                });
            self.leds.set(
                Button::Rec,
                recording_lamp
                    || self.seq.page == Some(SeqPage::Record)
                    || (self.seq.jam.recording && (song.recording || tick & 16 == 0)),
            );
            let blink = tick & 32 == 0;
            if (quick_mix || self.nav.view.has_solo_button())
                && self.nav.solo == Some(self.nav.focus)
            {
                self.leds.set(Button::Sel, blink);
            }
            self.leds.set(
                Button::Edit,
                (self.nav.instrument_swap.is_some() && blink)
                    || matches!(self.seq.page, Some(SeqPage::Step | SeqPage::Generate))
                    || matches!(
                        self.nav.view,
                        View::VoiceMode | View::SampleEdit | View::BeatFx(_)
                    ),
            );
            self.nav.page_lamps(&mut self.leds, quick_mix);
            // Time the recovery chord against the crystal even if scan interrupts run late.
            let both = scan.is_down(Button::OctaveDown) && scan.is_down(Button::OctaveUp);
            if self.octave_chord.update_level(both, now) {
                peer::download();
            }
            if both {
                self.piano.octave = 0;
            } else if scan.pressed(Button::OctaveDown) {
                self.piano.shift_octave(-1);
            } else if scan.pressed(Button::OctaveUp) {
                self.piano.shift_octave(1);
            }
            let octave = self.piano.octave;
            // At 24 MHz these bits toggle every 350 ms and 175 ms respectively.
            let lit = match octave.unsigned_abs() {
                1 => now & (1 << 23) == 0,
                2 => now & (1 << 22) == 0,
                _ => true,
            };
            self.leds.set(Button::OctaveDown, octave < 0 && lit);
            self.leds.set(Button::OctaveUp, octave > 0 && lit);
            let channel = self.nav.focus;
            let assignment = self.nav.rack.assignments[channel.index()];
            let rows = self.seq.drum_row(assignment.part).is_some();
            if let Some((slot, _, _)) = &self.drum_taps
                && (!rows
                    || channel_changed
                    || *slot != self.seq.slot(channel, assignment.part)
                    || scan.encoder_delta(Encoder::Knob2) != 0
                    || quick_mix
                    || self.seq.save == SaveStatus::Saving
                    || edit == Some(PageButton::Edit))
            {
                self.drum_taps = None;
                self.seq.end_drum_gesture();
            }
            // Releases always reach their original owners, including across page changes.
            for key in PianoKey::all()
                .filter(|key| scan.released(*key) || missed_releases & (1 << key.index()) != 0)
            {
                self.recorder.release(key.midi_note());
                self.piano
                    .event(channel, assignment, MidiAction::Off(key.midi_note()));
            }
            if self.seq.page == Some(SeqPage::Record) || self.recorder.at.is_some() {
                self.recorder
                    .set_guitar_mode(key_settings[channel.index()].guitar);
                self.record_position(assignment.part, key_settings[channel.index()].house);
            }
            if self.nav.view == View::BeatFx(crate::fx::BeatEffect::Filter) {
                Self::filter_keys(
                    &mut self.leds,
                    &scan,
                    &mut self.nav.filter_picks[channel.index()],
                );
            } else if let Some(pattern) = self.nav.beat_pattern_mut() {
                let changed = Self::beat_keys(&mut self.leds, &scan, pattern);
                self.echo_step_edited |=
                    changed && self.nav.view == View::BeatFx(crate::fx::BeatEffect::Echo);
            } else if self.seq.page == Some(SeqPage::Generate) {
                if self.seq.generator.pitched(assignment.part) {
                    for key in PianoKey::all() {
                        self.leds
                            .set(key, self.seq.generator.is_root(key.midi_note()));
                    }
                }
            } else if self.seq.page == Some(SeqPage::Pattern) {
                self.pattern_keys(
                    &scan,
                    channel_changed,
                    tick,
                    now,
                    key_settings[channel.index()].house,
                    quick_mix,
                );
            } else if rows {
                self.drum_keys(&scan, &touch, quick_mix);
            } else {
                self.pattern_pressed_at = None;
                self.seq.pressed_key_dark = false;
                let jam = self.seq.page == Some(SeqPage::Jam);
                let save = scan.is_down(Button::Save);
                let keys = key_settings[channel.index()];
                let slices = assignment.part == Part::Sampler && keys.map == KeyMap::Slices;
                if slices {
                    for note in crate::assets::PAD_NOTES.into_iter().chain([60]) {
                        let key = PianoKey::from_midi_note(note).expect("physical sampler pad");
                        if jam && SceneKey::from_key(key.index(), save).is_some() {
                            continue;
                        }
                        self.leds.set(key, true);
                    }
                }
                for key in scan.held_keys() {
                    if jam && let Some(action) = SceneKey::from_key(key.index(), save) {
                        if scan.pressed(key) {
                            self.scene_key(action, save);
                        }
                        continue;
                    }
                    if quick_mix && MUTE_KEYS.contains(&key.index()) {
                        continue;
                    }
                    let number = key.midi_note();
                    if slices && number != 60 && !crate::assets::PAD_NOTES.contains(&number) {
                        continue;
                    }
                    self.leds.set(key, !slices);
                    if scan.pressed(key) {
                        let velocity = match touch.velocity(key) {
                            Some(velocity) => velocity,
                            None if assignment.part.is_kit() || slices => 127,
                            None => continue,
                        };
                        let physical = Note { number, velocity };
                        self.strike_key(channel, assignment, physical, keys, &scan);
                    }
                }
                if jam {
                    self.scene_lamps(song, tick);
                }
            }
            if quick_mix {
                for (i, index) in MUTE_KEYS.into_iter().enumerate() {
                    let key = PianoKey::new(index).expect("physical mute key");
                    self.leds.set(key, self.faders.0[i].enabled);
                }
            }
            if !self.scans.is_full() {
                let _ = self.scans.try_send(PanelFrame {
                    sel,
                    echo_step_edited: core::mem::take(&mut self.echo_step_edited),
                    quick_mix,
                    faders: self.faders.0.map(|strip| (strip.enabled, strip.level)),
                    scan,
                    seq: self.seq.snapshot(song),
                    nav: quick_mix::display(self.nav, quick_mix),
                    pads: self.piano.pads,
                    held: self.piano.held.clone(),
                });
            }
        }
    }

    impl Panel {
        // Keep bank handling in flash with the SAVE button handler. The panel
        // scanner runs from SRAM on every column interrupt.
        #[inline(never)]
        fn save_sequence(&mut self, scan: &Scan, song: Progress) {
            if let Some((status, song, import)) =
                self.shared().save_phase.lock(|phase| match *phase {
                    Phase::Done(status, song, import) => {
                        *phase = Phase::Idle;
                        Some((status, song, import))
                    }
                    _ => None,
                })
            {
                if let Some(id) = import {
                    let result = if status == SaveStatus::Saved {
                        self.seq.jam.song = song;
                        self.seq.jam.locked = false;
                        Ok(())
                    } else {
                        Err(wavegraph_remote::bank::Failure::Storage)
                    };
                    self.shared()
                        .bank_import
                        .lock(|s| *s = Import::Finished(id, result));
                }
                if status == SaveStatus::Saved {
                    self.saved_song = song;
                    self.seq.variation = None;
                    self.seq.entry.leave_bar();
                    self.seq.full = false;
                }
                self.seq.save =
                    if status == SaveStatus::Saved && self.seq.jam.song != self.saved_song {
                        SaveStatus::Changed
                    } else {
                        status
                    };
                self.seq.edit_revision = self.seq.edit_revision.wrapping_add(1);
            }
            let ready = !self.seq.transport.playing()
                && self.seq.can_save(song)
                && matches!(self.seq.save, SaveStatus::Clean | SaveStatus::Saved);
            if let Some(id) = self.shared().bank_import.lock(|s| {
                if let Import::Request(id) = *s {
                    if ready {
                        *s = Import::Saving(id);
                        return Some(id);
                    }
                    *s = Import::Finished(id, Err(wavegraph_remote::bank::Failure::Busy));
                }
                None
            }) {
                self.seq.save = SaveStatus::Saving;
                self.start_pattern_save(Some(id));
            }
            let seq = self.nav.view == View::Sequencer;
            self.save_button.update(
                self.seq.page == Some(SeqPage::Jam),
                seq && self.seq.page != Some(SeqPage::Generate) && scan.pressed(Button::Save),
                scan.released(Button::Save),
            );
            // A stopped transport request may reach the panel before the final
            // recorded bar arrives from the audio worker. Write the completed take.
            let playing = self.seq.transport.playing();
            if self
                .save_button
                .take_request(playing || self.seq.can_save(song))
                && self.seq.save.request(playing)
            {
                self.start_pattern_save(None);
            }
            if scan.released(Button::Save) || (!seq && scan.pressed(Button::Save)) {
                self.shared()
                    .timing
                    .lock(|t| t.visible = scan.is_down(Button::Save));
                let _ = self.draw_wake.try_send(());
            }
        }

        fn start_pattern_save(&mut self, import: Option<u32>) {
            self.shared()
                .save_phase
                .lock(|phase| *phase = Phase::Muting);
            // A failed spawn returns the whole song. Checking queue admission
            // directly lets the linker discard the song's Debug formatter.
            assert!(
                SavePatterns::spawn((self.seq.jam.song, import)).is_ok(),
                "one pattern save"
            );
        }

        #[inline(never)]
        fn scene_key(&mut self, action: SceneKey, save: bool) {
            if save {
                self.save_button.cancel_hold();
            }
            if self.seq.save != SaveStatus::Saving {
                match action {
                    SceneKey::Launch(id) => self.seq.launch_scene(id, &self.nav.rack),
                    SceneKey::Store(id) => self.seq.store_scene(id, &self.nav.rack),
                }
            }
        }

        #[inline(never)]
        fn scene_lamps(&mut self, song: Progress, tick: u32) {
            let pending = self.seq.jam.pending(song);
            for (id, index) in (0u8..).zip(MUTE_KEYS) {
                let key = PianoKey::new(index).expect("physical scene key");
                let lit = if pending == Some(id) {
                    tick & 8 == 0
                } else {
                    song.active == Some(id)
                };
                self.leds.set(key, lit);
            }
        }

        // Leave page-specific controls in flash; the velocity scan runs from SRAM.
        #[inline(never)]
        fn pattern_keys(
            &mut self,
            scan: &Scan,
            channel_changed: bool,
            tick: u32,
            now: u32,
            house_m7: bool,
            quick_mix: bool,
        ) {
            let channel = self.nav.focus;
            let assignment = self.nav.rack.assignments[channel.index()];
            if channel_changed {
                self.pattern_pressed_at = None;
            }
            let sounding = self
                .seq
                .transport
                .playing()
                .then(|| self.shared().motion.lock(|m| m.banks[channel.index()]));
            let actions = [BankAction::New, BankAction::Duplicate, BankAction::Return];
            let mut action = None;
            for (key, command) in BLACK_KEYS.into_iter().zip(actions) {
                let key = PianoKey::new(key).expect("physical black key");
                let available =
                    command != BankAction::Return || self.seq.can_return(assignment.part, house_m7);
                self.leds.set(key, available);
                if available && scan.pressed(key) && !quick_mix {
                    action = Some(command);
                }
            }
            if let Some(action) = action {
                self.seq.bank_action(
                    action,
                    &EDITS,
                    assignment.part,
                    house_m7,
                    sounding,
                    &self.saved_song,
                );
                self.pattern_pressed_at = Some(tick);
            } else {
                for (key, slot) in Slot::KEYS {
                    if !quick_mix && scan.pressed(PianoKey::new(key).expect("physical bank key")) {
                        self.seq.choose(assignment.part, slot);
                        self.pattern_pressed_at = Some(tick);
                    }
                }
            }
            let press_lamp = pattern_press_lamp(&mut self.pattern_pressed_at, tick);
            self.seq.pressed_key_dark = press_lamp == Some(false);
            let requested = self.seq.slot(channel, assignment.part);
            let active = sounding.map_or(requested, |bank| bank.slot);
            pattern_lamps(&mut self.leds, requested, active, press_lamp, now);
        }

        #[inline(never)]
        fn clipboard_knobs(&mut self, scan: &Scan) {
            let [first, second, third, fourth] = scan.knob_deltas();
            self.nav.clip_request.options.turn(first, second);
            self.nav.clip_request.options.turn_tape(
                third,
                fourth,
                scan.encoder_delta(Encoder::Algorithm),
            );
        }

        // REC arbitration and per-page editing run outside the SRAM scan loop.
        #[inline(never)]
        fn record_clipboard(&mut self, scan: &Scan) -> bool {
            let tape_busy = self.nav.view == View::Sequencer
                && self.nav.clip_request.options.tape
                && self.shared().motion.lock(|m| m.clipboard.state.is_active());
            // Keep REC available while performing on an instrument or its FX.
            // SEQ takes it back for note entry once the tape pass is finished.
            let capture_rec = self.nav.view == View::Clipboard
                || (self.nav.clip_request.options.tape
                    && (self.nav.view != View::Sequencer || tape_busy));
            if capture_rec {
                if self.nav.view == View::Clipboard
                    && self.nav.clip_request.options.tape
                    && scan.is_down(Button::Sel)
                    && !self.seq.transport.playing()
                {
                    self.nav.clip_request.clear();
                } else {
                    let source = self.nav.focus;
                    self.nav
                        .clip_request
                        .press(source, self.nav.rack.assignments[source.index()]);
                }
            }
            capture_rec
        }

        // Keep page-specific encoder handling outside the SRAM scanner.
        #[inline(never)]
        fn turn_sequencer(&mut self, scan: &Scan, select: i8) {
            let third = scan.encoder_delta(Encoder::Knob3);
            if self.seq.page != Some(SeqPage::Step) {
                self.seq.turn(select, third);
            } else if self.nav.part().is_kit() {
                if select < 0 && scan.is_down(Button::Sel) && !self.seq.drum_pads {
                    if self.seq.save != SaveStatus::Saving && self.seq.channel == self.nav.focus {
                        self.drum_taps = None;
                        self.seq.end_drum_gesture();
                        self.seq
                            .undo_drum(&EDITS, self.nav.part(), &self.saved_song);
                    }
                    return;
                }
                self.seq.turn_drum_editor(
                    self.nav.part(),
                    select,
                    scan.encoder_delta(Encoder::Knob4),
                );
            } else if self.seq.channel == self.nav.focus {
                self.seq.turn_entry(
                    &EDITS,
                    self.nav.part(),
                    [select, third, scan.encoder_delta(Encoder::Knob4)],
                    scan.is_down(Button::Sel),
                    &self.saved_song,
                );
            }
        }

        #[inline(never)]
        fn edit_sequence(
            &mut self,
            scan: &Scan,
            rec: bool,
            channel_changed: bool,
            edit: Option<PageButton>,
            house_m7: bool,
            take_ready: bool,
        ) {
            if channel_changed {
                self.seq.entry = crate::sequencer::edit::Entry::INITIAL;
            }
            if self.seq.save == SaveStatus::Saving {
                return;
            }
            if channel_changed && self.seq.page == Some(SeqPage::Record) {
                self.seq.back();
            }
            self.seq.channel = self.nav.focus;
            if self.seq.page == Some(SeqPage::Jam) {
                if rec {
                    self.seq.record_take();
                }
                let lock = scan.encoder_delta(Encoder::Knob4);
                if lock != 0 {
                    self.seq.lock_take(lock > 0);
                }
                return;
            }
            if self.seq.page == Some(SeqPage::Take) {
                if !self.seq.transport.playing() && take_ready {
                    let [first, second, third, fourth] = scan.knob_deltas();
                    self.seq
                        .edit_take(first, second, third, fourth, scan.pressed(Button::Sel));
                }
                return;
            }
            if rec {
                if self.seq.page == Some(SeqPage::Generate) {
                    self.cancel_roll();
                }
                self.seq.record();
            } else if self.seq.page == Some(SeqPage::Generate) {
                self.generate(scan, house_m7);
                return;
            } else if edit == Some(PageButton::HoldEdit) && self.seq.page == Some(SeqPage::Pattern)
            {
                self.seq.open_generator();
                return;
            } else if edit == Some(PageButton::Edit) {
                if self.seq.page == Some(SeqPage::Step) && scan.is_down(Button::Sel) {
                    if let Some(at) = self.seq.edit_address(self.nav.part(), house_m7, None) {
                        self.seq.entry.clear_message();
                        if EDITS.restore(at) {
                            self.seq.update_edit_status(&EDITS, &self.saved_song);
                        }
                        self.seq.edit_revision = self.seq.edit_revision.wrapping_add(1);
                        self.seq.full = false;
                    }
                } else {
                    self.seq.step_edit();
                }
            }
            if self.seq.page == Some(SeqPage::Step) {
                self.seq.turn_cursor(scan.encoder_delta(Encoder::Knob1));
            }
            self.seq.turn_bar(
                self.nav.part(),
                house_m7,
                scan.encoder_delta(Encoder::Knob2),
            );
            if scan.pressed(Button::Sel) && self.seq.page != Some(SeqPage::Step) {
                self.seq.toggle_track(self.seq.channel);
            }
        }

        fn cancel_roll(&mut self) {
            self.roll = None;
            EDITS.cancel_preview();
            self.seq.preview_bars = 0;
            self.seq.full = false;
            self.seq.edit_revision = self.seq.edit_revision.wrapping_add(1);
        }

        #[inline(never)]
        fn generate(&mut self, scan: &Scan, house_m7: bool) {
            let part = self.nav.part();
            let channel = self.nav.focus;
            let slot = self.seq.slot(channel, part);
            let at = Address {
                house_m7,
                channel,
                part,
                slot,
                bar: 0,
                step: 0,
            };
            let old = self.seq.generator;
            self.seq.generator.turn(part, scan.knob_deltas());
            if self.seq.generator.pitched(part)
                && let Some(key) = scan.pressed_keys().next()
            {
                self.seq.generator.set_root(key.midi_note());
            }
            self.seq.preview_dirty |= old != self.seq.generator;
            if scan.pressed(Button::Sel) {
                self.seq.preview_dirty = false;
                self.roll = Some(Roll::new(
                    self.seq.generator,
                    cycles(),
                    at,
                    slot.factory_clip(part, channel, house_m7),
                    &EDITS,
                ));
                self.seq.full = false;
            }
            let mut keep = scan.pressed(Button::Edit);
            if let Some(roll) = &mut self.roll {
                roll.keep |= keep;
                if !roll.advance(&EDITS) {
                    return;
                }
                self.seq.preview_bars = roll.bars();
                self.seq.edit_revision = self.seq.edit_revision.wrapping_add(1);
                keep = roll.keep;
                self.roll = None;
            }
            if keep && self.seq.preview_bars != 0 {
                self.seq.full = !EDITS.keep(at, self.seq.preview_bars);
                if !self.seq.full {
                    self.seq.preview_bars = 0;
                    self.seq.save.changed();
                    self.seq.edit_revision = self.seq.edit_revision.wrapping_add(1);
                    self.seq.back();
                }
            }
        }

        #[inline(never)]
        fn home_tap(&mut self, scan: &Scan, tick: u32) -> bool {
            let down = scan.is_down(Button::Home);
            if !down && !scan.released(Button::Home) {
                return false;
            }
            let visible = self.home_button.is_held();
            // Another gesture owns its action. Held notes may keep ringing under the guide.
            let interrupted = Button::ALL
                .into_iter()
                .any(|b| b != Button::Home && scan.is_down(b))
                || scan.any_encoder_turned()
                || scan.pressed_keys().next().is_some();
            let tap = if interrupted {
                self.home_button.cancel();
                false
            } else {
                self.home_button
                    .update_scan(Some(()), Button::Home, scan, tick)
                    == Some(Gesture::Tap)
            };
            let showing = self.home_button.is_held();
            if showing != visible {
                self.shared().help_visible.lock(|flag| *flag = showing);
                let _ = self.draw_wake.try_send(());
            }
            tap
        }

        #[inline(never)]
        fn glo_page(&mut self, scan: &Scan, tick: u32, other_page: bool) -> Option<PageButton> {
            let pressed = scan.pressed(Button::Glo);
            let down = scan.is_down(Button::Glo);
            // The first button can already have opened the rack. The second
            // completes the chord there too, keeping its return page intact.
            if scan.chord_pressed(Button::Glo, Button::Fx) {
                self.quick_mix.cancel();
                return Some(PageButton::GlobalFx);
            }
            if other_page || !quick_mix::available(&self.nav) {
                self.quick_mix.cancel();
                return (pressed && !other_page).then_some(PageButton::Glo);
            }
            let used = down
                && !self.quick_mix.is_held()
                && (scan.pressed(Button::Sel)
                    || scan.any_encoder_turned()
                    || MUTE_KEYS.into_iter().any(|index| {
                        scan.pressed(PianoKey::new(index).expect("physical mute key"))
                    }));
            quick_mix::tap(&mut self.quick_mix, pressed, down, used, tick)
                .then_some(PageButton::Glo)
        }

        #[inline(never)]
        fn select_and_mix(&mut self, scan: &Scan, momentary: bool, tick: u32) -> bool {
            let view = if momentary {
                View::Mixer
            } else {
                self.nav.view
            };
            let focus = self.nav.focus;
            let mute_edges = if momentary {
                MUTE_KEYS
                    .map(|index| scan.pressed(PianoKey::new(index).expect("physical mute key")))
            } else {
                [false; CHANNELS]
            };
            let down = scan.is_down(Button::Sel);
            if view == View::Scope {
                return self.sel_button.scope(
                    &mut self.nav,
                    &mut self.seq,
                    scan.chord_pressed(Button::Home, Button::Sel),
                    scan.pressed(Button::Sel),
                    down,
                    tick,
                );
            }
            // A white mute key acts on its edge. Consume a simultaneous SEL on that strip.
            let mute_chord = mute_edges[focus.index()] && down;
            if mute_chord {
                self.sel_button = SelButton::default();
            }
            let sel = self.sel_button.select(
                &mut self.nav,
                view,
                scan.pressed(Button::Sel) && !mute_chord,
                down && !(momentary && scan.released(Button::Glo)),
                tick,
            );
            if !view.is_mixer() {
                return sel;
            }
            quick_mix::mutes(&mut self.faders, focus, sel, mute_edges);
            if view == View::Channel {
                self.faders
                    .turn_knobs(focus, [scan.encoder_delta(Encoder::Knob1), 0, 0, 0]);
            } else {
                self.faders.turn_faders(scan.knob_deltas());
            }
            false
        }

        #[inline(never)]
        fn drum_keys(&mut self, scan: &Scan, touch: &PianoTouch, quick_mix: bool) {
            let channel = self.nav.focus;
            let assignment = self.nav.rack.assignments[channel.index()];
            let part = assignment.part;
            let editing = !quick_mix && self.seq.save != SaveStatus::Saving;
            let voices = BLACK_KEYS
                .into_iter()
                .zip(part.pads())
                .map(|(index, &voice)| (PianoKey::new(index).expect("physical black key"), voice));
            // Resolve the voice before committing any waiting white keys.
            if editing && let Some((_, voice)) = voices.clone().find(|&(key, _)| scan.pressed(key))
            {
                self.seq.drum_voice = voice;
            }
            for (key, voice) in voices {
                self.leds.set(key, voice == self.seq.drum_voice);
            }
            let steps = self.shared().drum_steps.lock(|mask| *mask);
            let (_, voice, taps) = self.drum_taps.get_or_insert_with(|| {
                (
                    self.seq.slot(channel, part),
                    self.seq.drum_voice,
                    [DrumTap::Idle; 16],
                )
            });
            if *voice != self.seq.drum_voice {
                *voice = self.seq.drum_voice;
                self.seq.end_drum_gesture();
                for tap in taps.iter_mut() {
                    tap.change_voice();
                }
            }
            let third = scan.encoder_delta(Encoder::Knob3);
            let mut claimed = false;
            let mut active = false;
            for (step, index) in (0u8..).zip(STEP_KEYS) {
                let key = PianoKey::new(index).expect("physical white key");
                self.leds.set(key, steps & (1 << step) != 0);
                if !editing {
                    continue;
                }
                let tap = &mut taps[usize::from(step)];
                let down = scan.is_down(key);
                // Even a canceled hold owns K3 through key-up. A turn on a
                // different bar or voice must not rotate that entire row.
                claimed |= down || scan.released(key) || !matches!(tap, DrumTap::Idle);
                let pressed = scan.pressed(key).then(|| {
                    (
                        touch.velocity(key).unwrap_or(127),
                        scan.is_down(Button::Sel),
                    )
                });
                let action = tap.scan(pressed, down, third, || {
                    self.seq.drum_lit(&EDITS, part, step)
                });
                active |= !matches!(tap, DrumTap::Idle);
                if let Some((velocity, erase)) = action.strike
                    && let Some(note) = self.seq.toggle_drum_step(
                        &EDITS,
                        part,
                        step,
                        velocity,
                        erase,
                        &self.saved_song,
                    )
                    && down
                {
                    self.piano
                        .press_mapped(channel, assignment, key.midi_note(), note);
                }
                if action.delta != 0 {
                    self.seq
                        .drum_velocity(&EDITS, part, step, action.delta, &self.saved_song);
                }
            }
            if editing && !claimed && third != 0 {
                self.seq.rotate_drum(&EDITS, part, third, &self.saved_song);
            }
            if !active && (claimed || third != 0) {
                self.seq.end_drum_gesture();
            }
        }

        #[inline(never)]
        fn filter_keys(leds: &mut Leds, scan: &Scan, pick: &mut crate::fx::FilterPick) {
            pick.enabled ^= scan.pressed(Button::Sel);
            // Recall first so white keys in the same scan edit the newly selected pattern.
            let black = (0u8..10)
                .zip(BLACK_KEYS)
                .map(|(i, key)| (i, PianoKey::new(key).expect("physical black key")));
            for (i, key) in black.clone() {
                if scan.pressed(key) {
                    pick.press_black(i);
                }
            }
            for (i, key) in black {
                leds.set(key, pick.black_lit(i));
            }
            for (step, index) in (0u8..).zip(STEP_KEYS) {
                let key = PianoKey::new(index).expect("physical white key");
                if scan.pressed(key) {
                    pick.toggle_step(step);
                }
                leds.set(key, pick.accent(step) != 0);
            }
        }

        #[inline(never)]
        fn beat_keys(
            leds: &mut Leds,
            scan: &Scan,
            pattern: &mut wavegraph_fx::StepPattern,
        ) -> bool {
            let previous = *pattern;
            for (step, index) in (0u8..).zip(STEP_KEYS) {
                let key = PianoKey::new(index).expect("physical white key");
                if scan.pressed(key) {
                    pattern.toggle(step);
                }
                leds.set(key, pattern.active(step));
            }
            *pattern != previous
        }

        // Sample one sounding address for both held notes and all new strikes
        // in this sweep, even if the render thread moves on during the scan.
        #[inline(never)]
        fn record_position(&mut self, part: Part, house_m7: bool) {
            let at =
                if self.seq.page == Some(SeqPage::Record) && self.seq.save != SaveStatus::Saving {
                    let playing = self.shared().motion.lock(|m| {
                        m.position
                            .filter(|_| m.transport.is_some_and(|t| t.same_run(self.seq.transport)))
                            .map(|p| (p, m.banks[self.seq.channel.index()]))
                    });
                    self.seq.edit_address(part, house_m7, playing)
                } else {
                    None
                };
            if let Some(ok) = self.recorder.advance(&EDITS, at) {
                self.seq.finish_edit(&EDITS, &self.saved_song, ok);
            }
        }

        // Only a fresh key edge needs note routing and a possible sixteenth edit.
        // Keep that work outside the SRAM scanner's hot path.
        #[inline(never)]
        fn strike_key(
            &mut self,
            channel: Channel,
            assignment: crate::panel::Assignment,
            physical: Note,
            settings: KeySettings,
            scan: &Scan,
        ) {
            let erase = self.seq.page == Some(SeqPage::Step) && scan.is_down(Button::Sel);
            let note = self
                .piano
                .keyboard_note(channel, assignment, physical, settings.map, erase);
            if self.seq.save != SaveStatus::Saving
                && matches!(self.seq.page, Some(SeqPage::Record | SeqPage::Step))
                && let Some(note) = note
            {
                if self.seq.page == Some(SeqPage::Record) {
                    let ok = self.recorder.strike(&EDITS, physical.number, note);
                    self.seq.finish_edit(&EDITS, &self.saved_song, ok);
                } else if let Some(at) =
                    self.seq.edit_address(assignment.part, settings.house, None)
                {
                    self.seq
                        .write_note(&EDITS, at, note, erase, settings.guitar, &self.saved_song);
                }
            }
        }
    }

    #[async_task(priority = 2, shared = [settings, leds, drum_steps, midi_epoch, desired_gain])]
    struct Input {
        input: Receiver<'static, PanelFrame, SCANS>,
        alternate_sends: [Sends; CHANNELS],
        last_drum_row: Option<(Address, wavegraph_909::Voice, u32)>,
        midi: Receiver<'static, MidiEvent, MIDI_EVENTS>,
        trs: Cpu0<MidlyRx>,
        keys: &'static mut Keys<PIANO_KEYS>,
        held: &'static mut Vec<Press, PIANO_KEYS>,
        edit_wake: Sender<'static, (), 1>,
        settings: &'static mut Settings,
    }

    impl RticAsyncTask for Input {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            loop {
                let (scan, first) = {
                    let panel = pin!(self.input.recv());
                    let midi = pin!(self.midi.recv());
                    match select(panel, midi).await {
                        Either::Left((Ok(scan), _)) => (Some(scan), None),
                        Either::Right((Ok(event), _)) => (None, Some(event)),
                        Either::Right((Err(_), pending_scan)) => {
                            let Ok(scan) = pending_scan.await else {
                                return;
                            };
                            (Some(scan), None)
                        }
                        Either::Left((Err(_), _)) => return,
                    }
                };
                let old_lamp = self.settings.sel_lamp();
                if let Some(scan) = scan {
                    self.apply_panel(scan);
                } else {
                    self.apply_midi(first);
                }
                self.publish(old_lamp);
            }
        }
    }

    impl Input {
        // Decoding a saved bar for all sixteen lamps belongs below the audio IRQ.
        fn update_drum_steps(&mut self, seq: &Sequencer, part: Part) {
            let row = seq.drum_row(part).and_then(|voice| {
                let at = seq.edit_address(part, false, None)?;
                Some((Address { step: 0, ..at }, voice, seq.edit_revision))
            });
            if self.last_drum_row == row {
                return;
            }
            self.last_drum_row = row;
            let mut steps = 0u16;
            if let Some((at, voice, _)) = row {
                let clip = at.slot.factory_clip(part, at.channel, false);
                for step in 0..16 {
                    if EDITS.has_hit(&clip, Address { step, ..at }, Some(voice)) {
                        steps |= 1 << step;
                    }
                }
            }
            self.shared().drum_steps.lock(|mask| *mask = steps);
        }

        fn apply_panel(&mut self, frame: PanelFrame) {
            let PanelFrame {
                sel,
                echo_step_edited,
                quick_mix,
                faders,
                scan,
                seq,
                nav,
                pads,
                held,
            } = frame;
            let channel = nav.focus;
            let view = nav.view;
            self.update_drum_steps(&seq, nav.part());
            if view != self.settings.nav.view || channel != self.settings.nav.focus {
                self.keys.memory.dismiss();
            }
            self.settings.nav = nav;
            self.settings.quick_mix = quick_mix;
            // A grid press may have happened in a dropped scan. Apply it before
            // this frame's controls, so a subsequent master FREE command still wins.
            self.settings.fx.clocked_delay |= echo_step_edited;
            self.settings.seq = seq;
            let tracks = &mut self.settings.tracks;
            for channel in Channel::ALL {
                let i = channel.index();
                (
                    self.settings.mixer.0[i].enabled,
                    self.settings.mixer.0[i].level,
                ) = faders[i];
                self.settings.fx.filters[i].pick = nav.filter_picks[i];
                if tracks[i].sync_strip(
                    channel,
                    &nav,
                    &mut self.settings.fx,
                    &mut self.settings.mixer,
                    &mut self.alternate_sends[i],
                ) {
                    self.keys.clear(channel);
                }
                pads[i].apply(&mut tracks[i]);
            }
            if *self.held != held {
                self.keys.panel(self.held, &held, tracks);
                *self.held = held;
            }
            self.apply_midi(None);
            // A full panel scan takes 1.1 ms, about 3.4 MIDI bytes at
            // 31,250 baud. One bounded 32-byte batch lets us catch up after
            // a delayed scan without draining a live producer indefinitely.
            let tracks = &mut self.settings.tracks;
            if self
                .trs
                .read_events(|event| self.keys.trs(tracks, event))
                .is_err()
            {
                // The BSP has restarted the ring and reset running status.
                // A lost release can leave a note held on any TRS channel.
                self.keys.reset_trs(tracks);
            }
            let knobs = scan.knob_deltas();
            let select = scan.encoder_delta(Encoder::Select);
            let algorithm = scan.encoder_delta(Encoder::Algorithm);
            match view {
                View::Clipboard => {
                    if sel && !nav.clip_request.options.tape && nav.part() == Part::Sampler {
                        self.settings.tracks[channel.index()].voice.waveform =
                            crate::assets::CLIPBOARD_SLOT;
                    }
                }
                View::VoiceMode => {
                    self.keys.edit_voices(
                        channel,
                        &mut self.settings.tracks[channel.index()],
                        select,
                        algorithm,
                        sel,
                        knobs,
                    );
                    self.settings.memory = self.keys.memory.view();
                }
                View::Channel => self
                    .settings
                    .mixer
                    .turn_knobs(channel, [0, knobs[1], knobs[2], 0]),
                View::Lfo => {
                    self.settings.tracks[channel.index()]
                        .lfo
                        .edit(nav.part(), select, knobs, sel)
                }
                View::Arp => self.settings.tracks[channel.index()]
                    .arp
                    .edit(select, knobs, sel),
                View::BeatFx(effect) => {
                    self.settings
                        .fx
                        .edit_beat(channel, effect, knobs, algorithm, sel);
                    if effect == crate::fx::BeatEffect::Echo {
                        self.settings.mixer.turn_knobs(channel, [0, 0, knobs[1], 0]);
                    }
                }
                View::MasterFx(Some(row)) => self.settings.fx.edit(row, knobs, sel),
                View::Fx => {
                    if let Some(slot) = nav.insert_slot() {
                        self.settings.tracks[channel.index()].inserts[usize::from(slot)]
                            .edit(knobs, sel);
                    } else {
                        self.settings
                            .mixer
                            .turn_knobs(channel, [0, knobs[1], knobs[2], 0]);
                    }
                }
                View::Scope | View::SampleEdit | View::Envelope => {
                    let track = &mut self.settings.tracks[channel.index()];
                    track.edit_instrument(&nav, select, algorithm, knobs, sel);
                }
                View::Mixer | View::MasterFx(None) | View::Sequencer => (),
            }
            if let Some(master) = scan.master() {
                self.settings.master = master;
            }
            if view == View::MasterFx(None) && algorithm != 0 {
                let half = algorithm < 0;
                if self
                    .shared()
                    .desired_gain
                    .lock(|gain| core::mem::replace(gain, half) != half)
                {
                    let _ = self.edit_wake.try_send(());
                }
            }
        }

        fn apply_midi(&mut self, first: Option<MidiEvent>) {
            let mut shared_epoch = self.shared().midi_epoch;
            let events = first
                .into_iter()
                .chain(core::iter::from_fn(|| self.midi.try_recv().ok()));
            self.keys.drain_midi(&mut self.settings.tracks, events, || {
                shared_epoch.lock(|epoch| *epoch)
            });
        }

        fn publish(&mut self, old_lamp: bool) {
            for channel in Channel::ALL {
                let track = &mut self.settings.tracks[channel.index()];
                self.keys
                    .set_latch(channel, track.arp.enabled && track.arp.config.latch);
                self.keys.snapshot(channel, track);
            }
            let settings = &*self.settings;
            self.shared().settings.lock(|current| {
                let mut changed = current.settings.sync_panel(settings);
                for channel in Channel::ALL {
                    let i = channel.index();
                    let track = &settings.tracks[i];
                    let old = &mut current.settings.tracks[i];
                    if track != old {
                        if track.arp_chord_changed(Some(old)) {
                            current.chords[i].clone_from(self.keys.chord(channel));
                        }
                        *old = *track;
                        current.pending_tracks |= 1 << i;
                        changed = true;
                    }
                }
                if changed {
                    current.revision = current.revision.wrapping_add(1);
                }
            });
            let sel_lamp = settings.sel_lamp();
            let key_settings = settings.tracks.each_ref().map(|track| KeySettings {
                map: KeyMap::for_track(track),
                house: track.uses_house_patterns(),
                guitar: track.guitar_mode(),
            });
            self.shared().leds.lock(|(leds, keys)| {
                *keys = key_settings;
                if old_lamp != sel_lamp {
                    leds.set(Button::Sel, sel_lamp);
                }
            });
        }
    }

    #[async_task(priority = 2, shared = [desired_gain])]
    struct Edit {
        editor: Controller<'static, bool>,
        requests: Receiver<'static, (), 1>,
    }
    impl RticAsyncTask for Edit {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            let mut applied = false;
            while self.requests.recv().await.is_ok() {
                let desired = self.shared().desired_gain.lock(|gain| *gain);
                if desired != applied {
                    if self.editor.commit(desired).await.is_err() {
                        return;
                    }
                    applied = desired;
                }
            }
        }
    }

    #[async_task(priority = 1, shared = [save_phase, flash, bank_writer])]
    struct SavePatterns {}
    impl RticAsyncTask for SavePatterns {
        type SpawnInput = (Song, Option<u32>);
        async fn exec(&mut self, (mut song, import): Self::SpawnInput) {
            let start = cycles();
            let result = loop {
                if self.shared().save_phase.lock(|s| *s == Phase::Muted) {
                    let Some(mut flash) = self.shared().flash.lock(Option::take) else {
                        break SaveStatus::Failed;
                    };
                    let mut writer = self
                        .shared()
                        .bank_writer
                        .lock(Option::take)
                        .expect("single flash writer");
                    let result = if let Some(id) = import {
                        let (status, saved) = writer.import(&mut flash, id);
                        song = saved;
                        status
                    } else {
                        writer.save(&mut flash, &song)
                    };
                    self.shared().bank_writer.lock(|slot| *slot = Some(writer));
                    self.shared().flash.lock(|slot| *slot = Some(flash));
                    break result;
                }
                if cycles().wrapping_sub(start) > Timers::CRYSTAL_HZ {
                    break SaveStatus::Failed;
                }
                DeadlineClock::delay(1.millis()).await;
            };
            self.shared()
                .save_phase
                .lock(|phase| *phase = Phase::Done(result, song, import));
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum AudioState {
        Idle,
        Playing,
        StopRequested,
    }

    pub struct Playback {
        output: &'static mut Option<Output>,
        driver: Option<Driver<RenderBlock, bool>>,
    }

    // Give the cold graph its first full render before starting the DMA clock.
    #[async_task(priority = 2, shared = [stream, timing])]
    struct StartAudio {
        draw_wake: Sender<'static, (), 1>,
        port: Option<Cpu0<fm1_audio::AudioPort>>,
        driver: Option<Driver<RenderBlock, bool>>,
    }

    impl RticAsyncTask for StartAudio {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            let Some(mut driver) = self.driver.take() else {
                return;
            };
            if let Err(fault) = driver.wait_first().await {
                self.shared().timing.lock(|t| t.boot = fault as u32);
                let _ = self.draw_wake.try_send(());
                return;
            }
            static OUTPUT: StaticCell<Option<Output>> = StaticCell::new();
            let port = self.port.take().expect("start once").into_inner();
            self.shared().stream.lock(|stream| {
                let output = OUTPUT.init_with(|| {
                    Some(wavegraph_fm1_core::start_output(port).expect("audio clock"))
                });
                *stream = (
                    AudioState::Playing,
                    Some(Playback {
                        output,
                        driver: Some(driver),
                    }),
                );
            });
        }
    }

    #[task(binds = ALNK0, priority = 4, shared = [settings, overloads, timing, motion, bumper, outbox, stream, save_phase, remote_snapshot])]
    struct Audio {
        draw_wake: Sender<'static, (), 1>,
        playback: Option<Playback>,
        output_health: OutputHealth,
        silent_half: bool,
        paused: bool,
        deadline: Option<u32>,
        release: mailbox::Sender<'static, ()>,
        gated: bool,
        half_gain: bool,
        pending_edit: Option<Revision>,
        #[cfg(feature = "qualified-usb")]
        usb_capture: Option<fm1::usb_midi::CaptureWriter>,
        #[cfg(feature = "qualified-usb")]
        usb_staging: &'static mut fm1_audio::OutputBlock,
        wake_usb: Option<Sender<'static, (), 1>>,
        tap: Sender<'static, &'static mut ScopeBlock, 2>,
        free: Receiver<'static, &'static mut ScopeBlock, 3>,
        scope_updates: ScopeUpdates,
        stats: Stats,
    }

    impl RticTask for Audio {
        fn exec(&mut self) {
            let started = cycles();
            let mut shared = self.shared();
            let (master, playing) = shared
                .settings
                .lock(|s| (s.settings.master, s.settings.seq.transport.playing()));
            let playback = self.playback.get_or_insert_with(|| {
                shared
                    .stream
                    .lock(|(_, playback)| playback.take())
                    .expect("DMA started with a primed block")
            });
            if shared
                .stream
                .lock(|(state, _)| *state == AudioState::StopRequested)
            {
                if self.gated {
                    let _ = self.release.try_send(());
                    self.gated = false;
                }
                // Stream::drop stops ALNK0 DMA and acknowledges its pending interrupt.
                drop(playback.output.take());
                shared.stream.lock(|(state, _)| *state = AudioState::Idle);
                return;
            }
            let Some(output) = playback.output.as_mut() else {
                return;
            };
            if shared
                .save_phase
                .lock(|phase| matches!(phase, Phase::Muting | Phase::Muted))
            {
                if !self.paused
                    && shared.outbox.lock(|q| q.silence())
                    && let Some(wake) = &mut self.wake_usb
                {
                    let _ = wake.try_send(());
                }
                if self.gated {
                    let _ = self.release.try_send(());
                    self.gated = false;
                }
                self.paused = true;
                let parked = playback.driver.as_mut().is_none_or(|driver| driver.park());
                let mut other_half = false;
                let result = output.render_with_interval(fm1_audio::MasterLevel::MIN, |_, interval| {
                    other_half = matches!(interval, fm1_audio::RefillInterval::Elapsed(n) if n.get() % 2 == 1);
                });
                if result == Refill::Written {
                    #[cfg(feature = "qualified-usb")]
                    if let Some(writer) = &mut self.usb_capture {
                        writer.write_q23(output.block());
                    }
                    if parked && self.silent_half && other_half {
                        shared.save_phase.lock(|s| *s = Phase::Muted);
                    }
                    self.silent_half = true;
                } else if result == Refill::Late {
                    self.silent_half = false;
                }
                self.deadline = None;
                return;
            }
            let resuming = core::mem::take(&mut self.paused);
            if resuming {
                self.silent_half = false;
                // Exclude the intentional pause from both gap timers.
                self.stats.reset_interval();
                self.output_health.reset();
            }
            let Some(driver) = &mut playback.driver else {
                if output.render(master, |_| {}) == Refill::Written {
                    #[cfg(feature = "qualified-usb")]
                    if let Some(writer) = &mut self.usb_capture {
                        writer.write_q23(output.block());
                    }
                }
                return;
            };
            // Timestamp the DAC commit before spending any interrupt time on
            // USB. CPU0 still owns the pre-MASTER buses until driver.request.
            let mut committed_at = None;
            #[cfg(feature = "qualified-usb")]
            let mut usb_tail: &[[i32; 2]] = &[];
            // A just-late result can still reach the free DAC half. Leave the
            // deliberate fault probe immediate so it can exercise silence recovery.
            let wait_ticks = if self.gated {
                0
            } else {
                fm1_audio::BLOCK_TICKS / 4
            };
            let refill = driver.refill_with_ready_wait(output, master, wait_ticks, |_job, _dac| {
                committed_at = Some(cycles());
                #[cfg(feature = "qualified-usb")]
                if let Some(writer) = &mut self.usb_capture {
                    if let Some(job) = _job {
                        usb_tail = job.stage_capture(self.usb_staging, writer);
                    } else {
                        writer.write_q23(_dac);
                    }
                }
            });
            let refill_ended = committed_at.unwrap_or_else(cycles);
            let Refilled {
                result,
                current,
                dma_gap,
                completed: done,
            } = match refill {
                Ok(Some(half)) => half,
                Ok(None) => return,
                Err(fault) => {
                    playback.driver = None;
                    shared.timing.lock(|t| t.boot = fault as u32);
                    if shared.outbox.lock(|q| q.silence())
                        && let Some(wake) = &mut self.wake_usb
                    {
                        let _ = wake.try_send(());
                    }
                    let _ = self.draw_wake.try_send(());
                    return;
                }
            };
            let written = result == Refill::Written;
            let silence = written && !current;
            let accepted = written && current;
            let (first_gap, starving) =
                self.output_health
                    .update(started, accepted || resuming, Timers::CRYSTAL_HZ);
            if first_gap
                && shared.outbox.lock(|q| q.silence())
                && let Some(wake) = &mut self.wake_usb
            {
                let _ = wake.try_send(());
            }
            if cfg!(feature = "late-block-probe") && silence && self.gated {
                self.release.try_send(()).expect("one gated job");
                self.gated = false;
            }
            let mut stack_free = None;
            let mut work = 0;
            let mut ready = 0;
            let mut margin = None;
            let mut discarded = None;
            let mut edit_sequence = None;
            if let Some(job) = &done {
                let block = job.slot;
                work = block.work;
                if let Some(at) = self.deadline.take() {
                    ready = block.ready_at.wrapping_sub(block.issued_at);
                    margin = Some(at.wrapping_sub(block.ready_at).cast_signed());
                }
                stack_free = block.stack_free;
                discarded = (!current).then(|| job.sequence());
                if accepted
                    && block.usb_session.is_some()
                    && shared.outbox.lock(|q| q.append(&block.midi))
                    && let Some(wake) = &mut self.wake_usb
                {
                    let _ = wake.try_send(());
                }
                if written && current {
                    if self.pending_edit == Some(job.revision()) {
                        edit_sequence = Some(job.sequence());
                        self.pending_edit = None;
                    }
                    let settings = &block.settings;
                    shared.remote_snapshot.lock(|snapshot| {
                        snapshot.publish(&settings.nav.rack, block.half_gain, job.first_frame());
                        snapshot.accept(block.probe, job.first_frame());
                    });
                    let motion_changed = shared.motion.lock(|old| {
                        let changed = block.motion.display_changed(old, &settings.nav);
                        *old = block.motion;
                        changed
                    });
                    if motion_changed && !shared.timing.lock(|t| t.visible) {
                        let _ = self.draw_wake.try_send(());
                    }
                    let visible = settings.nav.view.shows_trace(settings.nav.part());
                    self.scope_updates.publish(
                        (block.settings_revision, block.half_gain),
                        visible,
                        |gap, labels_changed| {
                            let source = visible && settings.source_tap();
                            if self.tap.is_full() || (source && !block.capture_source) {
                                return false;
                            }
                            // Audio is the only producer. Once a queue slot is
                            // available above, only this send can fill it.
                            let Ok(slot) = self.free.try_recv() else {
                                return false;
                            };
                            slot.visible = visible;
                            if visible {
                                if source {
                                    slot.samples.copy_from_slice(block.source());
                                } else {
                                    for (s, frame) in slot.samples.iter_mut().zip(output.block()) {
                                        *s = frame[0];
                                    }
                                }
                            }
                            slot.labels = labels_changed.then(|| settings.labels(block.half_gain));
                            slot.clock = block.scope_clock;
                            slot.gap = gap;
                            self.tap.try_send(slot).is_ok()
                        },
                    );
                }
            }
            if !(written && current) {
                self.scope_updates.missed();
            }
            driver.request(|block, host| {
                shared.settings.lock(|s| block.snapshot(s));
                block.probe = shared.remote_snapshot.lock(|s| s.pending_probe());
                block.cue = shared.bumper.lock(|b| b.take(OUTPUT_FRAMES, master.raw()));
                block.usb_session = shared.outbox.lock(|q| q.session());
                block.capture_source = block.settings.source_tap() && !self.tap.is_full();
                block.hold = false;
                let mut edited = false;
                let revision = host.begin_block(|half| {
                    self.half_gain = half;
                    edited = true;
                    Ok(()) // Both fixed programs were validated against these nodes at boot.
                });
                block.half_gain = self.half_gain;
                if edited {
                    self.pending_edit = Some(revision);
                    block.hold =
                        cfg!(feature = "late-block-probe") && shared.timing.lock(|t| t.visible);
                    self.gated = block.hold;
                }
                self.deadline = Some(started.wrapping_add(fm1_audio::BLOCK_TICKS));
                block.issued_at = cycles();
                revision
            });
            #[cfg(feature = "qualified-usb")]
            if !usb_tail.is_empty()
                && let Some(writer) = &mut self.usb_capture
            {
                writer.write_q23(usb_tail);
            }
            let report = self
                .stats
                .record_detailed(started, Some(refill_ended), cycles(), result);
            if !resuming
                && let Some(report) = report
                && let Some(cause) = report.miss_cause(dma_gap, current)
            {
                shared.overloads.lock(|log| {
                    log.record(
                        ticks(),
                        report.elapsed_ticks,
                        report.gap_ticks.unwrap_or(0),
                        cause,
                    )
                });
                if first_gap || report.overrun() {
                    let _ = self.draw_wake.try_send(());
                }
            }
            let health_changed = shared.timing.lock(|t| {
                let refill = refill_ended.wrapping_sub(started);
                t.refill = t.refill.max(refill);
                if playing {
                    t.playing_refill = t.playing_refill.max(refill);
                }
                t.commit = self.stats.peak_commit_ticks;
                t.irq = self.stats.peak_ticks;
                t.overruns = self.stats.overruns;
                t.worker = t.worker.max(work);
                t.ready = t.ready.max(ready);
                let changed = t.starving != starving;
                t.starving = starving;
                if let Some(margin) = margin {
                    let min = if stack_free.is_some() {
                        &mut t.scan_margin
                    } else {
                        &mut t.margin
                    };
                    *min = Some(min.map_or(margin, |old| old.min(margin)));
                }
                if stack_free.is_some() {
                    t.worker_stack = stack_free;
                }
                t.silences = t.silences.saturating_add(u32::from(silence && !resuming));
                if let Some(sequence) = discarded {
                    t.discards = t.discards.saturating_add(1);
                    t.last_discard = sequence;
                }
                if let Some(sequence) = edit_sequence {
                    t.last_edit = sequence;
                }
                changed
            });
            if health_changed {
                let _ = self.draw_wake.try_send(());
            }
        }
    }

    #[async_task(priority = 2, shared = [frame, timing])]
    struct Observe {
        draw_wake: Sender<'static, (), 1>,
        blocks: Receiver<'static, &'static mut ScopeBlock, 2>,
        recycle: Sender<'static, &'static mut ScopeBlock, 3>,
        capture: &'static mut Capture,
        previous: Option<Labels>,
    }
    impl RticAsyncTask for Observe {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            while let Ok(block) = self.blocks.recv().await {
                let mut changed = false;
                let mut source_changed = false;
                if let Some(labels) = block.labels {
                    let previous = self.previous.as_ref();
                    changed = previous != Some(&labels);
                    source_changed = previous.is_none_or(|old| {
                        old.view != labels.view
                            || old.channel != labels.channel
                            || old.focus != labels.focus
                            || old.voice_tap != labels.voice_tap
                            || (labels.view == View::BeatFx(crate::fx::BeatEffect::Slicer)
                                && (old.fx.beats != labels.fx.beats
                                    || old.seq.transport != labels.seq.transport))
                    });
                    self.previous = Some(labels);
                }
                let labels = self
                    .previous
                    .as_ref()
                    .expect("first scope block carries labels");
                let voice_scope =
                    matches!(labels.view, View::Scope | View::SampleEdit) && labels.voice_tap;
                let bass_scope = voice_scope && labels.focus == Part::Bass;
                // A label or knob edit does not break a contiguous stream from the same tap.
                if block.gap || source_changed {
                    self.capture.reset();
                }
                let trace = block
                    .visible
                    .then_some(&block.samples)
                    .and_then(|samples| match block.clock {
                        ScopeClock::Slicer(clock) => {
                            self.capture
                                .push_slicer(samples, clock.position(), clock.increment())
                        }
                        ScopeClock::Voice { bass_cycle } if bass_scope => {
                            self.capture.push_bass(samples, bass_cycle)
                        }
                        ScopeClock::Voice { .. } => {
                            let scale = if voice_scope
                                && matches!(
                                    labels.focus,
                                    Part::Wavetable | Part::Hoover | Part::Fm | Part::Guitar
                                ) {
                                Scale::Auto
                            } else {
                                Scale::Fixed
                            };
                            self.capture.push(samples, scale)
                        }
                    });
                if changed || trace.is_some() {
                    let dirty = self.shared().frame.lock(|frame| {
                        let next = trace.or_else(|| {
                            source_changed.then(|| match block.clock {
                                ScopeClock::Slicer(_) => SLICER_SILENCE,
                                ScopeClock::Voice { .. } => FLAT,
                            })
                        });
                        let new_trace = next.is_some_and(|t| t != frame.trace);
                        if let Some(t) = next {
                            frame.trace = t;
                        }
                        if changed {
                            frame.labels = *labels;
                        }
                        changed || new_trace
                    });
                    if dirty && !self.shared().timing.lock(|t| t.visible) {
                        let _ = self.draw_wake.try_send(());
                    }
                }
                // At most the other two buffers can be on the free list.
                let _ = self.recycle.try_send(block);
            }
        }
    }

    #[task(binds = SPI1, priority = 1, init = generated)]
    struct SpiDone;
    impl RticTask for SpiDone {
        fn exec(&mut self) {
            on_spi1_interrupt();
        }
    }

    // Service each 1 ms capture packet above input processing and drawing.
    // ALNK0 and the panel scan can still preempt USB.
    #[task(binds = USB0, priority = 3, init = generated)]
    struct UsbInterrupt;
    impl RticTask for UsbInterrupt {
        fn exec(&mut self) {
            on_usb0_interrupt();
        }
    }

    #[async_task(priority = 3, shared = [overloads, settings, midi_epoch, outbox, timing, remote_snapshot, remote_transport, flash, stream, bank_writer, bank_import])]
    struct Usb {
        device: Option<Cpu0<MidiDevice>>,
        #[cfg(feature = "firmware-hub")]
        power: Cpu0<fm1::power::Power>,
        clock: Clock,
        midi: Sender<'static, MidiEvent, MIDI_EVENTS>,
        outbound: Receiver<'static, (), 1>,
        remote: Responder,
    }
    impl RticAsyncTask for Usb {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            let Some(mut device) = self.device.take() else {
                return;
            };
            let mut rx = PacketBuffer::default();
            let mut tx = PacketBuffer::default();
            let mut log = UsbLog::new();
            log.record("WaveGraph ready").expect("short ASCII line");
            let mut logged = Some(0);
            let mut session = None;
            let mut epoch = 0_u32;
            let mut log_requested = false;
            let mut remote_turn = false;
            let mut read_started = None;
            #[cfg(feature = "firmware-hub")]
            let mut update = fm1::usb_midi::update::FirmwareUpdate::new();
            loop {
                if session.is_some() {
                    // Wake on the first outgoing block as well as on incoming USB.
                    // Poll frame progress periodically for cable pulls without an IRQ.
                    let poll = {
                        let interval = if self.remote.pending() {
                            1.millis()
                        } else {
                            100.millis()
                        };
                        // Yield to the lower-priority input task while a remote
                        // read waits for the next applied parameter change.
                        let activity = pin!(DeadlineClock::timeout_after(
                            interval,
                            device.wait_for_activity(&mut self.clock)
                        ));
                        let output = pin!(self.outbound.recv());
                        !matches!(select(activity, output).await, Either::Left((Ok(()), _)))
                    };
                    if poll {
                        device.poll();
                    }
                } else {
                    device.wait_for_activity(&mut self.clock).await;
                }
                let active = device.session();
                if session != active {
                    session = active;
                    self.shared().outbox.lock(|q| q.connect(active.is_some()));
                    epoch = epoch.wrapping_add(1);
                    self.shared().midi_epoch.lock(|current| *current = epoch);
                    self.shared()
                        .remote_transport
                        .lock(|inbox| inbox.connect(active));
                    self.remote.reset();
                    self.shared().remote_snapshot.lock(Snapshot::cancel_probe);
                    read_started = None;
                    let saving = self.shared().bank_import.lock(|s| {
                        if matches!(s, Import::Saving(_)) {
                            true
                        } else {
                            *s = Import::Idle;
                            false
                        }
                    });
                    if !saving {
                        self.shared().bank_writer.lock(|slot| {
                            if let Some(writer) = slot {
                                writer.disconnect();
                            }
                        });
                    }
                    log_requested = false;
                    remote_turn = false;
                }
                // Finish any outgoing remote SysEx before the BSP can send an
                // identity reply. Leave unread RX packets on the endpoint meanwhile.
                #[cfg(feature = "firmware-hub")]
                if active.is_some() && self.remote.frame_open() {
                    self.remote
                        .send_with(&mut tx, |packets| device.send(packets));
                    if self.remote.frame_open() {
                        continue;
                    }
                }
                let packets = device.receive(&mut rx);
                #[cfg(feature = "firmware-hub")]
                if update.service(&mut device, packets)
                    && let Some(mut flash) = self.shared().flash.lock(Option::take)
                {
                    let running = self.shared().stream.lock(|(state, _)| {
                        if *state == AudioState::Playing {
                            *state = AudioState::StopRequested;
                            true
                        } else {
                            false
                        }
                    });
                    if running {
                        let start = cycles();
                        while self
                            .shared()
                            .stream
                            .lock(|(state, _)| *state != AudioState::Idle)
                        {
                            if cycles().wrapping_sub(start) >= Timers::CRYSTAL_HZ {
                                self.power.reboot();
                            }
                            DeadlineClock::delay(1.millis()).await;
                        }
                    }
                    // SAFETY: START authorizes the connected host. CPU0 holds the
                    // only flash port, ALNK0 is stopped, and CPU1 checkpoints
                    // between jobs. USB, SPI1, and the permanent UART1 receive
                    // ring use SRAM, outside the flash staging area.
                    // The linked bank ends at 0xdc000, below the BSP's staging
                    // area, and wavegraph-runtime.x reserves the reset mailbox.
                    // This synchronous task outranks Draw and StartAudio.
                    let _ = unsafe { update.install(&mut device, &mut flash, || {}) };
                    // A successful handoff resets in the BSP. Restart the
                    // installed instrument if the host disconnects or cancels.
                    self.power.reboot();
                }
                if let Some(session) = active {
                    let snapshot = self.shared().remote_snapshot.lock(|snapshot| *snapshot);
                    let assignments = self
                        .shared()
                        .settings
                        .lock(|s| s.settings.nav.rack.assignments);
                    let mut overflow = false;
                    for &packet in packets {
                        let mut shared = self.shared();
                        self.remote.receive_with_bank(
                            packet,
                            snapshot,
                            session,
                            |edit| !overflow && self.midi.try_send(edit.event(epoch)).is_ok(),
                            |id, record, out| {
                                use wavegraph_remote::bank::{self, Failure, Record};
                                let mut import = shared.bank_import.lock(|s| *s);
                                let len = shared.bank_writer.lock(|slot| match slot {
                                    Some(writer) => writer.reply(id, record, &mut import, out),
                                    None if record == Record::Poll
                                        && matches!(import, Import::Saving(n) if n == id) =>
                                    {
                                        bank::encode(id, Record::Pending, out).unwrap_or(0)
                                    }
                                    None => bank::encode(id, Record::Error(Failure::Busy), out)
                                        .unwrap_or(0),
                                });
                                if record == Record::Commit && matches!(import, Import::Request(_))
                                {
                                    shared.bank_import.lock(|s| *s = import);
                                }
                                len
                            },
                        );
                        if let Some(command) = TransportCommand::decode(packet) {
                            // Keep the latest intent. A burst must never drop its
                            // final Stop because a command queue was full.
                            self.shared()
                                .remote_transport
                                .lock(|inbox| inbox.receive(command));
                        }
                        // Native edits and channel MIDI share FIFO order and epoch checks.
                        if overflow {
                            continue;
                        }
                        let Some((channel, action)) = decode_input(packet, &assignments) else {
                            continue;
                        };
                        let generation = assignments[channel.index()].generation;
                        if self
                            .midi
                            .try_send(MidiEvent {
                                epoch,
                                generation,
                                channel,
                                action,
                            })
                            .is_err()
                        {
                            // Retire this batch if the input task fell behind, including any lost releases.
                            overflow = true;
                            epoch = epoch.wrapping_add(1);
                            self.shared().midi_epoch.lock(|current| *current = epoch);
                        }
                    }
                    if self.remote.reading() {
                        let at = *read_started.get_or_insert_with(cycles);
                        // Use wall time even when no audio blocks are accepted.
                        let elapsed_ms = cycles().wrapping_sub(at) / (Timers::CRYSTAL_HZ / 1000);
                        self.shared()
                            .remote_snapshot
                            .lock(|s| self.remote.poll_read(s, session, elapsed_ms));
                        if !self.remote.reading() {
                            read_started = None;
                        }
                    }
                }
                if packets.contains(&[0x07, 0xf0, 0x7d, 0xf7]) {
                    log_requested = true;
                    let t = self.shared().timing.lock(|t| *t);
                    if t.visible || t.boot != 1 {
                        let line = crate::overload::timing_line(
                            t.boot, t.worker, t.refill, t.commit, t.overruns, t.silences,
                        );
                        log.record(&line).expect("one timing snapshot");
                        logged = None;
                    } else {
                        // The full-width timing line evicts the log text. The
                        // IRQ's event history survives, including disconnects.
                        if logged.is_none() {
                            log.record("WaveGraph ready").expect("short ASCII line");
                        }
                        let last = logged.get_or_insert(0);
                        let history = self.shared().overloads.lock(|history| *history);
                        for event in history.events() {
                            if event.number > *last {
                                log.record(&event.line()).expect("bounded ASCII log line");
                                *last = event.number;
                            }
                        }
                    }
                }
                if !self.remote.frame_open() {
                    // UsbLog records fit one transfer. Defer requests while a
                    // longer graph record is awaiting its terminating F7.
                    let request = [0x07, 0xf0, 0x7d, 0xf7];
                    log.service(
                        &mut device,
                        if core::mem::take(&mut log_requested) {
                            core::slice::from_ref(&request)
                        } else {
                            &[]
                        },
                    );
                }
                if active.is_some() && (self.remote.frame_open() || remote_turn) {
                    let sent = self
                        .remote
                        .send_with(&mut tx, |packets| device.send(packets));
                    if sent != 0 {
                        remote_turn = false;
                    }
                }
                if active.is_some() && !self.remote.frame_open() {
                    let (revision, count) = self.shared().outbox.lock(|q| q.peek(&mut tx));
                    if count != 0 {
                        let sent = device.send(&tx[..count]);
                        self.shared().outbox.lock(|q| q.sent(revision, sent));
                        if sent != 0 {
                            remote_turn = true;
                        }
                    }
                    let sent = self
                        .remote
                        .send_with(&mut tx, |packets| device.send(packets));
                    if sent != 0 {
                        remote_turn = false;
                    }
                }
            }
        }
    }

    #[async_task(priority = 1, shared = [frame, overloads, motion, bumper, timing, battery_low, help_visible])]
    struct Draw {
        updates: Receiver<'static, (), 1>,
        port: Option<Cpu0<DisplayPort>>,
        clock: Clock,
    }
    impl RticAsyncTask for Draw {
        type SpawnInput = ();
        async fn exec(&mut self, (): ()) {
            let port = self.port.take().expect("one LCD");
            let Ok(mut lcd) = port.into_inner().init_with_clock(SpiClock::Div1) else {
                return;
            };
            // RTICX keeps this future on CPU0's user stack. The redraw cache and
            // in-flight frame must survive SPI awaits without occupying that stack.
            static SCREEN: StaticCell<Screen> = StaticCell::new();
            static SNAPSHOT: StaticCell<Frame> = StaticCell::new();
            let screen = SCREEN.init_with(Screen::new);
            let snapshot = SNAPSHOT.uninit();
            let mut bumper = self.shared().bumper;
            let splash = screen
                .splash(&mut lcd, &mut self.clock, || bumper.lock(Bumper::start))
                .await;
            if splash.is_err() {
                return;
            }
            // A failed display transfer ends only this task. Audio and panel IRQs keep running.
            loop {
                // Drain before taking the snapshot. A change during painting leaves a wake
                // pending for the next pass, even if the final SPI transfer is still in flight.
                let _ = self.updates.try_recv();
                let at = Clock::now();
                let low = self.shared().battery_low.lock(|low| *low);
                screen.set_battery_low(low);
                let timing = self.shared().timing.lock(|t| *t);
                let interval = if timing.visible || timing.starving || timing.boot != 1 {
                    if screen
                        .timing(&mut lcd, &mut self.clock, timing)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    Some(100u32)
                } else if self.shared().help_visible.lock(|flag| *flag) {
                    let frame = self.shared().frame.lock(|f| snapshot.write(*f));
                    if screen
                        .help(&mut lcd, &mut self.clock, &frame.labels)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    None
                } else {
                    let frame = self.shared().frame.lock(|f| snapshot.write(*f));
                    let severity = self.shared().overloads.lock(|log| log.severity(ticks()));
                    let motion = self.shared().motion.lock(|m| *m);
                    if screen
                        .paint(&mut lcd, &mut self.clock, frame, severity, &motion)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let labels = &frame.labels;
                    // The pulse moves continuously between fresh sweeps. Other
                    // motion is driven by changes to the visible display values.
                    let animated = labels.seq.transport.playing()
                        && labels.view.shows_trace(labels.focus)
                        || labels.preset_since.is_some()
                        || severity.is_some();
                    if animated {
                        Some(20)
                    } else if matches!(labels.preset_role, super::PresetRole::Audition(_)) {
                        // Keep the EDIT outline moving even with silent, stopped transport.
                        Some(40)
                    } else {
                        None
                    }
                };
                if low
                    && Screen::paint_battery(&mut lcd, &mut self.clock)
                        .await
                        .is_err()
                {
                    return;
                }
                if let Some(ms) = interval {
                    let deadline = pin!(Clock::delay_until(at + ms.millis()));
                    let update = pin!(self.updates.recv());
                    let _ = select(update, deadline).await;
                } else if self.updates.recv().await.is_err() {
                    return;
                }
                fm1_rticx::rticx::asynchronous::yield_now::yield_now().await;
            }
        }
    }
}

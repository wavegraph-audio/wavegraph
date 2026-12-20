//! Two serial inserts followed by the FM-1 flanger, pattern filter and slicer.

use super::insert::InsertSlot;
use crate::{
    rack::{Edit, StripSettings},
    telemetry::InsertMeter,
};
use wavegraph_core::sample::I24;
use wavegraph_fx::{
    BeatClock, BeatFx, Flanger, FlangerControls, PatternFilter, PatternFilterControls, Slicer,
    SlicerControls,
};
use wavegraph_lfo::Phase;

pub(super) struct Strip {
    rate: u32,
    slots: [InsertSlot; 2],
    reduction: Option<InsertMeter>,
    pub(super) multi_key: bool,
    clock: BeatClock,
    paused: bool,
    flanger: Flanger,
    flanger_controls: FlangerControls,
    filter: PatternFilter,
    filter_controls: PatternFilterControls,
    filter_pattern: [u8; 16],
    filter_phase: Phase,
    last_step: Option<u8>,
    slicer: Slicer,
    slicer_controls: SlicerControls,
}

impl Strip {
    pub(super) fn new(settings: StripSettings, rate: u32, bpm: u16) -> Result<Self, String> {
        let clock = BeatClock {
            bpm,
            beats: settings.beats,
        };
        let mut flanger = Flanger::new(rate).ok_or("invalid flanger rate")?;
        let slots = settings.slots.map(|slot| InsertSlot::new(slot, rate));
        flanger.set_controls(settings.flanger);
        flanger.sync(clock, Some(0));
        let mut filter = PatternFilter::new(rate).ok_or("invalid filter rate")?;
        filter.set_controls(settings.filter);
        let mut filter_phase = Phase::default();
        filter_phase.control(clock.lfo(rate, Some(0)));
        let mut slicer = Slicer::new(rate).ok_or("invalid slicer rate")?;
        slicer.set_controls(settings.slicer);
        slicer.set_pattern(settings.slice_pattern);
        slicer.sync(clock, Some(0));
        Ok(Self {
            rate,
            multi_key: settings.multi_key,
            slots,
            reduction: None,
            clock,
            paused: false,
            flanger,
            flanger_controls: settings.flanger,
            filter,
            filter_controls: settings.filter,
            filter_pattern: settings.filter_pattern,
            filter_phase,
            last_step: None,
            slicer,
            slicer_controls: settings.slicer,
        })
    }

    pub(super) fn observe(&mut self, reduction: Option<InsertMeter>) {
        self.reduction = reduction;
    }

    pub(super) fn restart(&mut self) {
        self.paused = false;
        self.sync_phase(Some(0));
        self.last_step = None;
    }

    pub(super) fn set_tempo(&mut self, bpm: u16) {
        self.clock.bpm = bpm;
        self.sync_phase(None);
    }

    pub(super) fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.sync_phase(None);
    }

    fn sync_phase(&mut self, phase: Option<u32>) {
        let mut clock = self.clock;
        if self.paused {
            clock.bpm = 0;
        }
        self.flanger.sync(clock, phase);
        self.slicer.sync(clock, phase);
        self.filter_phase.control(clock.lfo(self.rate, phase));
    }

    /// FM-1 clip CC20 modulates the first insert's Saturator, in Q7 units.
    pub(super) fn clip_shape(&mut self, value: u8) {
        self.slots[0].shape_offset(value.saturating_add(value >> 6));
    }

    pub(super) fn edit(&mut self, edit: Edit) {
        match edit {
            Edit::Insert(slot, settings) => self.slots[slot as usize].edit(settings, self.rate),
            Edit::Flanger(c) => {
                self.flanger_controls = c;
                self.flanger.set_controls(c);
                self.sync_phase(None);
            }
            Edit::Filter(c) => {
                if c.enabled != self.filter_controls.enabled {
                    self.last_step = None;
                }
                self.filter_controls = c;
                self.filter.set_controls(c);
            }
            Edit::FilterPattern(pattern) => self.filter_pattern = pattern,
            Edit::Slicer(c) => {
                self.slicer_controls = c;
                self.slicer.set_controls(c);
            }
            Edit::SlicePattern(p) => self.slicer.set_pattern(p),
            Edit::Beats(beats) => {
                self.clock.beats = beats;
                self.sync_phase(None);
            }
            _ => {}
        }
    }

    pub(super) fn control(&mut self, cc: u8, value: u8) {
        let enabled = value >= 64;
        match cc {
            16 | 17 | 80 | 81 => self.slots[usize::from(cc & 1)].control(value, cc >= 80),
            82 | 85 => {
                if cc == 82 {
                    self.flanger_controls.enabled = enabled;
                } else {
                    self.flanger_controls.mix = value;
                }
                self.flanger.set_controls(self.flanger_controls);
            }
            83 => {
                self.filter_controls.enabled = enabled;
                self.filter.set_enabled(enabled);
                self.last_step = None;
            }
            86 => {
                self.filter_controls.amount = value;
                self.filter.set_controls(self.filter_controls);
            }
            84 | 87 => {
                if cc == 84 {
                    self.slicer_controls.enabled = enabled;
                } else {
                    self.slicer_controls.depth = value;
                }
                self.slicer.set_controls(self.slicer_controls);
            }
            _ => {}
        }
    }

    pub(super) fn render(
        &mut self,
        samples: &mut [I24],
        keys: &[&[I24]],
        range: core::ops::Range<usize>,
    ) {
        for slot in &mut self.slots {
            slot.render(samples, keys, range.clone());
        }
        for s in samples.iter_mut() {
            *s = self.flanger.tick(*s);
        }
        if self.filter_controls.enabled {
            for s in samples.iter_mut() {
                let step = Slicer::step_at(self.filter_phase.position());
                let velocity = self.filter_pattern[usize::from(step)];
                if self.last_step != Some(step) && velocity != 0 {
                    self.filter.trigger(velocity);
                }
                self.last_step = Some(step);
                *s = self.filter.tick(*s);
                self.filter_phase.advance(1);
            }
        } else {
            self.filter.bypass_in_place(samples);
            self.filter_phase.advance(samples.len());
        }
        self.slicer.process_in_place(samples);
        if let Some(reduction) = &self.reduction {
            reduction.set(self.slots.each_ref().map(InsertSlot::gain_reduction));
        }
    }
}

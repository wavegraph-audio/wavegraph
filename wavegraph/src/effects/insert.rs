//! Allocate both serial slots when the strip is bound. A live swap only
//! constructs a processor in that slot. Ordinary edits keep its audio history.
use super::{cc_scale, eq_db, set};
use crate::rack::{Insert, Key};
use wavegraph_core::sample::I24;
use wavegraph_fx::{Chorus, Flanger, Message, Phaser, Saturator, SidechainDucker, ThreeBandEq};

#[allow(
    clippy::large_enum_variant,
    reason = "The boxed strip reserves space for any two inserts before playback"
)]
enum Processor {
    Empty,
    Saturator(Saturator),
    Ducker(SidechainDucker),
    Phaser(Phaser),
    Flanger(Flanger),
    Chorus(Chorus),
    Eq(ThreeBandEq),
}

pub(super) struct InsertSlot {
    settings: Insert,
    dsp: Processor,
    shape_offset: u8,
}

impl InsertSlot {
    pub(super) fn new(settings: Insert, rate: u32) -> Self {
        let mut slot = Self {
            settings: Insert::None,
            dsp: Processor::Empty,
            shape_offset: 0,
        };
        slot.edit(settings, rate);
        slot
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Desktop sample rates fit in f32"
    )]
    pub(super) fn edit(&mut self, settings: Insert, rate: u32) {
        if core::mem::discriminant(&self.settings) != core::mem::discriminant(&settings) {
            self.dsp = match settings {
                Insert::None => Processor::Empty,
                Insert::Saturator(_) => Processor::Saturator(Saturator::new()),
                Insert::Compressor { .. } => {
                    Processor::Ducker(SidechainDucker::new(rate, 32, 176).expect("bound rate"))
                }
                Insert::Phaser(_) => Processor::Phaser(Phaser::new(rate).expect("bound rate")),
                Insert::Flanger(_) => Processor::Flanger(Flanger::new(rate).expect("bound rate")),
                Insert::Chorus(_) => Processor::Chorus(Chorus::new(1. / rate as f32)),
                Insert::Eq(_) => Processor::Eq(ThreeBandEq::new(rate).expect("bound rate")),
            };
        }
        self.settings = settings;
        self.apply();
    }

    fn apply(&mut self) {
        match (&mut self.dsp, self.settings) {
            (Processor::Saturator(fx), Insert::Saturator(mut c)) => {
                c.shape = c.shape.saturating_add(self.shape_offset).min(128);
                fx.set_controls(c);
            }
            (
                Processor::Ducker(fx),
                Insert::Compressor {
                    depth,
                    split_hz,
                    enabled,
                    ..
                },
            ) => {
                for m in [
                    Message::SidechainDepth(depth),
                    Message::SidechainHz(split_hz),
                    Message::Enabled(enabled),
                ] {
                    set::<_, _, 2, 1>(fx, m);
                }
            }
            (Processor::Phaser(fx), Insert::Phaser(c)) => fx.set_controls(c),
            (Processor::Flanger(fx), Insert::Flanger(c)) => fx.set_controls(c),
            (Processor::Chorus(fx), Insert::Chorus(c)) => fx.set_controls(c),
            (Processor::Eq(fx), Insert::Eq(c)) => fx.set_controls(c),
            _ => {}
        }
    }

    pub(super) fn shape_offset(&mut self, offset: u8) {
        self.shape_offset = offset;
        if matches!(self.settings, Insert::Saturator(_)) {
            self.apply();
        }
    }

    pub(super) fn gain_reduction(&self) -> Option<f32> {
        match &self.dsp {
            Processor::Ducker(fx) => Some(fx.low_band_gain_reduction()),
            _ => None,
        }
    }

    pub(super) fn render(
        &mut self,
        samples: &mut [I24],
        keys: &[&[I24]],
        range: core::ops::Range<usize>,
    ) {
        match &mut self.dsp {
            Processor::Empty => {}
            Processor::Saturator(fx) => fx.process_in_place(samples),
            Processor::Ducker(fx) => {
                let Insert::Compressor { key, .. } = self.settings else {
                    unreachable!()
                };
                let source = match key {
                    Key::Program => None,
                    Key::External => Some(0),
                    Key::Key2 => Some(1),
                    Key::Key3 => Some(2),
                    Key::Key4 => Some(3),
                };
                fx.process_in_place(samples, source.map(|i| &keys[i][range]));
            }
            Processor::Phaser(fx) => fx.process_in_place(samples),
            Processor::Flanger(fx) => samples.iter_mut().for_each(|s| *s = fx.tick(*s)),
            Processor::Chorus(fx) => samples.iter_mut().for_each(|s| *s = fx.tick(*s)),
            Processor::Eq(fx) => samples.iter_mut().for_each(|s| *s = fx.tick(*s)),
        }
    }

    pub(super) fn control(&mut self, value: u8, bypass_control: bool) {
        let on = value >= 64;
        match &mut self.settings {
            Insert::None => return,
            Insert::Saturator(c) => {
                if bypass_control {
                    c.enabled = on
                } else {
                    c.drive = value
                }
            }
            Insert::Compressor { depth, enabled, .. } => {
                if bypass_control {
                    *enabled = on
                } else {
                    *depth = cc_scale(value, 100)
                }
            }
            Insert::Phaser(c) | Insert::Flanger(c) => {
                if bypass_control {
                    c.enabled = on
                } else {
                    c.mix = value
                }
            }
            Insert::Chorus(c) => {
                if bypass_control {
                    c.enabled = on
                } else {
                    c.mix = cc_scale(value, 100)
                }
            }
            Insert::Eq(c) => {
                if bypass_control {
                    c.enabled = on
                } else {
                    c.db[1] = eq_db(value)
                }
            }
        }
        self.apply();
    }
}

//! Compile the instrument's factory sounds into panel snapshots.

use super::Controls;
use crate::fx::{BassFx, INSERT_SLOTS, Insert, KeySource};
#[cfg(any(test, target_os = "none"))]
use crate::{fx::Fx, mixer::Mixer, panel::Channel};
use wavegraph_303::{FactoryPreset, Waveform, presets::rack::SecondInsert};
use wavegraph_fx::{SlicerControls, StepPattern};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Preset {
    pub program: FactoryPreset,
    pub controls: Controls,
    pub waveform: u8,
    pub inserts: [Insert; INSERT_SLOTS],
    pub echo_send: u8,
    pub spatial: bool,
    pub echo_steps: StepPattern,
    pub slicer: SlicerControls,
    pub slicer_steps: StepPattern,
}

impl Preset {
    const fn new(program: FactoryPreset) -> Self {
        let rack = program.rack();
        let second = match rack.second_insert {
            SecondInsert::None => Insert::None,
            SecondInsert::KickSidechain { depth, split_hz } => Insert::Compressor(BassFx {
                key: KeySource::Kick,
                depth,
                split_hz,
                enabled: true,
            }),
            SecondInsert::Phaser(controls) => Insert::Phaser(controls),
        };
        Self {
            program,
            controls: Controls::from_preset(program),
            waveform: matches!(program.patch().waveform, Waveform::Square) as u8,
            inserts: [Insert::Saturator(rack.saturator), second],
            echo_send: rack.echo_send,
            spatial: rack.spatial,
            echo_steps: rack.echo_steps,
            slicer: rack.slicer,
            slicer_steps: rack.slicer_steps,
        }
    }

    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn apply_beat_fx(self, channel: Channel, fx: &mut Fx, mixer: &mut Mixer) {
        let i = channel.index();
        mixer.0[i].delay = self.echo_send;
        if self.spatial {
            mixer.0[i].reverb = 0;
        }
        fx.slicers[i] = self.slicer;
    }
}

pub(crate) const PRESETS: [Preset; FactoryPreset::ALL.len()] = {
    let mut bank = [Preset::new(FactoryPreset::AcidHouse); FactoryPreset::ALL.len()];
    let mut i = 0;
    while i < bank.len() {
        bank[i] = Preset::new(FactoryPreset::ALL[i]);
        i += 1;
    }
    bank
};

/// Wrap an encoder movement around the bank, including batched negative turns.
pub(crate) fn turn(index: u8, detents: i8) -> u8 {
    let index = i16::from(index)
        .saturating_add(i16::from(detents))
        .rem_euclid(i16::try_from(PRESETS.len()).expect("small preset bank"));
    u8::try_from(index).expect("wrapped preset index")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bass::Knob;
    use crate::fx::InsertKind;
    use crate::instrument::Part;
    use wavegraph_core::Preset as _;

    #[test]
    fn first_presets_retain_both_factory_voices_and_restore_sidechain() {
        let detents = |preset: &Preset| Knob::ALL.map(|knob| preset.controls.detent(knob));
        assert_eq!(detents(&PRESETS[0]), [14, 82, 36, 33, 120, 5, 85, 18]);
        assert_eq!(detents(&PRESETS[1]), [21, 72, 26, 21, 120, 4, 68, 16]);
        assert_eq!(PRESETS[0].waveform, 0);
        assert_eq!(PRESETS[1].waveform, 1);
        assert_eq!(PRESETS[2].program.name(), "PUMP PANEL");
        for preset in &PRESETS[..2] {
            assert_eq!(preset.inserts, Insert::factory(Part::Bass));
            assert_eq!(preset.inserts[1], Insert::Compressor(BassFx::INITIAL));
        }
    }

    #[test]
    fn bank_controls_fit_the_panel_and_include_an_effect_type_change() {
        for preset in PRESETS {
            assert!(preset.waveform <= 1);
            let voice = crate::instrument::Voice {
                waveform: preset.waveform,
                ..crate::instrument::Voice::INITIAL
            };
            assert_eq!(preset.controls.program(voice), preset.program.into());
            for knob in Knob::PANEL {
                let (low, high) = knob.limits();
                assert!((low..=high).contains(&preset.controls.detent(knob)));
            }
            assert_eq!(preset.controls.midi, [None; 8]);
        }
        assert_eq!(PRESETS[5].inserts[1].kind(), InsertKind::Phaser);
        assert_eq!(PRESETS[2].controls.detent(Knob::Overdrive), 24);
    }

    #[test]
    fn preset_beat_fx_is_channel_local_and_resets_on_recall() {
        let mut fx = Fx::INITIAL;
        let mut mixer = Mixer::INITIAL;
        fx.flanger_target = Some(Channel::Two);
        let before_fx = fx;
        let before_mixer = mixer;
        PRESETS[6].apply_beat_fx(Channel::One, &mut fx, &mut mixer);
        assert_eq!(fx.slicers[0], PRESETS[6].slicer);
        assert_eq!(mixer.0[0].delay, PRESETS[6].echo_send);
        let mut expected_fx = before_fx;
        expected_fx.slicers[0] = PRESETS[6].slicer;
        let mut expected_mixer = before_mixer;
        expected_mixer.0[0].delay = PRESETS[6].echo_send;
        assert_eq!(fx, expected_fx);
        assert_eq!(mixer, expected_mixer);
        PRESETS[0].apply_beat_fx(Channel::One, &mut fx, &mut mixer);
        assert_eq!(fx, before_fx);
        assert_eq!(mixer, before_mixer);
    }

    #[test]
    fn preset_grids_follow_recall_and_keep_other_channels_untouched() {
        use crate::panel::Navigation;
        let mut nav = Navigation::INITIAL;
        let original = nav;
        nav.turn_algorithm(6);
        assert_eq!(nav.beat_steps[0], PRESETS[6].echo_steps);
        assert_eq!(nav.slicer_steps[0], PRESETS[6].slicer_steps);
        assert_eq!(nav.beat_steps[1..], original.beat_steps[1..]);
        assert_eq!(nav.slicer_steps[1..], original.slicer_steps[1..]);
        nav.turn_algorithm(1);
        assert_eq!(nav.beat_steps, original.beat_steps);
        assert_eq!(nav.slicer_steps, original.slicer_steps);
    }

    #[test]
    fn encoder_wraps_both_directions_and_extreme_deltas() {
        assert_eq!(turn(0, -1), 6);
        assert_eq!(turn(6, 1), 0);
        assert_eq!(turn(2, 0), 2);
        assert_eq!(turn(0, i8::MAX), 1);
        assert_eq!(turn(0, i8::MIN), 5);
        assert_eq!(turn(u8::MAX, i8::MAX), 4);
        for index in u8::MIN..=u8::MAX {
            for delta in i8::MIN..=i8::MAX {
                assert!(usize::from(turn(index, delta)) < PRESETS.len());
            }
        }
    }
}

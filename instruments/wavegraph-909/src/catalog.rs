//! The rack voice exposes its driven mix and its independent dry kick.

extern crate alloc;
use crate::{Controls, Parameter, Samples, Setting, Tr909, Voice};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::ops::Range;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext, midi::MidiMessage};
use wavegraph_instrument::{
    self as catalog, Control, DRUM_GAIN_CCS, DialPanel, Instrument, InstrumentDefinition, Message,
    Notes, Setting as Edit, Snapshot, Sound,
};
use wavegraph_ui::Colorable;

const CONTROLS: [Control; 10] = catalog::drum_controls(
    [
        dial(
            Parameter::KickTune,
            |v| Setting::KickTuneHz(v).position(),
            |p| Parameter::KickTune.dial_scale()(p).native_value(),
        ),
        dial(Parameter::KickDecay, percent_position, |p| {
            Parameter::KickDecay.dial_scale()(p).native_value()
        }),
        dial(Parameter::SnareDecay, percent_position, |p| {
            Parameter::SnareDecay.dial_scale()(p).native_value()
        }),
        dial(Parameter::ClapDecay, percent_position, |p| {
            Parameter::ClapDecay.dial_scale()(p).native_value()
        }),
    ],
    &Voice::LANES,
);

/// The catalog's 909, with its factory cymbals at their original sample rate.
///
/// The `tr909` rack instrument requests a 44.1 kHz graph for the bundled
/// one-shots. Its modeled drums start at 55 percent of their stock decay
/// times. Pass the `decay` option (0 to 100) to change all three at creation,
/// or use a [`Parameter`] to change one voice while it rings.
///
/// The `out` port mixes the parallel-driven kick with the five other drums.
/// Their rack trim is `192 / 256` (three quarters) in addition to their
/// individual faders. The `kick` port carries the clean, post-fader kick
/// so a compressor can follow its envelope independently of the drive.
/// [`Tr909::render_driven_mix`] computes both ports from the same strike.
///
/// MIDI and clip controller events share the same mapping. CCs 20 through 25
/// set the six faders in [`Voice::ALL`] order. The four timbre controls take
/// seven-bit MIDI values, while [`Setting::catalog_setting`] preserves
/// native Hz or percent for automation and save/restore.
pub static INSTRUMENT: InstrumentDefinition = InstrumentDefinition {
    kind: "tr909",
    name: "TR-909 Rhythm Composer",
    inputs: &[],
    outputs: &["out", "kick"],
    notes: Notes::Drums {
        lanes: &Voice::LANES,
        lane: |key| Voice::from_midi_note(key).map(|voice| voice as usize),
    },
    parameters: &CONTROLS,
    descriptors: crate::DESCRIPTORS,
    faceplate: &DialPanel {
        title: "TR-909 RHYTHM COMPOSER",
        colors: Tr909::COLOR_SCHEME,
        columns: 2,
        controls: CONTROLS.split_at(4).0,
    },
    preset: |_| None,
    accepts: |s| native(s).is_some() || catalog::drum_gain(s).is_some(),
    create: |rate, options| {
        if rate != 44_100 {
            return Err("the TR-909 sample bank requires a 44100 Hz graph".into());
        }
        let mut kit = Tr909::with_decay(Samples::X0XPROC1, rate, 1, 55)
            .ok_or("invalid TR-909 sample bank")?;
        for (k, v) in options {
            if k != "decay" {
                return Err(alloc::format!("unknown tr909 option {k}"));
            }
            kit.set_decay([catalog::option(k, v, 0..=100)?; 3]);
        }
        Ok(Box::new(Rack909(kit)))
    },
};
const fn dial(p: Parameter, position: fn(f32) -> f32, at: fn(f32) -> f32) -> Control {
    Control {
        id: p.cc() as u16,
        label: p.label(),
        position,
        value: at,
    }
}
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Decay is a finite percentage."
)]
fn percent_position(v: f32) -> f32 {
    v * 127. / 100.
}

impl Setting {
    /// Preserve the native Hz or decay percentage when addressing the catalog.
    #[must_use]
    pub fn catalog_setting(self) -> Edit {
        Edit {
            id: u16::from(self.parameter().cc()),
            value: self.native_value(),
        }
    }
}
fn native(s: Edit) -> Option<Setting> {
    let p = Parameter::from_cc(u8::try_from(s.id).ok()?)?;
    p.from_native(s.value)
}

/// The four timbre controls and six voice levels of a catalog instance.
/// Restoring this snapshot reapplies the controls. Sample cursors, oscillator
/// phases, and ringing envelopes belong to the running voices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KitSound {
    /// Native values used for fine edits and readback.
    pub controls: Controls,
    levels: [u8; 6],
}
impl Sound for KitSound {
    fn value(&self, id: u16) -> Option<f32> {
        let cc = u8::try_from(id).ok()?;
        if DRUM_GAIN_CCS.contains(&cc) {
            return Some(f32::from(
                self.levels[usize::from(cc.saturating_sub(DRUM_GAIN_CCS.start))],
            ));
        }
        Some(
            self.controls
                .setting(Parameter::from_cc(cc)?)
                .native_value(),
        )
    }
    fn save(&self) -> Vec<u8> {
        catalog::save_settings(
            Parameter::ALL
                .map(|p| self.controls.setting(p).catalog_setting())
                .into_iter()
                .chain(catalog::gain_settings(self.levels)),
        )
    }
}
impl Tr909<'_> {
    fn catalog_edit(&mut self, s: Edit) {
        if let Some((lane, v)) = catalog::drum_gain(s) {
            self.set_gain(Voice::ALL[lane], v);
        } else if let Some(setting) = native(s) {
            self.apply_setting(setting);
        }
    }
    fn catalog_input(&mut self, input: Message) {
        match input {
            Message::Midi(MidiMessage::On(note)) | Message::Slide(note) => self.note_on(note),
            Message::Reset
            | Message::ClipControl(120 | 123, _)
            | Message::Midi(MidiMessage::Control(120 | 123, _)) => self.stop(),
            Message::Midi(MidiMessage::Control(cc, v)) | Message::ClipControl(cc, v) => {
                if DRUM_GAIN_CCS.contains(&cc) {
                    self.set_gain(
                        Voice::ALL[usize::from(cc.saturating_sub(DRUM_GAIN_CCS.start))],
                        v,
                    );
                } else {
                    self.control_change(cc, v);
                }
            }
            Message::Set(s) => self.catalog_edit(s),
            _ => (),
        }
    }
    fn catalog_render(&mut self, outputs: &mut [&mut [I24]], range: Range<usize>) {
        let (mix, kick) = outputs.split_at_mut(1);
        self.render_driven_mix(&mut mix[0][range.clone()], &mut kick[0][range], [192; 5]);
    }
}
// The DSP object also implements Process<Voice, S> with seven dry outlets.
// Its catalog presentation matches the two signal outlets used in rack patches.
struct Rack909(Tr909<'static>);
impl Process<Message, I24> for Rack909 {
    fn inlets(&self) -> &[Port] {
        &[Port::Message]
    }
    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 2]
    }
    fn process(&mut self, cx: &mut ProcessContext<'_, '_, Message, I24>) {
        catalog::render_events(&mut self.0, cx, Tr909::catalog_input, Tr909::catalog_render);
    }
}
impl Instrument for Rack909 {
    fn capture(&self, target: &mut Snapshot) {
        target.store(KitSound {
            controls: self.0.controls(),
            levels: self.0.gains,
        });
    }
    fn restore(&mut self, sound: &[u8]) -> Result<(), String> {
        for s in catalog::load_settings(sound, INSTRUMENT.accepts)? {
            self.0.catalog_edit(s);
        }
        Ok(())
    }
}

#[test]
fn linked_and_individual_controllers_match_the_sounding_kit() {
    INSTRUMENT.validate_descriptors().expect("909 controls");
    let mut kit = Tr909::new(Samples::X0XPROC1).expect("kit");
    let linked = INSTRUMENT
        .descriptors
        .iter()
        .filter(|d| d.ccs.contains(&75))
        .count();
    assert_eq!(linked, 3);
    for (voice, descriptor) in Voice::ALL.iter().zip(&INSTRUMENT.descriptors[4..]) {
        assert_eq!(descriptor.ccs, &[voice.gain_cc()]);
        assert_eq!(descriptor.label, voice.label());
    }
    for d in INSTRUMENT.descriptors {
        for &cc in d.ccs {
            for v in 0..=127 {
                kit.catalog_input(Message::Midi(MidiMessage::Control(cc, v)));
                let sound = KitSound {
                    controls: kit.controls(),
                    levels: kit.gains,
                };
                assert_eq!(sound.value(d.id), Some((d.from_midi)(v)));
            }
        }
    }
    let p = Parameter::KickTune;
    let fine = p.from_native(49.625).expect("fine tuning");
    assert_eq!(fine.native_value(), 49.625);
    assert!(Parameter::SnareDecay.from_native(12.5).is_none());
}

//! FM-1 encoder mappings and the VCA envelope preview.

use crate::capture::{Trace, WIDTH};
use wavegraph_envelopes::adsr::{Adsr, TIMES_US as TIME_US};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EnvelopeControls(Adsr);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EnvelopeTarget {
    Amp,
    Modulation,
    Pitch,
}

impl EnvelopeTarget {
    pub(super) fn turn(self, delta: i16, fm: bool) -> Self {
        const ALL: [EnvelopeTarget; 3] = [
            EnvelopeTarget::Amp,
            EnvelopeTarget::Modulation,
            EnvelopeTarget::Pitch,
        ];
        let n = if fm { 3 } else { 2 };
        let index = (self as i16).saturating_add(delta).rem_euclid(n);
        ALL[usize::try_from(index).expect("wrapped envelope target")]
    }
}

impl EnvelopeControls {
    pub(super) const fn new(adsr: Adsr) -> Self {
        Self(adsr)
    }

    pub(super) const INITIAL: Self = Self(wavegraph_monosynth::controls::INITIAL_AMP);

    pub(super) const WAVETABLE: Self = Self(wavegraph_wavetable::DEFAULT_ENVELOPE);
    pub(super) const WAVETABLE_POSITION: Self =
        Self(wavegraph_wavetable::DEFAULT_POSITION_ENVELOPE);
    pub(super) const SUPER_SAW_AMP: Self = Self(wavegraph_supersaw::DEFAULT_AMP_ENVELOPE);
    pub(super) const SUPER_SAW_FILTER: Self = Self(wavegraph_supersaw::DEFAULT_FILTER_ENVELOPE);

    pub(super) fn turn(&mut self, changes: [i8; 4]) {
        for (stage, delta) in wavegraph_monosynth::controls::Stage::ALL
            .into_iter()
            .zip(changes)
        {
            stage.turn(&mut self.0, delta);
        }
    }

    pub(super) const fn adsr(self) -> Adsr {
        self.0
    }

    /// Scale segment widths by their time range so millisecond attacks remain
    /// visible alongside multi-second tails. The plateau represents a held key.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        reason = "Only nonempty segments are interpolated. The curve fits in 224 by 132 pixels."
    )]
    pub(super) fn trace(self) -> Trace {
        const START: usize = 8;
        const END: usize = WIDTH - START;
        const BASE: usize = 172;
        const HEIGHT: usize = 132;
        let width = |us| {
            if us == 0 {
                0
            } else {
                8 + TIME_US[1..].partition_point(|&time| time < us)
            }
        };
        let a = width(self.0.attack_us);
        let d = width(self.0.decay_us);
        let r = width(self.0.release_us);
        let hold = 20;
        let total = a + d + hold + r;
        let x_at = |units| START + (END - START) * units / total;
        let peak = x_at(a);
        let held = x_at(a + d);
        let off = x_at(a + d + hold);
        let sustain = HEIGHT * usize::from(self.0.sustain_percent) / 100;
        core::array::from_fn(|x| {
            let height = if !(START..END).contains(&x) {
                0
            } else if x < peak {
                HEIGHT * (x - START) / (peak - START)
            } else if x < held {
                sustain + (HEIGHT - sustain) * (held - x).pow(2) / (held - peak).pow(2)
            } else if x < off {
                sustain
            } else {
                sustain * (END - x).pow(2) / (END - off).pow(2)
            };
            (BASE - height) as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_knobs_redraw_the_preview_and_stop_at_the_sh101_ranges() {
        let mut controls = EnvelopeControls::INITIAL;
        let original = controls.trace();
        for knob in 0..4 {
            let mut changed = controls;
            let mut detents = [0; 4];
            detents[knob] = 3;
            changed.turn(detents);
            assert_ne!(changed.trace(), original);
        }
        for (delta, attack, decay, sustain, release) in [
            (i8::MIN, 1_500, 2_000, 0, 2_000),
            (i8::MAX, 4_000_000, 10_000_000, 100, 10_000_000),
        ] {
            controls.turn([delta; 4]);
            assert_eq!(
                controls.adsr(),
                Adsr {
                    attack_us: attack,
                    decay_us: decay,
                    sustain_percent: sustain,
                    release_us: release,
                }
            );
            let trace = controls.trace();
            assert_eq!(trace.iter().min(), Some(&40));
            assert_eq!((trace[0], trace[WIDTH - 1]), (172, 172));
        }
    }
}

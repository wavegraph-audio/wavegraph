//! Sample a continuous control at exact fractions of a musical span.

use super::{Beat, BeatDuration, Phrase, PhraseError};
use core::ops::RangeInclusive;
use wavegraph_core::parameter::Descriptor;

/// How far a native parameter travels at each point in a [ramp](Phrase::ramp).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Curve {
    /// Constant rate of change.
    Linear,
    /// Start at rest and accelerate.
    EaseIn,
    /// Decelerate to a stop.
    EaseOut,
    /// Start and end at rest.
    SmoothStep,
}

impl Curve {
    /// Map elapsed fraction `t` in 0..=1 to fraction of the value change.
    fn weight(self, t: f64) -> f64 {
        match self {
            Self::Linear => t,
            // Squaring gives zero initial slope. Reflecting this curve in
            // time and value moves the zero slope to the other endpoint.
            Self::EaseIn => t * t,
            Self::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            // A cubic with zero value and slope at t=0 has form a*t^2+b*t^3.
            // At t=1, a+b=1 and 2a+3b=0 give a=3 and b=-2.
            Self::SmoothStep => t * t * (3.0 - 2.0 * t),
        }
    }
}

impl Phrase {
    /// Sweep a continuous, writable parameter over `duration` in native units.
    ///
    /// Use `steps` equal time intervals to generate `steps + 1` settings,
    /// including both endpoints. A descending range sweeps down. Each setting
    /// holds until the next edit, subject to the instrument's own smoothing.
    ///
    /// # Errors
    /// Rejects zero steps or duration, invalid control values, discrete or
    /// read-only parameters, and times outside the phrase or beat representation.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Interpolation stays between finite f32 endpoints and rounds once to native precision."
    )]
    pub fn ramp(
        mut self,
        at: Beat,
        duration: BeatDuration,
        parameter: &Descriptor,
        values: RangeInclusive<f32>,
        curve: Curve,
        steps: u16,
    ) -> Result<Self, PhraseError> {
        let (from, to) = values.into_inner();
        if !parameter.writable
            || parameter.integer
            || !parameter.choices.is_empty()
            || !parameter.accepts(from)
            || !parameter.accepts(to)
        {
            return Err(PhraseError::Parameter);
        }
        let end = at.checked_add(duration).ok_or(PhraseError::Time)?;
        let limit = Beat::ZERO
            .checked_add(self.length())
            .ok_or(PhraseError::Time)?;
        if steps == 0 || duration == BeatDuration::ZERO || end > limit {
            return Err(PhraseError::Range);
        }

        self = self.set(at, parameter, from)?;
        for i in 1..steps {
            // Locate each point from the same origin. Only the parameter
            // value uses floating point, so triplet timing stays exact.
            let elapsed = duration
                .checked_scale(u32::from(i), u32::from(steps))
                .ok_or(PhraseError::Time)?;
            let position = at.checked_add(elapsed).ok_or(PhraseError::Time)?;

            // Blend in f64 so opposite f32 extremes cannot overflow. Bound
            // the weight against roundoff before rounding to native units.
            let t = f64::from(i) / f64::from(steps);
            let w = curve.weight(t).clamp(0.0, 1.0);
            let value = (1.0 - w) * f64::from(from) + w * f64::from(to);
            self = self.set(position, parameter, value as f32)?;
        }
        self.set(end, parameter, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PhraseEvent;

    const LEVEL: Descriptor = Descriptor {
        integer: false,
        ..Descriptor::controller::<7>("level", "Level")
    };

    #[test]
    fn descending_ramp_hits_exact_triplets_and_both_endpoints() {
        let events = Phrase::new(BeatDuration::whole(2))
            .ramp(
                Beat::whole(1),
                BeatDuration::whole(1),
                &LEVEL,
                RangeInclusive::new(90.0, 0.0),
                Curve::Linear,
                3,
            )
            .expect("valid ramp")
            .compile()
            .expect("ordered points");
        assert_eq!(events.len(), 4);
        for ((time, value), event) in [(3, 90.0), (4, 60.0), (5, 30.0), (6, 0.0)]
            .into_iter()
            .zip(events)
        {
            assert_eq!(event.at, Beat::new(time, 3).expect("triplet"));
            assert_eq!(
                event.value,
                PhraseEvent::Set {
                    parameter: 7,
                    value
                }
            );
        }
    }

    #[test]
    fn curves_shape_the_first_quarter() {
        assert_eq!(Curve::Linear.weight(0.25), 0.25);
        assert_eq!(Curve::EaseIn.weight(0.25), 0.0625);
        assert_eq!(Curve::EaseOut.weight(0.25), 0.4375);
        assert_eq!(Curve::SmoothStep.weight(0.25), 0.15625);
    }

    #[test]
    fn invalid_or_discrete_sweeps_are_rejected() {
        let beat = BeatDuration::whole(1);
        let ramp = |parameter: &Descriptor, end, steps| {
            Phrase::new(beat).ramp(Beat::ZERO, beat, parameter, 0.0..=end, Curve::Linear, steps)
        };
        assert!(ramp(&LEVEL, 1.0, 0).is_err());
        assert!(ramp(&LEVEL, f32::NAN, 2).is_err());
        assert!(ramp(&LEVEL, 128.0, 2).is_err());
        let discrete = Descriptor {
            integer: true,
            ..LEVEL
        };
        let read_only = Descriptor {
            writable: false,
            ..LEVEL
        };
        assert!(ramp(&discrete, 1.0, 2).is_err());
        assert!(ramp(&read_only, 1.0, 2).is_err());
    }
}

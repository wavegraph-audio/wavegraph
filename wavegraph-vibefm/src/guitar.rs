//! The waveform page puts bend depth under the first dial. The bend page
//! gives all four dials to timing. Both pages edit the same next pick.
use wavegraph_core::parameter::{Descriptor, ParameterRef};
use wavegraph_guitar::{DESCRIPTORS, PRESETS, Params, parameter as p};
use wavegraph_ui::gesture::{DialDrag, Gesture};

pub(crate) fn last_preset() -> u8 {
    u8::try_from(PRESETS.len().saturating_sub(1)).expect("Guitar presets")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Page {
    Wave,
    Bend,
}

impl Page {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Wave => Self::Bend,
            Self::Bend => Self::Wave,
        }
    }

    pub(crate) fn parameter(self, i: usize) -> &'static Descriptor {
        let id = match self {
            Self::Wave => [p::DEPTH, p::DELAY, p::RISE, p::RETURN],
            Self::Bend => [p::DELAY, p::RISE, p::HOLD, p::RETURN],
        }[i];
        DESCRIPTORS
            .iter()
            .find(|d| d.id == id)
            .expect("Guitar parameter")
    }

    pub(crate) fn value(self, params: Params, i: usize) -> i16 {
        let value = params
            .native_value(self.parameter(i).id)
            .expect("bend control");
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Bend controls are integral from -12 through 1000"
        )]
        let reading = value as i16;
        reading
    }

    /// Only the pointer and LED ring round to detents. The readout and
    /// drag origin retain off-grid values such as the 262 ms preset delay.
    pub(crate) fn position(self, params: Params, i: usize) -> (u8, u8) {
        let d = self.parameter(i);
        let step = if d.id == p::DEPTH {
            1.
        } else {
            f32::from(p::TIME_STEP_MS)
        };
        let detents = |value: f32| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "Round to the nearest of 24 semitone or 200 timing intervals"
            )]
            let count = ((value - d.min) / step + 0.5) as u8;
            count
        };
        (detents(f32::from(self.value(params, i))), detents(d.max))
    }

    pub(crate) fn turn(self, params: &mut Params, i: usize, delta: i32) {
        let id = self.parameter(i).id;
        // A single SDK event can span all 200 timing intervals. Pass
        // at most one full sweep through the instrument's signed-byte API.
        let limit = i32::from(self.position(*params, i).1);
        let mut delta = delta.clamp(limit.saturating_neg(), limit);
        while delta != 0 {
            let clicks = i8::try_from(delta.clamp(-127, 127)).expect("encoder increment");
            params.turn(id, clicks);
            delta = delta.saturating_sub(i32::from(clicks));
        }
    }

    pub(crate) fn capture(self, ch: usize, params: Params, i: usize, y: f32) -> Option<Drag> {
        let parameter = self.parameter(i);
        let target = ParameterRef {
            entity: ch,
            parameter,
        };
        let native = f32::from(self.value(params, i));
        let fraction = (native - parameter.min) / (parameter.max - parameter.min);
        DialDrag::begin(target, fraction * 127., pointer(y), |v| v / 127.)
            .map(|(drag, _)| Drag(drag))
    }
}

// The shared dial travels 127 intervals. Scale y so a 100-pixel sweep
// covers the entire range, with SHIFT retaining the shared fine motion.
fn pointer(y: f32) -> f32 {
    y * (127. / 100.)
}

#[derive(Clone, Copy)]
pub(crate) struct Drag(DialDrag<ParameterRef<usize, &'static Descriptor>, f32>);

impl Drag {
    pub(crate) fn move_to(&mut self, y: f32, fine: bool, programs: &mut [Params; 4]) {
        if let Some(edit) = self.0.move_to(pointer(y), fine)
            && let Gesture::Change(fraction) = edit.gesture
        {
            // Round the unsigned travel before restoring the negative
            // offset of the depth control or the 1 ms minimum ramp.
            let d = edit.target.parameter;
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "Travel is bounded to 24 semitones or 1000 ms"
            )]
            let steps = ((d.max - d.min) * fraction + 0.5) as u16;
            programs[edit.target.entity].set(d.id, d.min + f32::from(steps));
        }
    }
}

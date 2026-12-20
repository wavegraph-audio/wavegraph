//! FM-1 strip assignments and automation for the shared factory clips.

use crate::{bass, instrument::Part, panel::Channel};
use wavegraph_303::{Message, Parameter};
use wavegraph_core::parameter::{ManualPolicy, ParameterOwner, ParameterOwnership};
use wavegraph_dsp::bytecode::Error;
use wavegraph_patterns::Bank;
pub(crate) use wavegraph_patterns::{SLOTS, TICKS_PER_BAR as BAR};
pub(crate) type Clip = wavegraph_patterns::Clip<'static>;

pub(crate) const STEPS: usize = 64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Slot(u8);

/// One four-bit pattern selection per strip. The panel and DSP copy this in every snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ChannelSlots(u16);

impl ChannelSlots {
    pub(super) const FIRST: Self = Self(0);

    pub(super) fn get(self, channel: Channel) -> Slot {
        Slot(((self.0 >> ((channel as u8) << 2)) & 15) as u8)
    }

    pub(super) fn set(&mut self, channel: Channel, slot: Slot) {
        let shift = (channel as u8) << 2;
        self.0 = (self.0 & !(15 << shift)) | (u16::from(slot.0) << shift);
    }
}

const _: () = assert!(crate::panel::CHANNELS <= 4 && SLOTS <= 16);

impl Slot {
    pub(crate) const FIRST: Self = Self(0);
    /// Physical white keys in ascending pitch, shared with the sixteen-step editor.
    pub(crate) const KEYS: [(u8, Self); SLOTS] = {
        let mut keys = [(0, Self::FIRST); SLOTS];
        let mut slot = 0u8;
        while (slot as usize) < SLOTS {
            let i = slot as usize;
            keys[i] = (crate::keys::STEP_KEYS[i], Self(slot));
            slot = slot.saturating_add(1);
        }
        keys
    };

    pub(crate) const fn index(self) -> u8 {
        self.0
    }

    pub(crate) fn at(index: u8) -> Self {
        Self::KEYS[usize::from(index)].1
    }

    pub(crate) fn number(self) -> u8 {
        self.0.saturating_add(1)
    }

    #[cfg(test)]
    pub(crate) fn clip(self, part: Part, channel: Channel) -> Clip {
        self.factory_clip(part, channel, false)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "All bank and slot indices fit the factory directory."
    )]
    pub(crate) fn factory_clip(self, part: Part, channel: Channel, house_m7: bool) -> Clip {
        let bank = match part {
            Part::Guitar if self == Self::FIRST => return GUITAR_LEAD,
            Part::Mono | Part::Guitar => Bank::Mono,
            Part::Wavetable | Part::Sampler if house_m7 => Bank::HouseM7,
            Part::Fm | Part::Polysynth => Bank::Organ,
            Part::Bass if channel == Channel::Two => Bank::Tb303High,
            Part::Bass => Bank::Tb303Low,
            Part::Tr909 => Bank::Tr909,
            Part::Tr808 => Bank::Tr808,
            Part::Supersaw | Part::Hoover => Bank::Supersaw,
            Part::Wavetable => Bank::Wavetable,
            Part::Sampler => Bank::Sampler,
        };
        super::bank::clip(bank as usize * SLOTS + usize::from(self.0))
    }
}

// A four-bar answer to the factory bass lines. The longer notes leave
// room for wheel moves. Keep the shared factory directory and its
// saved-bank fingerprint intact when adding this host-specific clip.
const GUITAR_LEAD: Clip = Clip {
    bars: 4,
    pitches: &[74, 72, 69, 67, 65, 64, 62],
    events: &{
        use wavegraph_core::midi::{MidiMessage, Note};
        use wavegraph_patterns::Event;
        use wavegraph_sequencer::TICKS_PER_STEP;

        // Start and duration in sixteenths, MIDI key, pick velocity.
        let notes = [
            (0, 6, 69, 108),
            (7, 1, 74, 93),
            (10, 2, 65, 98),
            (14, 1, 67, 81),
            (16, 2, 69, 103),
            (19, 1, 67, 78),
            (22, 7, 62, 110),
            (31, 1, 65, 80),
            (32, 6, 69, 111),
            (39, 1, 74, 91),
            (42, 2, 72, 97),
            (46, 1, 69, 79),
            (48, 6, 65, 104),
            (55, 1, 64, 89),
            (58, 2, 62, 97),
            (62, 1, 67, 82),
        ];
        let mut events = [Event::new(0, MidiMessage::Off(0)).expect("valid rest"); 32];
        let mut i = 0;
        while i < notes.len() {
            let (step, duration, number, velocity) = notes[i];
            let on = MidiMessage::On(Note { number, velocity });
            events[i * 2] = Event::new(step * TICKS_PER_STEP, on).expect("valid pick");
            events[i * 2 + 1] =
                Event::new((step + duration) * TICKS_PER_STEP, MidiMessage::Off(number))
                    .expect("valid release");
            i += 1;
        }
        events
    },
};

/// Encoder turns claim individual dials for one second of audio. Keep the
/// original clip values advancing behind them, including across a loop.
#[derive(Clone, Copy)]
pub(super) struct KnobHolds {
    active: u8,
    until: [u32; bass::Knob::ALL.len()],
}

impl KnobHolds {
    pub(super) const EMPTY: Self = Self {
        active: 0,
        until: [0; bass::Knob::ALL.len()],
    };

    pub(super) fn turn(&mut self, knob: bass::Knob, until: u32) {
        self.active |= 1 << knob as u8;
        self.until[knob as usize] = until;
    }

    pub(super) fn holds(&self, cc: u8) -> bool {
        self.active != 0
            && bass::Knob::from_cc(cc).is_some_and(|knob| self.active & (1 << knob as u8) != 0)
    }

    /// Break the render interval at the first deadline. The audio clock can
    /// wrap, but each interval ends at or before every outstanding deadline,
    /// so the wrapping difference always counts frames still to play.
    pub(super) fn advance(
        &mut self,
        now: u32,
        limit: &mut usize,
        mut expired: impl FnMut(bass::Knob) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.active != 0 {
            for knob in bass::Knob::ALL {
                let bit = 1 << knob as u8;
                if self.active & bit != 0 {
                    let left = self.until[knob as usize].wrapping_sub(now);
                    if left == 0 {
                        self.active &= !bit;
                        expired(knob)?;
                    } else {
                        *limit = (*limit).min(left as usize);
                    }
                }
            }
        }
        Ok(())
    }

    /// Mask only the published copy. The original keeps the latest CC for
    /// immediate playback on expiry, even when the next CC is several bars away.
    pub(super) fn effective(&self, mut clip: Automation) -> Automation {
        if self.active != 0 {
            for knob in bass::Knob::ALL {
                if self.active & (1 << knob as u8) != 0 {
                    clip.cc
                        .manual(knob.parameter() as usize, ManualPolicy::TakeOver);
                }
            }
        }
        clip
    }
}

/// Clip ownership on this strip, including delay CCs forwarded to an external TB-03.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Automation {
    cc: ParameterOwnership<{ bass::AUTOMATION_COUNT }>,
    /// Local clip contribution to the slot-one Saturator (Q7).
    pub(crate) shape_offset: u8,
}

impl Automation {
    pub(crate) const EMPTY: Self = Self {
        cc: ParameterOwnership::new(),
        shape_offset: 0,
    };

    pub(crate) fn set(&mut self, cc: u8, value: u8) {
        if cc == 121 {
            // Reset All Controllers also retires the receiver's external delay state.
            for index in bass::VOICE_COUNT..bass::AUTOMATION_COUNT {
                self.cc.release(index);
            }
        } else if let Some(i) = bass::automation_ccs().position(|n| n == cc) {
            self.cc.automate(i, value);
        }
    }

    pub(crate) fn get(self, cc: u8) -> Option<u8> {
        let i = bass::automation_ccs().position(|n| n == cc)?;
        self.cc.automated(i)
    }

    pub(crate) fn owner(&self, parameter: Parameter) -> ParameterOwner {
        if parameter == Parameter::Muffler {
            // CC18 is the external delay on this host.
            ParameterOwner::Program
        } else {
            self.cc.owner(parameter as usize)
        }
    }

    /// Retain edits under clip ownership. A physical turn grants temporary
    /// manual ownership. Notes, LFO offsets, and the Muffler remain live.
    pub(crate) fn permits_panel(&self, message: Message) -> bool {
        let Some(parameter) = Parameter::from_message(message) else {
            return true;
        };
        ManualPolicy::RetainBase.permits_edit(self.owner(parameter))
    }

    pub(crate) fn values(self) -> impl Iterator<Item = (u8, u8)> {
        bass::automation_ccs()
            .enumerate()
            .filter_map(move |(i, cc)| self.cc.automated(i).map(|v| (cc, v)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_303::{Destination, Muffler};

    #[test]
    fn external_delay_ownership_leaves_the_internal_muffler_editable() {
        let mut clip = Automation::EMPTY;
        clip.set(18, 42);
        clip.set(19, 59);
        clip.set(74, 64);
        assert!(clip.permits_panel(Message::Muffler(Muffler::Two)));
        assert!(!clip.permits_panel(Message::CutoffHz(500.0)));
        assert!(clip.permits_panel(Message::Modulate(Destination::Cutoff, 0.5)));

        clip.set(121, 0);
        assert_eq!((clip.get(18), clip.get(19)), (None, None));
        assert_eq!(clip.get(74), Some(64));
    }
}

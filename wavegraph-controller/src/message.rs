//! Inspect raw system MIDI traffic alongside the active mapping.

use crate::{Control, Jog, Mapping};
use core::fmt;

impl Mapping {
    /// Display every byte in a MIDI packet, followed by a label for known controls.
    #[must_use]
    pub fn message<'a>(&'a self, bytes: &'a [u8]) -> impl fmt::Display + fmt::Debug + 'a {
        Message {
            mapping: self,
            bytes,
        }
    }
}

#[derive(Debug)]
struct Message<'a> {
    mapping: &'a Mapping,
    bytes: &'a [u8],
}

impl fmt::Display for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Print every byte, including releases, unmapped controls, and SysEx.
        write!(f, "{:02X?}", self.bytes)?;
        let control = self.mapping.decode_control(self.bytes);
        if let Some(Control::Jog {
            deck,
            shifted,
            gesture,
        }) = control
        {
            write!(
                f,
                "  Deck {deck:?} {}jog ",
                if shifted { "Shift+" } else { "" }
            )?;
            return match gesture {
                Jog::Touch(true) => f.write_str("touch"),
                Jog::Touch(false) => f.write_str("release"),
                Jog::Ring(ticks) => write!(f, "ring {ticks:+}"),
                Jog::Top(ticks) => write!(f, "top {ticks:+}"),
            };
        }
        if let Some(action) = control {
            return write!(f, "  {action:?}");
        }
        if let [status, key @ 0..=127, value @ 0..=127] = *self.bytes {
            let channel = (status & 15).saturating_add(1);
            match (status >> 4, value) {
                (8, _) | (9, 0) => return write!(f, "  Ch {channel} Note Off {key}"),
                (9, _) => return write!(f, "  Ch {channel} Note On {key} velocity {value}"),
                (11, _) => return write!(f, "  Ch {channel} CC {key} = {value}"),
                _ => {}
            }
        }
        Ok(())
    }
}

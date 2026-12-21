//! A cycle starts at a rational phase, even if its first sound falls between
//! samples. Carry the fraction across wraps and round only the final deadline.

use super::{Message, Part};
use core::borrow::Borrow;

#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor<P> {
    pub(super) part: P,
    pub(super) due: Option<u128>,
    index: usize,
    whole: u128,
    remainder: u128,
}

impl<P: Borrow<Part>> Cursor<P> {
    pub(super) fn new(part: P, at: u128, beat: u128) -> Self {
        let mut cursor = Self {
            part,
            index: 0,
            whole: at,
            remainder: 0,
            due: None,
        };
        cursor.schedule(beat);
        cursor
    }

    // The cursor is only advanced for a scheduled event. Silent parts
    // stay active with no deadline and can still be replaced or stopped.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Index is in bounds, the denominator is positive, and scaling a u32 by a 37-bit beat fits in u128."
    )]
    pub(super) fn take(&mut self, beat: u128) -> Message {
        let value = self.part.borrow().events[self.index].value;
        self.index += 1;
        if self.index == self.part.borrow().events.len() {
            self.index = 0;

            // One beat spans Q = beat phase units. For length n/d beats,
            // the next origin is whole + (remainder + Q*n)/d. Divide once
            // to carry complete units, retaining the rest in units of 1/d.
            let d = u128::from(self.part.borrow().length.denominator());
            let sum = self.remainder + beat * u128::from(self.part.borrow().length.numerator());
            self.whole += sum / d;
            self.remainder = sum % d;
        }
        self.schedule(beat);
        value
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Both denominators are positive u32 values. Each scaled product uses at most 101 bits."
    )]
    fn schedule(&mut self, beat: u128) {
        self.due = self.part.borrow().events.get(self.index).map(|event| {
            // Add an event offset a/b beats to the exact cycle origin.
            // In units of 1/(b*d), the two offsets are remainder*b and
            // Q*a*d. The clock reads integer units, so the first reachable
            // deadline is the ceiling of their sum divided by b*d.
            let d = u128::from(self.part.borrow().length.denominator());
            let a = u128::from(event.at.numerator());
            let b = u128::from(event.at.denominator());
            let offset = self.remainder * b + beat * a * d;
            self.whole + offset.div_ceil(b * d)
        });
    }
}

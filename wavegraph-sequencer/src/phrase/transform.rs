//! Transform the musical timeline before choosing a sample rate or tempo.

use super::{
    Beat, BeatDuration, Edge, Gate, MidiMessage, Phrase, PhraseError, PhraseEvent, groove,
};
use crate::Shuffle;
use alloc::{collections::BTreeMap, vec::Vec};
use core::ops::Range;

fn elapsed(at: Beat) -> Result<BeatDuration, PhraseError> {
    at.duration_since(Beat::ZERO).ok_or(PhraseError::Time)
}

impl Phrase {
    /// Move every note by a signed number of semitones, keeping its velocity.
    ///
    /// # Errors
    /// Rejects the entire transposition if any pitch would leave 0..=127.
    pub fn transpose(&self, semitones: i8) -> Result<Self, PhraseError> {
        let mut out = self.clone();
        for gate in &mut out.gates {
            gate.note.number = gate
                .note
                .number
                .checked_add_signed(semitones)
                .filter(|&key| key < 128)
                .ok_or(PhraseError::Midi)?;
        }
        Ok(out)
    }

    /// Mirror a gate `[a, b)` to `[length - b, length - a)`, retaining its
    /// duration and articulation. Point edits mirror about the same center.
    ///
    /// # Errors
    /// Returns [`PhraseError::Time`] for an unrepresentable difference.
    pub fn reverse(&self) -> Result<Self, PhraseError> {
        let mut out = self.clone();
        out.map_edges(|edge| {
            edge.at = Beat::from(
                self.end()
                    .duration_since(edge.at)
                    .ok_or(PhraseError::Time)?,
            );
            Ok(())
        })?;
        for gate in &mut out.gates {
            core::mem::swap(&mut gate.on, &mut gate.off);
        }
        // The two gates at a handoff trade places. Reflect their order
        // within the original note slots, leaving any surrounding CC102
        // on/off pair and other simultaneous edits in their authored order.
        let mut edges: Vec<_> = out
            .gates
            .iter_mut()
            .flat_map(|gate| [&mut gate.on, &mut gate.off])
            .collect();
        edges.sort_unstable_by_key(|edge| **edge);
        for group in edges.chunk_by_mut(|a, b| a.at == b.at) {
            let (left, right) = group.split_at_mut(group.len() / 2);
            for (a, b) in left.iter_mut().zip(right.iter_mut().rev()) {
                core::mem::swap(&mut a.order, &mut b.order);
            }
        }
        Ok(out)
    }

    /// Follow this phrase with another, including any trailing silence.
    ///
    /// # Errors
    /// Fails if the combined positions or storage cannot be represented.
    pub fn then(&self, next: &Self) -> Result<Self, PhraseError> {
        let length = elapsed(
            self.end()
                .checked_add(next.length)
                .ok_or(PhraseError::Time)?,
        )?;
        let mut out = self.clone();
        out.append(next, self.length)?;
        out.length = length;
        Ok(out)
    }

    /// Align two downbeats and keep the longer span. At a tie the left
    /// phrase plays first. The result still addresses one instrument.
    ///
    /// # Errors
    /// Returns [`PhraseError::Capacity`] if the combined storage would overflow.
    pub fn overlay(&self, other: &Self) -> Result<Self, PhraseError> {
        let mut out = self.clone();
        out.append(other, BeatDuration::ZERO)?;
        out.length = self.length.max(other.length);
        Ok(out)
    }

    /// Concatenate `count` copies. Zero copies give an empty phrase.
    ///
    /// # Errors
    /// Fails if the repeated positions or storage cannot be represented.
    pub fn repeat(&self, count: u32) -> Result<Self, PhraseError> {
        let mut out = Self::new(self.length.checked_mul(count).ok_or(PhraseError::Time)?);
        if self.gates.is_empty() && self.points.is_empty() {
            return Ok(out);
        }
        let copies = usize::try_from(count).map_err(|_| PhraseError::Capacity)?;
        out.gates
            .try_reserve_exact(self.gates.len().saturating_mul(copies))
            .map_err(|_| PhraseError::Capacity)?;
        out.points
            .try_reserve_exact(self.points.len().saturating_mul(copies))
            .map_err(|_| PhraseError::Capacity)?;
        for copy in 0..count {
            out.append(
                self,
                self.length.checked_mul(copy).ok_or(PhraseError::Time)?,
            )?;
        }
        Ok(out)
    }

    // Give each input a disjoint range of arrival orders. Both ends of every
    // gate keep their original place relative to simultaneous controllers.
    fn append(&mut self, source: &Self, delay: BeatDuration) -> Result<(), PhraseError> {
        let base = self.orders;
        self.orders = base
            .checked_add(source.orders)
            .ok_or(PhraseError::Capacity)?;
        let shift = |edge: Edge| -> Result<Edge, PhraseError> {
            Ok(Edge {
                at: edge.at.checked_add(delay).ok_or(PhraseError::Time)?,
                order: base.saturating_add(edge.order),
            })
        };
        self.gates
            .try_reserve(source.gates.len())
            .map_err(|_| PhraseError::Capacity)?;
        self.points
            .try_reserve(source.points.len())
            .map_err(|_| PhraseError::Capacity)?;
        for gate in &source.gates {
            self.gates.push(Gate {
                on: shift(gate.on)?,
                off: shift(gate.off)?,
                ..*gate
            });
        }
        for &(edge, action) in &source.points {
            self.points.push((shift(edge)?, action));
        }
        Ok(())
    }

    fn map_edges(
        &mut self,
        mut map: impl FnMut(&mut Edge) -> Result<(), PhraseError>,
    ) -> Result<(), PhraseError> {
        for gate in &mut self.gates {
            map(&mut gate.on)?;
            map(&mut gate.off)?;
        }
        for (edge, _) in &mut self.points {
            map(edge)?;
        }
        Ok(())
    }

    fn retime(&self, mut map: impl FnMut(Beat) -> Option<Beat>) -> Result<Self, PhraseError> {
        let mut out = self.clone();
        out.length = elapsed(map(self.end()).ok_or(PhraseError::Time)?)?;
        out.map_edges(|edge| {
            edge.at = map(edge.at).ok_or(PhraseError::Time)?;
            Ok(())
        })?;
        Ok(out)
    }

    /// Scale all positions, gates, and rests by a positive ratio.
    /// Use `stretch(2, 1)` for double length and `stretch(1, 2)` to halve it.
    ///
    /// # Errors
    /// Rejects a zero term or any unrepresentable position.
    pub fn stretch(&self, numerator: u32, denominator: u32) -> Result<Self, PhraseError> {
        if numerator == 0 || denominator == 0 {
            return Err(PhraseError::Range);
        }
        self.retime(|at| {
            Some(Beat::from(
                at.duration_since(Beat::ZERO)?
                    .checked_scale(numerator, denominator)?,
            ))
        })
    }

    /// Apply the transport's sixteenth shuffle to each complete eighth.
    /// Keep an incomplete final eighth straight so the phrase length is fixed.
    ///
    /// # Errors
    /// Returns [`PhraseError::Time`] for unrepresentable subdivisions.
    pub fn swing(&self, amount: Shuffle) -> Result<Self, PhraseError> {
        let eighth = BeatDuration::new(1, 2).ok_or(PhraseError::Time)?;
        let tail = self.length.checked_rem(eighth).ok_or(PhraseError::Time)?;
        let limit = Beat::from(
            self.end()
                .duration_since(Beat::from(tail))
                .ok_or(PhraseError::Time)?,
        );
        self.retime(|at| {
            if at >= limit {
                Some(at)
            } else {
                groove::swing(at, amount)
            }
        })
    }

    /// Jitter timing by at most `amount`, preserving shared edges, order,
    /// and the first and last boundaries. Reuse a seed to repeat a take.
    ///
    /// # Errors
    /// Returns [`PhraseError::Time`] for unrepresentable offsets.
    pub fn humanize(&self, seed: u64, amount: BeatDuration) -> Result<Self, PhraseError> {
        // Build one lookup per distinct time so a chord or controller group
        // shares one offset regardless of the order its events were added.
        let mut times = Vec::from([Beat::ZERO, self.end()]);
        times.extend(self.gates.iter().flat_map(|gate| [gate.on.at, gate.off.at]));
        times.extend(self.points.iter().map(|(edge, _)| edge.at));
        times.sort_unstable();
        times.dedup();
        let mut shifted = times.clone();
        groove::humanize(&mut shifted, amount, seed).ok_or(PhraseError::Time)?;
        self.retime(|at| Some(shifted[times.binary_search(&at).ok()?]))
    }

    /// Extract a half-open beat range. Retrigger gates crossing the cut,
    /// close them at the new end, and restore the most recent control values.
    /// Keep edits at the original phrase end when the slice reaches it.
    ///
    /// # Errors
    /// Rejects empty, reversed, out-of-bounds, or unrepresentable intervals.
    pub fn slice(&self, range: Range<Beat>) -> Result<Self, PhraseError> {
        let Range { start, end } = range;
        if start >= end || end > self.end() {
            return Err(PhraseError::Range);
        }
        let mut out = Self::new(end.duration_since(start).ok_or(PhraseError::Time)?);
        let relative = |at: Beat| {
            at.duration_since(start)
                .map(Beat::from)
                .ok_or(PhraseError::Time)
        };

        // At the cut, initialize each lane once from its last preceding write.
        // Include the source order to break ties on repeated writes.
        let mut held = BTreeMap::new();
        for &(edge, action) in &self.points {
            if edge.at < start {
                let key = match action {
                    PhraseEvent::Midi(MidiMessage::Control(cc, _)) => (false, u16::from(cc)),
                    PhraseEvent::Set { parameter, .. } => (true, parameter),
                    _ => continue,
                };
                let entry = held.entry(key).or_insert((edge, action));
                if edge > entry.0 {
                    *entry = (edge, action);
                }
            }
        }
        let mut prior: Vec<_> = held.into_values().collect();
        prior.sort_unstable_by_key(|&(edge, _)| edge);
        for (_, action) in prior {
            let edge = out.edge(Beat::ZERO)?;
            out.points.push((edge, action));
        }

        let base = out.orders;
        out.orders = base.checked_add(self.orders).ok_or(PhraseError::Capacity)?;
        for mut gate in self.gates.iter().copied() {
            if gate.off.at <= start || gate.on.at >= end {
                continue;
            }
            if gate.on.at < start {
                gate.slide = false;
            }
            gate.on.at = relative(gate.on.at.max(start))?;
            gate.off.at = relative(gate.off.at.min(end))?;
            gate.on.order = gate.on.order.saturating_add(base);
            gate.off.order = gate.off.order.saturating_add(base);
            out.gates.push(gate);
        }
        for &(edge, action) in &self.points {
            if edge.at >= start && (edge.at < end || edge.at == end && end == self.end()) {
                out.points.push((
                    Edge {
                        at: relative(edge.at)?,
                        order: edge.order.saturating_add(base),
                    },
                    action,
                ));
            }
        }
        // Discard ordinal gaps left by the cut. Otherwise every rotation
        // doubles the order range even if the event count stays constant.
        let mut edges: Vec<_> = out
            .gates
            .iter_mut()
            .flat_map(|gate| [&mut gate.on, &mut gate.off])
            .chain(out.points.iter_mut().map(|(edge, _)| edge))
            .collect();
        edges.sort_unstable_by_key(|edge| edge.order);
        out.orders = edges.len();
        for (order, edge) in edges.into_iter().enumerate() {
            edge.order = order;
        }
        Ok(out)
    }

    /// Rotate right by a beat span modulo the phrase length. A gate crossing
    /// the cut becomes two independently playable gates at the ends.
    ///
    /// # Errors
    /// Rejects a zero-length phrase or unrepresentable cut positions.
    pub fn rotate(&self, by: BeatDuration) -> Result<Self, PhraseError> {
        let shift = by.checked_rem(self.length).ok_or(PhraseError::Range)?;
        if shift == BeatDuration::ZERO {
            return Ok(self.clone());
        }
        let cut = Beat::from(
            self.end()
                .duration_since(Beat::from(shift))
                .ok_or(PhraseError::Time)?,
        );
        self.slice(cut..self.end())?
            .then(&self.slice(Beat::ZERO..cut)?)
    }
}

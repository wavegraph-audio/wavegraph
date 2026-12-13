//! Allocation-free queries shared by the desktop and embedded responders.
//!
//! Each call emits one bounded record. Keep the underlying assignment and
//! descriptors fixed until the transfer ends. Validate the target against the
//! currently applied graph before serving any of these operations.

use crate::v2::{Error, READ, Reply, Request, WATCH, WRITE};
use wavegraph_core::parameter::{Descriptor, State};

fn access(d: &Descriptor) -> u8 {
    (if d.readable { READ } else { 0 })
        | (if d.writable { WRITE } else { 0 })
        | (if d.readable && d.watchable { WATCH } else { 0 })
}

/// Look up a native parameter for an operation supported by the host.
///
/// # Errors
/// Rejects unknown IDs and operations that the instrument does not expose.
pub fn find(
    descriptors: &'static [Descriptor],
    id: u16,
    operation: u8,
) -> Result<&'static Descriptor, Error> {
    let d = descriptors
        .iter()
        .find(|d| d.id == id)
        .ok_or(Error::Invalid)?;
    if operation == 0 || access(d) & operation != operation {
        return Err(Error::Unsupported);
    }
    Ok(d)
}

/// Check a parameter request against the descriptors of its resolved target.
/// A long poll needs the same parameter access as a single watch. Hosts still
/// enforce instrument-specific edit constraints before queueing a write.
///
/// # Errors
/// Returns [`Error::Unsupported`] for a disallowed operation and
/// [`Error::Invalid`] for other requests, unknown IDs, or invalid values.
pub fn validate_parameter(
    request: Request,
    descriptors: &'static [Descriptor],
) -> Result<(), Error> {
    let (id, operation) = match request {
        Request::Get(_, id) => (id, READ),
        Request::Watch(_, id, _) | Request::Wait(_, id, _) => (id, WATCH),
        Request::Set(_, id, _) => (id, WRITE),
        _ => return Err(Error::Invalid),
    };
    let descriptor = find(descriptors, id, operation)?;
    if let Request::Set(_, _, value) = request
        && !descriptor.accepts(value)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Return the zero-based record of a description or MIDI explanation.
/// Stop at the first End or Error.
#[must_use]
pub fn record(
    request: Request,
    descriptors: &'static [Descriptor],
    operations: u8,
    index: usize,
) -> Reply<'static> {
    // Record zero reports the count. Use the same iterator for counting and
    // selecting MIDI mappings, including controllers shared by several knobs.
    let count = |n: usize| u16::try_from(n).map_or(Reply::Error(Error::Invalid), Reply::Count);
    let item = index.checked_sub(1);
    match request {
        Request::Describe(_) => {
            let Some(mut index) = item else {
                return count(descriptors.len());
            };
            for d in descriptors {
                if index == 0 {
                    let Ok(choices) = u8::try_from(d.choices.len()) else {
                        return Reply::Error(Error::Invalid);
                    };
                    return Reply::Parameter {
                        id: d.id,
                        key: d.key,
                        label: d.label,
                        unit: d.unit,
                        min: d.min,
                        max: d.max,
                        integer: d.integer,
                        operations: operations & access(d),
                        ccs: d.ccs,
                        choices,
                    };
                }
                index = index.saturating_sub(1);
                if let Some(choice) = d.choices.get(index) {
                    return Reply::Choice(choice);
                }
                index = index.saturating_sub(d.choices.len());
            }
            Reply::End
        }
        Request::Explain(_, cc @ 0..=127, value @ 0..=127) => {
            let mut mapped = descriptors.iter().filter(|d| d.ccs.contains(&cc));
            let Some(index) = item else {
                return count(mapped.count());
            };
            mapped
                .nth(index)
                .map_or(Reply::End, |d| Reply::Mapped(d.id, (d.from_midi)(value)))
        }
        _ => Reply::Error(Error::Invalid),
    }
}

/// Reply immediately from one applied audio block. Use [`observe`] to hold a long poll.
#[must_use]
pub fn value(request: Request, frame: u64, state: State) -> Reply<'static> {
    observe(request, frame, state, true).unwrap_or(Reply::Unchanged)
}

/// Check a read against an accepted block. Revalidate the binding before every
/// observation. On `None`, await another block or the original deadline. Never
/// extend that deadline because the audio clock advanced.
#[must_use]
pub fn observe(
    request: Request,
    frame: u64,
    state: State,
    expired: bool,
) -> Option<Reply<'static>> {
    Some(match request {
        Request::Wait(_, _, watch) if watch.state == state => {
            return expired.then_some(Reply::Unchanged);
        }
        Request::Watch(_, _, after) if after == frame => Reply::Unchanged,
        Request::Watch(_, _, after) if after > frame => Reply::Error(Error::Stale),
        Request::Get(..) | Request::Watch(..) | Request::Wait(..) => Reply::Value { frame, state },
        _ => Reply::Error(Error::Invalid),
    })
}

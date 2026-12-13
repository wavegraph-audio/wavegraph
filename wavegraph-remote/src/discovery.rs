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

/// Return the zero-based record of a description or MIDI explanation.
/// Stop at the first End or Error.
#[must_use]
pub fn record(
    request: Request,
    descriptors: &'static [Descriptor],
    operations: u8,
    mut index: usize,
) -> Reply<'static> {
    if index == 0 {
        let count = match request {
            Request::Describe(_) => descriptors.len(),
            Request::Explain(_, cc @ 0..=127, 0..=127) => {
                descriptors.iter().filter(|d| d.ccs.contains(&cc)).count()
            }
            _ => return Reply::Error(Error::Invalid),
        };
        return u16::try_from(count).map_or(Reply::Error(Error::Invalid), Reply::Count);
    }
    index = index.saturating_sub(1);
    match request {
        Request::Describe(_) => {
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
        Request::Explain(_, cc @ 0..=127, value @ 0..=127) => descriptors
            .iter()
            .filter(|d| d.ccs.contains(&cc))
            .nth(index)
            .map_or(Reply::End, |d| Reply::Mapped(d.id, (d.from_midi)(value))),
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
    if let Request::Wait(_, _, watch) = request {
        if watch.state == state {
            return expired.then_some(Reply::Unchanged);
        }
        return Some(Reply::Value { frame, state });
    }
    Some(match request {
        Request::Watch(_, _, after) if after == frame => Reply::Unchanged,
        Request::Watch(_, _, after) if after > frame => Reply::Error(Error::Stale),
        Request::Get(..) | Request::Watch(..) => Reply::Value { frame, state },
        _ => Reply::Error(Error::Invalid),
    })
}

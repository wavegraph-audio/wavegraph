//! Commit complete live phrases through the host's normal control queue.

use crate::Control;
use std::io;
use wavegraph_remote::{
    protocol::{MAX_FRAME, MAX_PAYLOAD},
    v2::{
        Error,
        live::{self, Action, Reply, Request, Upload},
    },
};

pub(super) fn response(
    control: &Control,
    bytes: &[u8],
    request: u32,
    response: &mut Vec<u8>,
    upload: &mut Upload,
) -> io::Result<()> {
    let reply = answer(control, bytes, upload).unwrap_or_else(Reply::Error);
    let mut frame = [0; MAX_FRAME];
    let n = live::encode_reply(request, reply, &mut frame).map_err(io::Error::other)?;
    super::append_frame(response, &frame[..n])
}

fn answer(control: &Control, bytes: &[u8], upload: &mut Upload) -> Result<Reply, Error> {
    let (id, query) = live::decode_request(bytes, &mut [0; MAX_PAYLOAD]).map_err(|_| {
        // A malformed frame never reaches the assembler. Retire any
        // previous transfer so it cannot commit after a failed replacement.
        *upload = Upload::default();
        Error::Invalid
    })?;
    if matches!(query, Request::Begin { .. }) {
        // Even a stale Begin supersedes the previous upload on this stream.
        *upload = Upload::default();
    }
    if control.accepted.borrow().frame.is_none() {
        return Err(Error::NotReady);
    }
    // Check the same immutable assignment as parameter edits. Continuation
    // frames name the upload on this stream and inherit its original target.
    if let Some(target) = query.target().or_else(|| upload.target()) {
        super::discovery::resolve(control, target)?;
    }

    match upload.accept(id, query)? {
        Action::Accepted => Ok(Reply::Queued),
        Action::Launch {
            target,
            when,
            length,
            events,
        } => control
            .launch_events(target.node, length, events, when)
            .map(Reply::Launched)
            .map_err(rejection),
        Action::Stop(target, when) => {
            control.stop_loop_at(target.node, when).map_err(rejection)?;
            Ok(Reply::Queued)
        }
        Action::Cancel(target) => {
            control.cancel_loop_at(target.node).map_err(rejection)?;
            Ok(Reply::Queued)
        }
        Action::Status(target) => control
            .loop_status_at(target.node)
            .map(Reply::Status)
            .map_err(rejection),
    }
}

fn rejection(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::WouldBlock => Error::Busy,
        io::ErrorKind::BrokenPipe => Error::NotReady,
        io::ErrorKind::Unsupported => Error::Unsupported,
        io::ErrorKind::NotFound => Error::Stale,
        _ => Error::Invalid,
    }
}

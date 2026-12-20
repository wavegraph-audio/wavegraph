//! Private Remote v2 binding for wavegraph.rb.
//!
//! Ruby owns the socket's lifetime and the public objects. The Rust client
//! owns framing, request IDs, graph validation, and observation cursors.
//! JSON carries variable-length replies across the language boundary only.
//! The socket still carries ordinary MIDI and WaveGraph SysEx.
#![cfg(unix)]

extern crate alloc;

use alloc::{ffi::CString, sync::Arc};
use core::{
    ffi::{c_char, c_int},
    panic::AssertUnwindSafe,
    ptr,
    time::Duration,
};
use serde_json::{Value, json};
use std::{
    io,
    os::{fd::BorrowedFd, unix::net::UnixStream},
    panic::catch_unwind,
    sync::Mutex,
    time::Instant,
};
use wavegraph_core::parameter::ParameterOwner;
use wavegraph_remote::{
    Channel, Client, Graph, Observation, Port, PortKind, Subscription, Transport, UnixTransport,
    v2::{self, Target},
};

const TIMEOUT: Duration = Duration::from_secs(2);

type Writer = Arc<Mutex<UnixTransport>>;

// A single request owns the reader until its last reply. Lock the writer
// for just one complete frame so Note Off can get through during a Wait.
struct Duplex {
    reader: UnixTransport,
    writer: Writer,
}

impl Transport for Duplex {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        send(&self.writer, bytes)
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<Vec<u8>> {
        self.reader.receive(timeout)
    }
}

fn send(writer: &Writer, bytes: &[u8]) -> io::Result<()> {
    writer
        .lock()
        .map_err(|_| io::Error::other("writer unavailable"))?
        .send(bytes)
}

struct Remote {
    client: Mutex<Client<Duplex>>,
    writer: Writer,
}

impl Remote {
    fn open(stream: UnixStream) -> io::Result<Self> {
        // Ruby sockets can start in nonblocking mode. Only this client
        // performs I/O after handoff. UnixTransport bounds each read.
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let writer = Arc::new(Mutex::new(UnixTransport::from(stream.try_clone()?)));
        let client = Client::new(Duplex {
            reader: UnixTransport::from(stream),
            writer: writer.clone(),
        });
        Ok(Self {
            client: Mutex::new(client),
            writer,
        })
    }

    fn client(&self) -> io::Result<std::sync::MutexGuard<'_, Client<Duplex>>> {
        self.client
            .lock()
            .map_err(|_| io::Error::other("client unavailable"))
    }
}

fn ports(ports: &[Port]) -> Vec<Value> {
    ports
        .iter()
        .map(|p| {
            let kind = match p.kind {
                PortKind::Signal => "signal",
                PortKind::Message => "message",
            };
            json!({"name": p.name, "kind": kind})
        })
        .collect()
}

fn graph(snapshot: &Graph) -> io::Result<Value> {
    let nodes = snapshot.nodes.iter().map(|n| {
        json!({
            "id": n.id, "generation": n.generation, "alias": n.alias,
            "kind": n.kind, "instance": n.instance.as_ref().map(ToString::to_string),
            "track": n.track, "channel": n.midi_channel.map(Channel::number),
            "definition": n.definition, "inlets": ports(&n.inlets), "outlets": ports(&n.outlets),
        })
    }).collect::<Vec<_>>();
    let connections = snapshot
        .connections()?
        .iter()
        .map(|c| json!({"source": c.source.to_string(), "destination": c.destination.to_string()}))
        .collect::<Vec<_>>();
    Ok(json!({
        "session": snapshot.session, "revision": snapshot.revision,
        "first_frame": snapshot.first_frame, "nodes": nodes,
        "connections": connections, "outputs": snapshot.outputs,
    }))
}

fn observation(o: Observation) -> Value {
    let owner = match o.state.owner {
        ParameterOwner::Program => "program",
        ParameterOwner::Manual => "manual",
        ParameterOwner::Clip => "clip",
    };
    json!({"frame": o.frame, "base": o.state.base, "effective": o.state.effective, "owner": owner})
}

// Keep the C layout private to this gem. A binding is captured at discovery
// and sent unchanged, even after a later snapshot reuses the same node.
#[derive(Clone, Copy)]
#[repr(C)]
struct Binding {
    session: u32,
    revision: u32,
    generation: u32,
    node: u8,
}

impl From<Binding> for Target {
    fn from(b: Binding) -> Self {
        Self {
            session: b.session,
            revision: b.revision,
            node: b.node,
            generation: b.generation,
        }
    }
}

// Each non-null result is a unique, owned JSON string. A successful
// operation with no payload returns NULL, including every MIDI write.
fn boundary(f: impl FnOnce() -> io::Result<Value>) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(io::Error::other("Remote client panicked")));
    let body = match result {
        Ok(Value::Null) => return ptr::null_mut(),
        Ok(v) => v,
        Err(e) => {
            let kind = match e.kind() {
                io::ErrorKind::NotFound => "stale",
                io::ErrorKind::InvalidInput => "invalid",
                io::ErrorKind::TimedOut => "timeout",
                io::ErrorKind::Unsupported => "unsupported",
                io::ErrorKind::WouldBlock => "busy",
                _ => "io",
            };
            json!({"error": kind, "message": e.to_string()})
        }
    };
    // JSON escapes embedded NULs, including in diagnostics.
    CString::new(body.to_string())
        .expect("JSON string")
        .into_raw()
}

// SAFETY: Ruby passes each non-null result of boundary back exactly once.
#[unsafe(no_mangle)]
unsafe extern "C" fn wg_reply_free(reply: *mut c_char) {
    // SAFETY: the caller returns ownership of this string.
    unsafe { drop(CString::from_raw(reply)) }
}

// SAFETY: fd is a connected Unix socket borrowed until return. out points
// to an exclusive, writable pointer slot. Only the duplicate is retained.
#[unsafe(no_mangle)]
unsafe extern "C" fn wg_remote_open(fd: c_int, out: *mut *mut Remote) -> *mut c_char {
    boundary(|| {
        // SAFETY: the Ruby socket remains open for this call.
        let stream = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
        let remote = Remote::open(UnixStream::from(stream))?;
        // SAFETY: the caller supplies the output slot.
        unsafe { out.write(Box::into_raw(Box::new(remote))) };
        Ok(Value::Null)
    })
}

// SAFETY: the Ruby owner returns a live handle once, after all calls finish.
#[unsafe(no_mangle)]
unsafe extern "C" fn wg_remote_free(remote: *mut Remote) {
    // SAFETY: exclusive ownership transfers back to Rust.
    unsafe { drop(Box::from_raw(remote)) }
}

// SAFETY: the Ruby owner returns a live subscription once, with no refresh pending.
#[unsafe(no_mangle)]
unsafe extern "C" fn wg_subscription_free(sub: *mut Subscription) {
    // SAFETY: exclusive ownership transfers back to Rust.
    unsafe { drop(Box::from_raw(sub)) }
}

// All shared Remote references below borrow a live handle for the duration
// of the call. Ruby serializes close with both reads and MIDI writes.
#[unsafe(no_mangle)]
extern "C" fn wg_midi(remote: &Remote, status: u8, key: u8, value: u8) -> *mut c_char {
    boundary(|| {
        let bytes = [status, key, value];
        let len = if status >= 0xf0 { 1 } else { 3 };
        send(&remote.writer, &bytes[..len])?;
        Ok(Value::Null)
    })
}

#[unsafe(no_mangle)]
extern "C" fn wg_hello(remote: &Remote) -> *mut c_char {
    boundary(|| Ok(json!(remote.client()?.hello(TIMEOUT)? & v2::WAIT != 0)))
}

#[unsafe(no_mangle)]
extern "C" fn wg_graph(remote: &Remote) -> *mut c_char {
    boundary(|| {
        let mut client = remote.client()?;
        // A new host may have bound the patch before accepting its first
        // block. Retry only discovery within the original request budget.
        let start = Instant::now();
        loop {
            let left = TIMEOUT
                .checked_sub(start.elapsed())
                .ok_or(io::ErrorKind::TimedOut)?;
            match client.graph(left) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                result => return graph(&result?),
            }
        }
    })
}

#[unsafe(no_mangle)]
extern "C" fn wg_describe(remote: &Remote, binding: Binding) -> *mut c_char {
    boundary(|| {
        let params = remote.client()?.describe(binding.into(), TIMEOUT)?;
        Ok(Value::Array(
            params
                .iter()
                .map(|p| {
                    json!({
                        "id": p.id, "key": p.key, "label": p.label, "unit": p.unit,
                        "min": p.min, "max": p.max, "integer": p.integer,
                        "ccs": p.ccs, "choices": p.choices,
                        "readable": p.operations & v2::READ != 0,
                        "writable": p.operations & v2::WRITE != 0,
                        "watchable": p.operations & v2::WATCH != 0,
                    })
                })
                .collect(),
        ))
    })
}

#[unsafe(no_mangle)]
extern "C" fn wg_explain(remote: &Remote, binding: Binding, cc: u8, value: u8) -> *mut c_char {
    boundary(|| {
        Ok(json!(remote.client()?.explain(
            binding.into(),
            cc,
            value,
            TIMEOUT
        )?))
    })
}

#[unsafe(no_mangle)]
extern "C" fn wg_get(remote: &Remote, binding: Binding, id: u16) -> *mut c_char {
    boundary(|| {
        Ok(observation(remote.client()?.get(
            binding.into(),
            id,
            TIMEOUT,
        )?))
    })
}

#[unsafe(no_mangle)]
extern "C" fn wg_set(remote: &Remote, binding: Binding, id: u16, value: f32) -> *mut c_char {
    boundary(|| {
        remote.client()?.set(binding.into(), id, value, TIMEOUT)?;
        Ok(Value::Null)
    })
}

// SAFETY: out is a writable, exclusive pointer slot, as for wg_remote_open.
#[unsafe(no_mangle)]
unsafe extern "C" fn wg_subscribe(
    remote: &Remote,
    binding: Binding,
    id: u16,
    out: *mut *mut Subscription,
) -> *mut c_char {
    boundary(|| {
        let sub = remote.client()?.subscribe(binding.into(), id, TIMEOUT)?;
        let initial = observation(sub.current);
        // SAFETY: the caller supplies the output slot and owns the cursor.
        unsafe { out.write(Box::into_raw(Box::new(sub))) };
        Ok(initial)
    })
}

// Ruby borrows the subscription exclusively until the refresh returns.
#[unsafe(no_mangle)]
extern "C" fn wg_refresh(
    remote: &Remote,
    sub: &mut Subscription,
    wait: bool,
    timeout_ms: u32,
) -> *mut c_char {
    boundary(|| {
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let mut client = remote.client()?;
        let changed = if wait {
            client.wait_for_change(sub, timeout)?
        } else {
            client.poll(sub, timeout)?
        };
        // Even an idle short poll can advance the frame cursor.
        Ok(json!([changed.is_some(), observation(sub.current)]))
    })
}

//! Allocation-free C ABI for the graph interpreter.
//!
//! A C oscillator can keep its phase across blocks even when the host changes
//! the block length or switches programs. Follow three different lifetimes
//! through the [C embedding guide] and its oscillator example.
//!
//! * **Program.** [`wg_dsp_program_init`] decodes once into caller-owned
//!   storage. A call instruction still borrows its input bus numbers from
//!   the bytecode. Keep both allocations in place until
//!   [`wg_dsp_program_deinit`] ends that borrow.
//! * **Block.** [`wg_dsp_render_f32`] builds a temporary [`Patch`](crate::bytecode::Patch)
//!   from the processor table in [`WgDspRender`]. Reusing the oscillator's
//!   [`user`](WgDspProcessor::user) state preserves its phase. With `F` frames
//!   per bus, frame `t` of bus `b` lives at `samples[b * F + t]`. Changing
//!   the block length changes where each successive bus starts.
//! * **Callback.** The interpreter passes the oscillator a [`WgDspContext`]
//!   with just its planes, events, and a synchronous emitter. Signal planes
//!   skip message ports. For outlets `[Signal, Message, Signal]`, the callback
//!   writes `outputs[0]` and `outputs[1]` and emits on port 1. The pointers
//!   in this view expire when the callback returns.
//!
//! [C embedding guide]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-dsp/FFI.md

use core::{ffi::c_void, ptr, slice};
use heapless::Vec;

use crate::{
    Event, Port, Process, ProcessContext,
    bytecode::{Error, Program},
    dsp::Software,
};

/// C ABI revision. Match this to WG_DSP_ABI_VERSION before using the library.
pub const WG_DSP_ABI_VERSION: u32 = 1;
/// Maximum instructions in one prepared program.
pub const WG_DSP_MAX_OPS: usize = 256;
/// Maximum processors in a render call.
pub const WG_DSP_MAX_OBJECTS: usize = 256;
/// Maximum mono signal buses in a program.
pub const WG_DSP_MAX_BUSES: usize = 256;
/// Maximum total inlets or outlets on one C processor, including message ports.
pub const WG_DSP_MAX_PORTS: usize = 8;
/// Maximum total input events across all processors in a render call.
pub const WG_DSP_MAX_EVENTS: usize = 256;
/// A discrete-message inlet or outlet.
pub const WG_DSP_MESSAGE: u8 = 0;
/// A mono signal inlet or outlet; signal inlets may also receive events.
pub const WG_DSP_SIGNAL: u8 = 1;

/// Recoverable validation errors. No status contains an allocated error string.
#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WgDspStatus {
    /// The operation succeeded.
    Ok = 0,
    /// A required pointer was null.
    Null = 1,
    /// A pointer did not meet its required alignment.
    Alignment = 2,
    /// A length overflowed or could not describe a Rust slice.
    Length = 3,
    /// A fixed ABI capacity was exceeded.
    Capacity = 4,
    /// Missing or unsupported bytecode version.
    Version = 5,
    /// Truncated or unknown instruction.
    Instruction = 6,
    /// A source bus has not yet been produced.
    Bus = 7,
    /// Missing processor or duplicate call to a processor.
    Object = 8,
    /// Invalid port kind, missing callback, or incompatible processor layout.
    Ports = 9,
    /// Insufficient program storage or sample buffers.
    Buffers = 10,
    /// Invalid event destination, frame offset, or order.
    Event = 11,
}

impl From<Error> for WgDspStatus {
    fn from(error: Error) -> Self {
        match error {
            Error::Version => Self::Version,
            Error::Instruction(_) => Self::Instruction,
            Error::Capacity => Self::Capacity,
            Error::Bus => Self::Bus,
            Error::Object => Self::Object,
            Error::Ports => Self::Ports,
            Error::Buffers => Self::Buffers,
            Error::Event => Self::Event,
        }
    }
}

/// A frame-offset message. WaveGraph transports `message` without dereferencing
/// it. The application defines its representation; null is permitted.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WgDspEvent {
    /// Zero-based frame offset. For zero-frame calls, only zero is accepted.
    pub frame: usize,
    /// Local inlet on delivery or local message outlet on emission.
    pub port: usize,
    /// Application-defined borrowed payload.
    pub message: *const c_void,
}

/// A processor's input events in nondecreasing frame order; ties retain order.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WgDspEvents {
    /// Event array, or null when `len` is zero.
    pub data: *const WgDspEvent,
    /// Number of events.
    pub len: usize,
}

/// Emit one event from a processor. Returns 1 if accepted, 0 if rejected.
/// The context, event and payload are borrowed only for this synchronous call.
/// Calls on the same context must not overlap or recurse, including from a sink.
pub type WgDspEmit = unsafe extern "C" fn(context: *mut c_void, event: *const WgDspEvent) -> u8;

/// Host event sink. Returns 1 if accepted, 0 if rejected. It must copy any event
/// it keeps, and arrange a longer payload lifetime itself if needed.
/// A sink must not call back into the active processor's emitter or program.
pub type WgDspSink =
    Option<unsafe extern "C" fn(context: *mut c_void, object: u8, event: *const WgDspEvent) -> u8>;

/// Borrowed view passed to a C processor for one synchronous callback.
/// No pointer in this view may be retained after the callback returns.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WgDspContext {
    /// Number of samples in each input and output plane.
    pub frames: usize,
    /// One read-only plane per signal inlet, in inlet order.
    pub inputs: *const *const f32,
    /// Number of input planes.
    pub input_count: usize,
    /// One writable plane per signal outlet, in outlet order. Fully overwrite
    /// each output; never write through an input pointer.
    pub outputs: *const *mut f32,
    /// Number of output planes.
    pub output_count: usize,
    /// Validated events for this processor. Payloads belong to the application.
    pub events: *const WgDspEvent,
    /// Number of events.
    pub event_count: usize,
    /// Synchronous event emitter, always non-null in a processor callback.
    pub emit: WgDspEmit,
    /// Pass this opaque value unchanged to `emit`.
    pub emit_context: *mut c_void,
}

/// Process one block. Do not throw exceptions, longjmp, unwind, retain the
/// context, or reenter rendering with state or storage borrowed by this call.
pub type WgDspProcess =
    Option<unsafe extern "C" fn(user: *mut c_void, context: *const WgDspContext)>;

/// Application-owned state and fixed port layout for one graph object.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WgDspProcessor {
    /// Passed unchanged to `process`; may be null if the callback permits it.
    pub user: *mut c_void,
    /// WG_DSP_MESSAGE or WG_DSP_SIGNAL for each inlet; null if empty.
    pub inlets: *const u8,
    /// Total inlets, at most WG_DSP_MAX_PORTS.
    pub inlet_count: usize,
    /// WG_DSP_MESSAGE or WG_DSP_SIGNAL for each outlet; null if empty.
    pub outlets: *const u8,
    /// Total outlets, at most WG_DSP_MAX_PORTS.
    pub outlet_count: usize,
    /// Required callback. The caller owns and eventually destroys `user`.
    pub process: WgDspProcess,
}

/// Arguments borrowed for one render call. This structure and all its metadata
/// remain immutable until rendering returns; only sample planes and processor
/// state may be changed by callbacks.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WgDspRender {
    /// Processor table indexed by bytecode object ID.
    pub processors: *const WgDspProcessor,
    /// Table length, at most WG_DSP_MAX_OBJECTS.
    pub processor_count: usize,
    /// Contiguous, initialized planar samples: bus i starts at i * frames.
    /// Required planes are exclusively borrowed; null is allowed if no samples
    /// are needed. Extra samples are ignored and left unchanged.
    pub samples: *mut f32,
    /// Available samples, not bytes. Must be at least program_buses * frames.
    pub sample_count: usize,
    /// Runtime block length. Zero delivers offset-zero events without audio.
    pub frames: usize,
    /// Per-object event lists. Omitted trailing lists are empty.
    pub events: *const WgDspEvents,
    /// Number of lists, no greater than processor_count. Null is allowed at zero.
    pub event_list_count: usize,
    /// Optional host sink. With no sink, the processor's emitter returns zero.
    pub sink: WgDspSink,
    /// Passed unchanged to `sink`; may be null if the sink permits it.
    pub sink_context: *mut c_void,
}

/// Opaque prepared program and reusable scratch, placed in caller-owned storage.
/// Its bytecode is borrowed immutably until deinit. Handles must not be copied
/// or moved, and access to a handle must be serialized, including from callbacks.
#[derive(Debug)]
pub struct WgDspProgram<'code> {
    program: Program<'code, WG_DSP_MAX_OPS, WG_DSP_MAX_PORTS>,
    nodes: Vec<Node, WG_DSP_MAX_OBJECTS>,
    events: Vec<Event<*const c_void>, WG_DSP_MAX_EVENTS>,
}

/// Return the loaded library's C ABI revision.
#[unsafe(no_mangle)]
pub extern "C" fn wg_dsp_abi_version() -> u32 {
    WG_DSP_ABI_VERSION
}

/// Required bytes of caller-owned storage. Query the loaded library; the size
/// is target-dependent and is not part of the stable C structure layout.
#[unsafe(no_mangle)]
pub extern "C" fn wg_dsp_program_size() -> usize {
    size_of::<WgDspProgram<'_>>()
}

/// Required alignment of caller-owned program storage.
#[unsafe(no_mangle)]
pub extern "C" fn wg_dsp_program_align() -> usize {
    align_of::<WgDspProgram<'_>>()
}

/// Decode bytecode into caller-owned aligned storage, outside the audio callback.
/// On success, write the handle to `output`. On validation failure, write null
/// to a valid `output` and leave storage unchanged. No heap allocation occurs.
///
/// # Safety
/// `output` must be writable for one pointer. `storage` must be writable for
/// `storage_len` bytes, aligned as queried, and not contain a live handle.
/// `code` must be readable for `code_len` initialized bytes and remain alive
/// and unchanged until deinit. These three memory regions must be disjoint.
/// Storage and bytecode must not be accessed incompatibly during the handle's
/// lifetime. Null and misaligned pointers are rejected before dereferencing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wg_dsp_program_init<'code>(
    storage: *mut c_void,
    storage_len: usize,
    code: *const u8,
    code_len: usize,
    output: *mut *mut WgDspProgram<'code>,
) -> WgDspStatus {
    if let Err(error) = check_pointer(output) {
        return error;
    }

    // Publish a handle only after decoding succeeds. All early returns
    // below leave a null result and the caller's program storage untouched.
    // SAFETY: The caller supplies writable output storage. Use a raw write:
    // C output parameters need not contain an initialized value on entry.
    unsafe { output.write(ptr::null_mut()) };

    let handle = storage.cast::<WgDspProgram<'code>>();
    if let Err(error) = check_pointer(handle) {
        return error;
    }
    if storage_len < wg_dsp_program_size() {
        return WgDspStatus::Buffers;
    }

    // SAFETY: The caller guarantees immutable bytecode for the handle lifetime.
    let code = match unsafe { checked_slice(code, code_len) } {
        Ok(code) => code,
        Err(error) => return error,
    };
    let program = match Program::decode(code) {
        Ok(program) => program,
        Err(error) => return error.into(),
    };

    // SAFETY: Storage has the queried size/alignment and no live Rust value.
    unsafe {
        handle.write(WgDspProgram {
            program,
            nodes: Vec::new(),
            events: Vec::new(),
        });
    }
    // SAFETY: Output was validated above and remains exclusively writable.
    unsafe { output.write(handle) };
    WgDspStatus::Ok
}

/// End the bytecode borrow and destroy the handle without freeing its storage.
/// Null is a successful no-op. The caller may free or reinitialize storage after
/// success; no subsequent call may use the old handle.
///
/// # Safety
/// A non-null pointer must refer to one live handle returned by init, with
/// exclusive access. Do not deinit twice or from within a callback on the handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wg_dsp_program_deinit(program: *mut WgDspProgram<'_>) -> WgDspStatus {
    if program.is_null() {
        return WgDspStatus::Ok;
    }
    if let Err(error) = check_pointer(program) {
        return error;
    }
    // SAFETY: The caller guarantees a live, exclusively accessible handle.
    unsafe { ptr::drop_in_place(program) };
    WgDspStatus::Ok
}

/// Write the required number of mono buses to `output`.
///
/// # Safety
/// `program` must be a live handle, and `output` must be writable and disjoint
/// from the handle and its bytecode. Serialize this call with all handle access.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wg_dsp_program_buses(
    program: *const WgDspProgram<'_>,
    output: *mut usize,
) -> WgDspStatus {
    if let Err(error) = check_pointer(output) {
        return error;
    }
    // SAFETY: The caller supplies a live handle and disjoint output storage.
    match unsafe { checked_ref(program) } {
        Ok(program) => {
            // SAFETY: Initialize a potentially uninitialized C output parameter.
            unsafe { output.write(program.program.buses()) };
            WgDspStatus::Ok
        }
        Err(error) => error,
    }
}

/// Render f32 audio through the prepared graph. Gains and mixes preserve
/// headroom, so processor inputs can exceed [-1, 1]. After the last reader,
/// the VM clips gain and mix results to [-1, 1] for the host. Native
/// processor outputs retain the amplitudes written by the callback.
///
/// The wrapper uses no allocation, locks, logging, or background work.
/// All input validation finishes before a processor or sink call or sample
/// write. On validation failure, samples and processor state are unchanged.
/// Internal scratch may change. Processor and sink work must meet the
/// application's audio deadline.
///
/// # Safety
/// `program` must be a live, exclusively accessible handle. `render`, its
/// tables, port arrays and event arrays must be readable, initialized and
/// immutable for this call. The required sample region must be initialized,
/// writable and disjoint from all metadata, bytecode, handle storage, and
/// processor/sink state. Processor/sink state must satisfy its callback's
/// contract and cannot alias any Rust borrow. Payloads must remain valid for
/// callbacks that use them. No other thread or callback may access the handle,
/// mutate input metadata or access the required sample region during rendering,
/// except through the callback's supplied plane pointers. Callbacks must return
/// normally and not retain borrowed pointers. Null with zero length is allowed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wg_dsp_render_f32(
    program: *mut WgDspProgram<'_>,
    render: *const WgDspRender,
) -> WgDspStatus {
    // SAFETY: The caller guarantees the documented validity and non-aliasing.
    let (program, render) = unsafe { (checked_mut(program), checked_ref(render)) };
    let (program, render) = match (program, render) {
        (Ok(program), Ok(render)) => (program, render),
        (Err(error), _) | (_, Err(error)) => return error,
    };

    // SAFETY: The caller guarantees all nested storage and callback contracts.
    match unsafe { render_block(program, render) } {
        Ok(()) => WgDspStatus::Ok,
        Err(error) => error,
    }
}

#[derive(Debug)]
struct Node {
    user: *mut c_void,
    process: unsafe extern "C" fn(user: *mut c_void, context: *const WgDspContext),
    inlets: Vec<Port, WG_DSP_MAX_PORTS>,
    outlets: Vec<Port, WG_DSP_MAX_PORTS>,
    events: *const WgDspEvent,
    event_start: usize,
    event_len: usize,
}

impl Process<*const c_void, f32> for Node {
    fn inlets(&self) -> &[Port] {
        &self.inlets
    }

    fn outlets(&self) -> &[Port] {
        &self.outlets
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, *const c_void, f32>) {
        // Rust gives each slice its own length. C receives that shared
        // frame count once and a compact table of pointers to the same
        // samples. Binding proved both tables fit the port capacity.
        let inputs: Vec<_, WG_DSP_MAX_PORTS> = cx.inputs.iter().map(|b| b.as_ptr()).collect();
        let outputs: Vec<_, WG_DSP_MAX_PORTS> =
            cx.outputs.iter_mut().map(|b| b.as_mut_ptr()).collect();

        // Pair the C function pointer with its per-call state. The sink
        // already knows this object's ID. Keep the full outlet layout for
        // checking message ports, including gaps between signal outlets.
        let mut emission = Emission {
            sink: cx.emit,
            outlets: &self.outlets,
            frames: cx.frames,
            previous: 0,
        };

        let context = WgDspContext {
            frames: cx.frames,
            inputs: inputs.as_ptr(),
            input_count: inputs.len(),
            outputs: outputs.as_ptr(),
            output_count: outputs.len(),
            events: self.events,
            event_count: self.event_len,
            emit: emit_event,
            emit_context: ptr::from_mut(&mut emission).cast(),
        };

        // SAFETY: Node is private and built only while validating a render call.
        // The caller promises the callback honors this view's exclusive borrows.
        unsafe { (self.process)(self.user, &context) };
    }
}

struct Emission<'a> {
    sink: &'a mut dyn FnMut(Event<*const c_void>) -> Result<(), Event<*const c_void>>,
    outlets: &'a [Port],
    frames: usize,
    previous: usize,
}

/// cbindgen:ignore
unsafe extern "C" fn emit_event(context: *mut c_void, event: *const WgDspEvent) -> u8 {
    // SAFETY: The C callback must return the context supplied by Node::process,
    // only during that call, and provide a readable event when non-null/aligned.
    let (context, event) = unsafe {
        (
            checked_mut(context.cast::<Emission<'_>>()),
            checked_ref(event),
        )
    };
    let (Ok(context), Ok(event)) = (context, event) else {
        return 0;
    };

    // A block covers offsets 0..frames. A zero-frame call still has
    // one instant, offset zero. Check order within this processor only.
    if event.frame >= context.frames.max(1)
        || event.frame < context.previous
        || context.outlets.get(event.port) != Some(&Port::Message)
    {
        return 0;
    }

    // Advance the ordering bound only on acceptance. A full host queue
    // can reject an event without consuming its position in the block.
    let message = Event {
        frame: event.frame,
        port: event.port,
        message: event.message,
    };
    if (context.sink)(message).is_ok() {
        context.previous = event.frame;
        1
    } else {
        0
    }
}

unsafe fn render_block(
    state: &mut WgDspProgram<'_>,
    render: &WgDspRender,
) -> Result<(), WgDspStatus> {
    if render.processor_count > WG_DSP_MAX_OBJECTS {
        return Err(WgDspStatus::Capacity);
    }
    if render.event_list_count > render.processor_count {
        return Err(WgDspStatus::Event);
    }

    // B buses of F frames occupy B * F floats. First check the count in
    // elements against the host's capacity. checked_slice_mut later checks
    // the byte span of just that prefix before borrowing it.
    let required = state
        .program
        .buses()
        .checked_mul(render.frames)
        .ok_or(WgDspStatus::Length)?;
    if render.sample_count < required {
        return Err(WgDspStatus::Buffers);
    }

    // SAFETY: Metadata is immutable and valid for the duration of rendering.
    let processors = unsafe { checked_slice(render.processors, render.processor_count)? };
    // SAFETY: As above; missing trailing lists are treated as empty below.
    let event_lists = unsafe { checked_slice(render.events, render.event_list_count)? };

    // Reuse the decoded schedule but discard old pointers. The host may
    // have replaced every descriptor and payload since the previous call.
    state.nodes.clear();
    state.events.clear();

    for (index, processor) in processors.iter().enumerate() {
        let process = processor.process.ok_or(WgDspStatus::Ports)?;
        // SAFETY: The caller supplies readable, immutable port arrays.
        let inlets = unsafe { ports(processor.inlets, processor.inlet_count)? };
        // SAFETY: Same contract as the inlet array.
        let outlets = unsafe { ports(processor.outlets, processor.outlet_count)? };

        // Event capacity is shared by all processors. The number already
        // copied is the sum of earlier list lengths, so it doubles as the
        // start index of this processor's events in the flat scratch array.
        let events = event_lists.get(index).copied().unwrap_or(WgDspEvents {
            data: ptr::null(),
            len: 0,
        });
        if events.len > WG_DSP_MAX_EVENTS.saturating_sub(state.events.len()) {
            return Err(WgDspStatus::Capacity);
        }
        let event_start = state.events.len();

        // SAFETY: The caller supplies valid immutable C events. Copy fields:
        // Rust Event<M> has no promised C representation.
        for event in unsafe { checked_slice(events.data, events.len)? } {
            state
                .events
                .push(Event {
                    frame: event.frame,
                    port: event.port,
                    message: event.message,
                })
                .map_err(|_| WgDspStatus::Capacity)?;
        }

        // The interpreter validates the Rust copies. The C callback reads
        // the original immutable array at events.data. Both views carry
        // the same payload pointers, so no payload storage changes hands.
        state
            .nodes
            .push(Node {
                user: processor.user,
                process,
                inlets,
                outlets,
                events: events.data,
                event_start,
                event_len: events.len,
            })
            .map_err(|_| WgDspStatus::Capacity)?;
    }

    // Borrow the ranges only after the final append, since pushing
    // another event would need exclusive access to the whole vector.
    let mut events: Vec<&[Event<*const c_void>], WG_DSP_MAX_OBJECTS> = Vec::new();
    for node in &state.nodes {
        let end = node.event_start.saturating_add(node.event_len);
        events
            .push(&state.events[node.event_start..end])
            .map_err(|_| WgDspStatus::Capacity)?;
    }

    // Bind against this block's descriptors so even a change of processor
    // table must satisfy the signal counts in the original instructions.
    let mut nodes: Vec<_, WG_DSP_MAX_OBJECTS> = state.nodes.iter_mut().collect();
    let mut patch = state.program.bind_nodes(&mut nodes)?;

    // SAFETY: The caller provides initialized exclusive sample storage disjoint
    // from all metadata, program storage, bytecode and callback state.
    let mut samples = unsafe { checked_slice_mut(render.samples, required)? };
    let mut buffers: Vec<_, WG_DSP_MAX_BUSES> = Vec::new();

    // Before bus b, the remaining slice starts at b * F. Splitting off
    // its first F samples gives a disjoint plane and advances to (b + 1) * F.
    for _ in 0..state.program.buses() {
        // Splitting at zero is intentional for control-only calls, and produces
        // valid empty slices without dereferencing a null C pointer.
        let (bus, rest) = samples.split_at_mut(render.frames);
        buffers.push(bus).map_err(|_| WgDspStatus::Capacity)?;
        samples = rest;
    }

    // render_slices checks all incoming events before the first callback
    // or sample write. Sink rejection below affects only the outgoing event.
    patch.render_slices(
        &mut Software,
        &mut buffers,
        render.frames,
        &events,
        |object, event| {
            let Some(sink) = render.sink else {
                return Err(event);
            };

            let ffi_event = WgDspEvent {
                frame: event.frame,
                port: event.port,
                message: event.message,
            };

            // SAFETY: The caller provides the synchronous sink and valid state;
            // ffi_event is borrowed only for this call, with no retained pointer.
            if unsafe { sink(render.sink_context, object, &ffi_event) } == 1 {
                Ok(())
            } else {
                Err(event)
            }
        },
    )?;
    Ok(())
}

unsafe fn ports(data: *const u8, len: usize) -> Result<Vec<Port, WG_DSP_MAX_PORTS>, WgDspStatus> {
    if len > WG_DSP_MAX_PORTS {
        return Err(WgDspStatus::Capacity);
    }
    let mut ports = Vec::new();
    // SAFETY: The render caller guarantees readable immutable port storage.
    for &port in unsafe { checked_slice(data, len)? } {
        ports
            .push(match port {
                WG_DSP_MESSAGE => Port::Message,
                WG_DSP_SIGNAL => Port::Signal,
                _ => return Err(WgDspStatus::Ports),
            })
            .map_err(|_| WgDspStatus::Capacity)?;
    }
    Ok(ports)
}

fn check_pointer<T>(data: *const T) -> Result<(), WgDspStatus> {
    if data.is_null() {
        Err(WgDspStatus::Null)
    } else if !data.is_aligned() {
        Err(WgDspStatus::Alignment)
    } else {
        Ok(())
    }
}

fn check_slice<T>(data: *const T, len: usize) -> Result<(), WgDspStatus> {
    // The ABI permits (NULL, 0). The slice constructors below return Rust
    // empty slices for that case, since from_raw_parts requires a non-null,
    // aligned pointer even for an empty slice.
    if len == 0 {
        return Ok(());
    }
    check_pointer(data)?;

    // Even if the unsigned byte count fits, a Rust slice must fit in a
    // signed pointer offset. The caller still guarantees one live allocation.
    let bytes = len.checked_mul(size_of::<T>()).ok_or(WgDspStatus::Length)?;
    if bytes > isize::MAX as usize {
        Err(WgDspStatus::Length)
    } else {
        Ok(())
    }
}

unsafe fn checked_ref<'a, T>(data: *const T) -> Result<&'a T, WgDspStatus> {
    check_pointer(data)?;
    // SAFETY: The caller establishes validity and the lifetime after these checks.
    Ok(unsafe { &*data })
}

unsafe fn checked_mut<'a, T>(data: *mut T) -> Result<&'a mut T, WgDspStatus> {
    check_pointer(data)?;
    // SAFETY: The caller establishes validity, exclusivity and the lifetime.
    Ok(unsafe { &mut *data })
}

unsafe fn checked_slice<'a, T>(data: *const T, len: usize) -> Result<&'a [T], WgDspStatus> {
    check_slice(data, len)?;
    if len == 0 {
        return Ok(&[]);
    }
    // SAFETY: The caller guarantees valid initialized storage for this lifetime;
    // nullness, alignment and representable byte length were checked above.
    Ok(unsafe { slice::from_raw_parts(data, len) })
}

unsafe fn checked_slice_mut<'a, T>(data: *mut T, len: usize) -> Result<&'a mut [T], WgDspStatus> {
    check_slice(data, len)?;
    if len == 0 {
        return Ok(&mut []);
    }
    // SAFETY: The caller also guarantees exclusive access and disjoint storage.
    Ok(unsafe { slice::from_raw_parts_mut(data, len) })
}

//! A bounded interpreter for compiled, feed-forward signal graphs.
//!
//! A patch has two kinds of memory. An **object** such as an oscillator
//! remembers its phase from one block to the next. A **bus** holds one
//! block of samples for one signal. Several instructions can read the same
//! bus, so the oscillator can feed both channels without running twice.
//!
//! # Compiling a `.wg` patch
//!
//! [`wavegraph-compiler`] compiles WaveGraph Language source into this wire
//! format. Its [`compile`] function takes the source text and a catalog of
//! native processor types and their named signal ports. Given an `input`
//! source with an `out` outlet, this patch sends the signal to the left
//! channel at full gain and to the right channel at half gain.
//!
//! ```text
//! node source input
//! gain half source.out 64
//! output left source.out
//! output right half.out
//! ```
//!
//! The [`CompiledPatch`] contains the following [wire instructions] after
//! the version byte. The output declarations select buses `[0, 1]` in
//! `outputs`. Neither selection requires an instruction or a sample copy.
//!
//! | Bytes | Operation | Bus written at frame `t` |
//! | --- | --- | --- |
//! | `1, 0, 0, 1` | Call object 0 with no signal inlets and one signal outlet | Bus 0 gets the source sample `x[t]`. |
//! | `2, 0, 64` | Apply gain 64 to bus 0 | Bus 1 gets `x[t] * 64 / 128`, rounded down for Q23. |
//!
//! Load `bytecode` and `outputs` once with [`Program::load`]. Create a [`Process`]
//! for each entry in `nodes` and pass the instances to [`Program::bind`] in
//! that order. Allocate [`Program::buses`] mono buffers. On each call to
//! [`Patch::render`], pass any new events for object 0 and read the left
//! and right signals from the two [taps](Patch::taps).
//!
//! Compilation uses `alloc` and can run ahead of time on a host. An embedded
//! target can bind and render the compiled patch without a heap.
//!
//! # Why an instruction can never overwrite its own input
//!
//! Before instruction `i`, let `B[i]` count the buses already produced.
//! Start with `B[0] = 0`. A call produces one bus per signal outlet, while
//! gain and mix each produce one bus. If the instruction produces `n` buses,
//! its inputs must all be below `B[i]`, its outputs occupy the half-open
//! range `B[i]..B[i] + n`, and the next count is `B[i + 1] = B[i] + n`.
//!
//! The decoder checks this rule once. Every instruction reads a prefix
//! and writes only its own new outputs. This also holds when recomputing
//! wide counts for a later mix. Both inputs can share the same bus.
//! A feedback loop that needs an earlier sample must keep that history
//! inside a processor because the bus table starts over every block.
//!
//! [wire instructions]: https://docs.rs/wavegraph-core/latest/wavegraph_core/bytecode/
//! [`wavegraph-compiler`]: https://docs.rs/wavegraph-compiler/
//! [`compile`]: https://docs.rs/wavegraph-compiler/latest/wavegraph_compiler/fn.compile.html
//! [`CompiledPatch`]: https://docs.rs/wavegraph-compiler/latest/wavegraph_compiler/struct.CompiledPatch.html

use crate::{Dsp, Event, Port, Process, ProcessContext};
use core::{fmt, marker::PhantomData};
use heapless::Vec;
use wavegraph_core::BusFormat;

mod arithmetic;

pub use wavegraph_core::bytecode::{DecodeError, Op, Resources, VERSION};

/// Indicates which part of a program or render request could not be accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Missing or unsupported version byte.
    Version,
    /// Unknown opcode or incomplete operands.
    Instruction(DecodeError),
    /// The program exceeds an instruction, bus, or per-object port limit.
    Capacity,
    /// An input or output tap refers to a bus with no preceding producer.
    Bus,
    /// An object is absent or called more than once per block.
    Object,
    /// The declared signal arity differs from the object's port layout.
    Ports,
    /// Too few signal buffers were supplied, or a buffer has the wrong length.
    Buffers,
    /// An input event has an invalid destination, frame offset, or order.
    Event,
}

/// A block schedule that can be prepared while another program plays.
///
/// The schedule stores up to `OPS` decoded instructions inline. Each
/// [`Op::Call`] borrows its list of input bus numbers from the bytecode,
/// so keep those bytes alive for the life of the program. `PORTS` bounds
/// the number of signal inputs and outputs per call independently. It
/// sizes the two temporary tables of slice references used during a call.
#[derive(Debug)]
pub struct Program<'code, const OPS: usize, const PORTS: usize = 8> {
    ops: Vec<Op<'code>, OPS>,
    buses: usize,
    taps: &'code [u8],
}

// Both the streaming check and an already loaded program can report
// the same table sizes. Only native calls require state or port tables.
fn observe(report: &mut Resources, op: Op<'_>) {
    report.operations = report.operations.saturating_add(1);
    if let Op::Call {
        object,
        inputs,
        outputs,
    } = op
    {
        // A replacement may omit a voice while keeping its slot.
        // The highest index, rather than the call count, sets the extent.
        report.objects = report.objects.max(usize::from(object).saturating_add(1));
        report.calls = report.calls.saturating_add(1);
        report.max_inputs = report.max_inputs.max(inputs.len());
        report.max_outputs = report.max_outputs.max(usize::from(outputs));
    }
}

/// Check a v1 program without storing an instruction table.
///
/// A host can compare these counts with its available storage before
/// preparing a [`Program`]. A successful check proves the wiring fits the
/// wire format. Only binding can check the actual native implementations.
///
/// # Errors
/// Rejects malformed instructions, duplicate calls, missing producers,
/// out-of-range taps, and more than 256 signal results.
pub fn verify(code: &[u8], taps: &[u8]) -> Result<Resources, Error> {
    let mut report = Resources::default();
    report.values = scan(code, taps, usize::from(u8::MAX), |op| {
        observe(&mut report, op);
        Ok(())
    })?;
    report.taps = taps.len();
    Ok(report)
}

impl<'code, const OPS: usize, const PORTS: usize> Program<'code, OPS, PORTS> {
    /// Decode the wire format and validate its routing and resource bounds.
    ///
    /// This pass needs only the instructions. [`Self::bind`] checks the
    /// actual processors later, once the application has constructed them.
    ///
    /// # Errors
    /// Returns an error for invalid bytecode or exceeded capacities. Wire
    /// indices address up to 256 objects and 256 signal buses.
    pub fn decode(code: &'code [u8]) -> Result<Self, Error> {
        Self::load(code, &[])
    }

    /// Verify the schedule and its observable outputs in one pass.
    ///
    /// Taps are supplied separately from the v1 instruction bytes. A mono
    /// voice can feed both stereo outputs with `&[0, 0]`. The VM retains
    /// the order, borrows the list, and keeps every bus available.
    ///
    /// # Errors
    /// Returns [`verify`] errors or [`Error::Capacity`] if the instruction
    /// or per-call signal port tables would overflow.
    pub fn load(code: &'code [u8], taps: &'code [u8]) -> Result<Self, Error> {
        let mut ops = Vec::new();
        let buses = scan(code, taps, PORTS, |op| {
            ops.push(op).map_err(|_| Error::Capacity)
        })?;
        Ok(Self { ops, buses, taps })
    }

    /// Inspect the decoded instructions without parsing the bytes again.
    /// Computing this on demand keeps the report out of every resident
    /// program. Use [`Self::buses`] for a constant-time buffer count.
    #[must_use]
    pub fn resources(&self) -> Resources {
        let mut report = Resources {
            values: self.buses,
            taps: self.taps.len(),
            ..Resources::default()
        };
        for &op in &self.ops {
            observe(&mut report, op);
        }
        report
    }

    /// Selected buses in host order. Empty for [`Self::decode`].
    #[must_use]
    pub const fn taps(&self) -> &[u8] {
        self.taps
    }
}

// One bit per wire index covers either the object table or the bus table.
// Keep the 32 bytes temporary so resident patches need no extra storage.
#[derive(Clone, Copy, Default)]
struct Indices([u32; 8]);

impl Indices {
    // The high three bits select a word, the low five its bit.
    fn position(id: u8) -> (usize, u32) {
        (usize::from(id >> 5), 1_u32 << (id & 31))
    }

    fn insert(&mut self, id: u8) -> bool {
        let (word, bit) = Self::position(id);
        let fresh = self.0[word] & bit == 0;
        self.0[word] |= bit;
        fresh
    }

    fn contains(&self, id: u8) -> bool {
        let (word, bit) = Self::position(id);
        self.0[word] & bit != 0
    }

    fn remove(&mut self, id: u8) {
        let (word, bit) = Self::position(id);
        self.0[word] &= !bit;
    }

    fn is_empty(&self) -> bool {
        self.0 == [0; 8]
    }

    fn calls(ops: &[Op<'_>]) -> Self {
        let mut calls = Self::default();
        for op in ops {
            if let Op::Call { object, .. } = op {
                calls.insert(*object);
            }
        }
        calls
    }
}

// Both inspection and loading check the same prefix before accepting an
// instruction. The private sink can fill an inline table or count the
// operation. A partial table can never escape a failed load.
fn scan<'code>(
    code: &'code [u8],
    taps: &[u8],
    ports: usize,
    mut accept: impl FnMut(Op<'code>) -> Result<(), Error>,
) -> Result<usize, Error> {
    let Some((&VERSION, mut code)) = code.split_first() else {
        return Err(Error::Version);
    };

    // Before the first instruction no bus is readable and no object has run.
    let mut buses = 0_usize;
    let mut called = Indices::default();

    while !code.is_empty() {
        let (op, next) = Op::decode(code).map_err(Error::Instruction)?;
        code = next;

        // Keep buses fixed at B[i] through all the input checks. Even
        // a call with several outlets cannot read one of its own results.
        let produced = match op {
            Op::Call {
                object,
                inputs,
                outputs,
            } => {
                // Two consumers may share a bus, but a second call would
                // advance the voice's state twice.
                if !called.insert(object) {
                    return Err(Error::Object);
                }

                // The renderer gathers one slice per signal port into
                // two fixed-size tables. Check each side separately.
                let outputs = usize::from(outputs);
                if inputs.len() > ports || outputs > ports {
                    return Err(Error::Capacity);
                }

                if inputs.iter().any(|&bus| usize::from(bus) >= buses) {
                    return Err(Error::Bus);
                }

                outputs
            }
            Op::Gain { input, .. } => {
                if usize::from(input) >= buses {
                    return Err(Error::Bus);
                }
                1
            }
            Op::Mix { left, right } => {
                // Both sources are in the prefix exactly when the
                // larger index is. They may name the same bus.
                if usize::from(left.max(right)) >= buses {
                    return Err(Error::Bus);
                }
                1
            }
        };

        // B[i + 1] is a count. The last addressable bus is 255,
        // so a program that ends with 256 buses still fits.
        buses = buses.saturating_add(produced);
        if buses > 256 {
            return Err(Error::Capacity);
        }
        accept(op)?;
    }

    // Taps observe the final prefix. They neither produce a value nor
    // advance a processor, even if several select the same signal.
    if taps.iter().any(|&tap| usize::from(tap) >= buses) {
        return Err(Error::Bus);
    }
    Ok(buses)
}

impl<'code, const OPS: usize, const PORTS: usize> Program<'code, OPS, PORTS> {
    /// Number of mono block buffers required by this program.
    ///
    /// For `F` frames per block and sample type `S`, the sample storage
    /// alone takes `buses() * F * size_of::<S>()` bytes. A two-bus,
    /// 256-frame patch needs 2,048 bytes for either `f32` or `I24`. The
    /// latter stores each 24-bit sample in a 32-bit word.
    #[must_use]
    pub fn buses(&self) -> usize {
        self.buses
    }

    /// Bind application-owned processor instances to the program's object indices.
    ///
    /// Extra instances may stay in the table for a later [`Patch::replace`].
    /// A call always selects its instance by object index, even if the
    /// compiler changed the order of the instructions to satisfy a dependency.
    ///
    /// # Errors
    /// Returns [`Error::Object`] for missing instances and [`Error::Ports`] for
    /// signal layouts that disagree with the bytecode.
    pub fn bind<'run, 'node, M, S>(
        &'run self,
        objects: &'run mut [&'node mut dyn Process<M, S>],
    ) -> Result<Patch<'run, 'node, M, S, PORTS>, Error> {
        self.bind_nodes(objects)
    }

    /// Bind nodes while retaining their concrete type or trait-object bounds.
    /// For example, a table of `dyn Process<M, S> + Send` produces a `Send`
    /// patch that can be handed to an audio task.
    ///
    /// # Errors
    /// Returns the same object and port errors as [`Self::bind`].
    pub fn bind_nodes<'run, 'node, M, S, P: Process<M, S> + ?Sized>(
        &'run self,
        objects: &'run mut [&'node mut P],
    ) -> Result<Patch<'run, 'node, M, S, PORTS, P>, Error> {
        self.check_objects(objects)?;
        Ok(Patch {
            ops: &self.ops,
            buses: self.buses(),
            taps: self.taps,
            objects,
            format: PhantomData,
        })
    }

    fn check_objects<M, S, P: Process<M, S> + ?Sized>(
        &self,
        objects: &[&mut P],
    ) -> Result<(), Error> {
        for op in &self.ops {
            if let Op::Call {
                object,
                inputs,
                outputs,
            } = op
            {
                let node = objects.get(usize::from(*object)).ok_or(Error::Object)?;

                // Bus indices count only signals. For [Message, Signal],
                // the sole input buffer feeds local inlet 1. An event
                // addressed to inlet 0 needs no place in that table.
                let signals = |ports: &[Port]| ports.iter().filter(|&&p| p == Port::Signal).count();
                if inputs.len() != signals(node.inlets())
                    || usize::from(*outputs) != signals(node.outlets())
                {
                    return Err(Error::Ports);
                }
            }
        }
        Ok(())
    }
}

/// A decoded schedule bound to the stateful objects it will render.
///
/// The patch borrows both the instructions and the object table. Pass in
/// fresh or reused audio buffers and event lists for each block. A voice
/// can sustain a note across blocks even if the buffers change every time.
pub struct Patch<'run, 'node, M, S, const PORTS: usize, P: ?Sized = dyn Process<M, S> + 'node> {
    ops: &'run [Op<'run>],
    buses: usize,
    taps: &'run [u8],
    objects: &'run mut [&'node mut P],
    // Messages and samples are borrowed only during render.
    format: PhantomData<fn(M, S)>,
}

impl<M, S, const PORTS: usize, P: ?Sized> fmt::Debug for Patch<'_, '_, M, S, PORTS, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Patch")
            .field("instructions", &self.ops.len())
            .field("buses", &self.buses)
            .finish_non_exhaustive()
    }
}

impl<'run, M, S, const PORTS: usize, P: Process<M, S> + ?Sized> Patch<'run, '_, M, S, PORTS, P> {
    /// Output selections belonging to the active schedule.
    #[must_use]
    pub const fn taps(&self) -> &[u8] {
        self.taps
    }

    /// Switch schedules between blocks, retaining every object's state.
    ///
    /// Object indices still refer to the same instances. An omitted voice
    /// receives no processing calls while disconnected. Bus numbers, however,
    /// belong to the new schedule. [`Self::taps`] changes with it.
    /// Use [`Self::replace_with`] to reset a voice on removal instead of
    /// resuming its old note when the voice returns.
    ///
    /// # Errors
    /// If the program needs more than `available_buses` or the object layouts
    /// are incompatible, the current schedule remains active.
    pub fn replace<const OPS: usize>(
        &mut self,
        program: &'run Program<'_, OPS, PORTS>,
        available_buses: usize,
    ) -> Result<(), Error> {
        // Validate the entire candidate before changing any active field.
        // Failure preserves the old tap order as well as its producers.
        if program.buses() > available_buses {
            return Err(Error::Buffers);
        }
        program.check_objects(self.objects)?;

        self.ops = &program.ops;
        self.buses = program.buses();
        self.taps = program.taps;
        Ok(())
    }

    /// Switch schedules, then visit each processor that just stopped running.
    ///
    /// The host can call [`Process::try_reset`] through [`Program::bind`].
    /// Handle `false` explicitly. The new program is already active, so
    /// an unsupported reset leaves that processor parked until the host
    /// reconciles its state. [`Program::bind_nodes`] also permits custom
    /// cleanup on the concrete processor type.
    ///
    /// Moving a call to another position preserves its state. An object
    /// already disconnected stays untouched. On the audio thread the
    /// callback must be bounded, nonblocking, and allocation-free.
    ///
    /// # Errors
    /// [`Self::replace`] rejects an incompatible edit before the first
    /// callback, leaving the old schedule and all its processors intact.
    pub fn replace_with<const OPS: usize>(
        &mut self,
        program: &'run Program<'_, OPS, PORTS>,
        available_buses: usize,
        mut retire: impl FnMut(u8, &mut P),
    ) -> Result<(), Error> {
        let old = self.ops;
        self.replace(program, available_buses)?;

        // The difference of the two call sets is exactly the set of
        // removed processors. Scanning the old instructions preserves
        // call order, and verification rules out a second visit.
        let active = Indices::calls(self.ops);
        for op in old {
            if let Op::Call { object, .. } = *op
                && !active.contains(object)
            {
                retire(object, self.objects[usize::from(object)]);
            }
        }
        Ok(())
    }

    /// Route a pending batch table to the current schedule before rendering.
    ///
    /// A note-off may still target a disconnected voice. Return each
    /// nonempty inactive batch to the host in slot order and replace that
    /// slice with an empty one. Retain or reconcile releases for parked
    /// voices, or reset the voice on removal with [`Self::replace_with`].
    /// A batch for an active processor keeps its exact order and offsets.
    /// [`Self::render`] still checks those events before running any node.
    ///
    /// # Errors
    /// If the table exceeds the bound objects or the 256 addressable slots,
    /// return [`Error::Event`] without changing any slice or calling `inactive`.
    pub fn route_events<'events>(
        &self,
        events: &mut [&'events [Event<M>]],
        mut inactive: impl FnMut(u8, &'events [Event<M>]),
    ) -> Result<(), Error> {
        if events.len() > self.objects.len() || events.len() > 256 {
            return Err(Error::Event);
        }

        // Only CALL reads events. Keep empty slots in place so later
        // batches still index the same processors after a sparse edit.
        let active = Indices::calls(self.ops);
        for (id, batch) in (0..=u8::MAX).zip(events) {
            if !batch.is_empty() && !active.contains(id) {
                inactive(id, core::mem::take(batch));
            }
        }
        Ok(())
    }

    /// Render one block into caller-owned mono buses. The host chooses
    /// which bus to send to each physical output.
    ///
    /// [Bus format](Dsp::bus_format) determines how much headroom flows
    /// between instructions. Float buses carry over-range samples until
    /// the last reader finishes. The VM then clips the [taps](Self::taps)
    /// to `[-1, 1]`. Without taps it clips all arithmetic buses and leaves
    /// native outlets alone. Q23 arithmetic keeps eight extra integer bits
    /// even when a native inlet or host buffer sees clipped 24-bit PCM.
    ///
    /// `events[i]` belongs to object `i`. Omitted trailing lists are empty.
    /// Each list is in frame order. At offset `t`, the processor applies
    /// all messages for `t` in slice order before producing sample `t`.
    /// For example, a note at offset 2 leaves frames 0 and 1 untouched by
    /// that note. An event at offset `FRAMES` in a nonempty block belongs
    /// at offset 0 of the next block.
    ///
    /// Each processor runs for the whole block before the next one runs.
    /// The `emit` sink receives the object's index and its unmodified local
    /// outlet event. Emissions from different objects therefore need not
    /// arrive in frame order. The host routes these messages and returns
    /// the original event if it cannot accept it. Bound both the input
    /// event count and the work in the sink to fit the audio deadline.
    ///
    /// # Errors
    /// Invalid events, events addressed to inactive objects, and insufficient
    /// buffers are rejected before processing any object or writing any output.
    pub fn render<const FRAMES: usize>(
        &mut self,
        dsp: &mut impl Dsp<S>,
        buffers: &mut [[S; FRAMES]],
        events: &[&[Event<M>]],
        emit: impl FnMut(u8, Event<M>) -> Result<(), Event<M>>,
    ) -> Result<(), Error> {
        if buffers.len() < self.buses {
            return Err(Error::Buffers);
        }
        self.render_buffers(dsp, buffers, FRAMES, events, emit)
    }

    /// Render one block into borrowed mono slices of a runtime-selected length.
    ///
    /// Each of the first [`Program::buses`] buffers must contain exactly
    /// `frames` samples. Additional buffers are ignored. This permits hosts
    /// with varying callback sizes to reuse a decoded program and its objects
    /// without allocating or fixing a block size at compile time.
    ///
    /// Buses, events, and their sink behave as in [`Self::render`]. A
    /// zero-frame block delivers events at offset zero without advancing audio.
    /// The explicit frame count also supports programs with no signal buses.
    ///
    /// # Errors
    /// Missing buffers, mismatched buffer lengths, and invalid events are
    /// rejected before processing any object or writing any output.
    pub fn render_slices(
        &mut self,
        dsp: &mut impl Dsp<S>,
        buffers: &mut [&mut [S]],
        frames: usize,
        events: &[&[Event<M>]],
        emit: impl FnMut(u8, Event<M>) -> Result<(), Event<M>>,
    ) -> Result<(), Error> {
        // Arrays carry their length in the type. For borrowed slices,
        // prove that every bus in use covers the same time interval.
        if buffers.len() < self.buses || buffers[..self.buses].iter().any(|bus| bus.len() != frames)
        {
            return Err(Error::Buffers);
        }
        self.render_buffers(dsp, buffers, frames, events, emit)
    }

    fn render_buffers<B: AsRef<[S]> + AsMut<[S]>, D: Dsp<S>>(
        &mut self,
        dsp: &mut D,
        buffers: &mut [B],
        frames: usize,
        events: &[&[Event<M>]],
        mut emit: impl FnMut(u8, Event<M>) -> Result<(), Event<M>>,
    ) -> Result<(), Error> {
        // Discover a bad message for the last object before the first
        // object advances its phase or writes into a caller's buffer.
        self.check_events(frames, events)?;

        // Replay the decoder's count B[i] as used. A Q23 result has a
        // reserved plane but can wait until its first PCM reader. Wide
        // counts that are still needed are cached between calls.
        let mut used = 0;
        let mut store = arithmetic::Store::new();
        let format = D::bus_format();
        let q23 = matches!(format, BusFormat::Q23 { .. });
        let mut deferred = arithmetic::Deferred::new(self.ops, &mut store, frames, format);
        for (at, &op) in self.ops.iter().enumerate() {
            let Op::Call {
                object,
                inputs,
                outputs,
            } = op
            else {
                if q23 {
                    deferred.push(used);
                } else {
                    // Float planes already carry the full amplitude.
                    // Custom kernels can observe their invocation order.
                    arithmetic::block(dsp, op, buffers, used, &deferred.format);
                }
                used = used.saturating_add(1);
                continue;
            };
            if q23 {
                deferred.before_call(dsp, &self.ops[..at], used, buffers, inputs);
            }
            let (ready, free) = buffers.split_at_mut(used);
            // Gather references in signal inlet order. Reading one
            // bus twice costs one more reference, regardless of the
            // block length. Decode already checked both PORTS limits.
            let inputs: Vec<_, PORTS> = inputs
                .iter()
                .map(|&bus| ready[usize::from(bus)].as_ref())
                .collect();

            // Each outlet gets a different writable bus. Processors
            // overwrite their whole block, so old samples in these
            // buffers need no clearing pass.
            let count = usize::from(outputs);
            let mut outputs: Vec<_, PORTS> = free[..count].iter_mut().map(AsMut::as_mut).collect();

            // Signal ports use the compact slice tables above.
            // Events keep their local port numbers in both directions.
            // Add the object index at the boundary with the host.
            let index = usize::from(object);
            self.objects[index].process(&mut ProcessContext {
                frames,
                inputs: &inputs,
                outputs: &mut outputs,
                events: events.get(index).copied().unwrap_or_default(),
                emit: &mut |event| emit(object, event),
            });
            used = used.saturating_add(count);
        }

        if q23 {
            deferred.finish(dsp, self.ops, used, buffers);
        }

        // A tapped intermediate can still feed another operation. Wait
        // until every reader has seen the full floating-point amplitude.
        if let BusFormat::Float { read, write } = deferred.format {
            let clip = |bus: &mut B| {
                for sample in bus.as_mut() {
                    *sample = write(read(sample).clamp(-1.0, 1.0));
                }
            };
            if self.taps.is_empty() {
                // With decode the host chooses its own outputs. Preserve
                // the old public views of arithmetic results and leave
                // native planes raw for hosts inspecting a hot voice.
                let mut bus = 0_usize;
                for op in self.ops {
                    if let Op::Call { outputs, .. } = op {
                        bus = bus.saturating_add(usize::from(*outputs));
                    } else {
                        clip(&mut buffers[bus]);
                        bus = bus.saturating_add(1);
                    }
                }
            } else {
                for &tap in self.taps {
                    clip(&mut buffers[usize::from(tap)]);
                }
            }
        }
        Ok(())
    }

    fn check_events(&self, frames: usize, events: &[&[Event<M>]]) -> Result<(), Error> {
        if events.is_empty() {
            return Ok(());
        }
        if events.len() > self.objects.len() {
            return Err(Error::Event);
        }
        // Count nonempty batches still awaiting a matching call. Each
        // object occurs at most once, so one counter suffices even when
        // the program runs the objects in a different order.
        let mut addressed = events.iter().filter(|batch| !batch.is_empty()).count();
        for op in self.ops {
            if addressed == 0 {
                return Ok(());
            }
            let Op::Call { object, .. } = op else {
                continue;
            };
            let index = usize::from(*object);
            let Some(&batch) = events.get(index).filter(|batch| !batch.is_empty()) else {
                continue;
            };

            // Offsets run from 0 through frames - 1. A zero-frame call
            // still accepts control changes at 0. Equal offsets preserve
            // slice order, and even signal inlets can receive messages.
            let mut previous = 0;
            let ports = self.objects[index].inlets().len();
            for event in batch {
                if event.frame < previous || event.frame >= frames.max(1) || event.port >= ports {
                    return Err(Error::Event);
                }
                previous = event.frame;
            }
            addressed = addressed.saturating_sub(1);
        }

        // A live edit may have disconnected an object that still has queued notes.
        if addressed == 0 {
            Ok(())
        } else {
            Err(Error::Event)
        }
    }
}

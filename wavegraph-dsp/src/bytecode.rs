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
//! | `2, 0, 64` | Apply gain 64 to bus 0 | Bus 1 gets `x[t] * 64 / 128`, [rounded and clipped for the sample format](crate::dsp). |
//!
//! Decode `bytecode` once with [`Program::decode`]. Create a [`Process`]
//! for each entry in `nodes` and pass the instances to [`Program::bind`] in
//! that order. Allocate [`Program::buses`] mono buffers. On each call to
//! [`Patch::render`], pass any new events for object 0 and read the left
//! and right signals from the two buses. The [crate example](crate)
//! supplies a subtractive voice as the source.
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
//! The decoder checks this rule once. The renderer then splits the buffer
//! table at the same count for each instruction. The prefix can be shared
//! freely, even by both inputs of a mix. Only the suffix can be written.
//! A feedback loop that needs an earlier sample must keep that history
//! inside a processor because the bus table starts over every block.
//!
//! [wire instructions]: https://docs.rs/wavegraph-core/latest/wavegraph_core/bytecode/
//! [`wavegraph-compiler`]: https://docs.rs/wavegraph-compiler/
//! [`compile`]: https://docs.rs/wavegraph-compiler/latest/wavegraph_compiler/fn.compile.html
//! [`CompiledPatch`]: https://docs.rs/wavegraph-compiler/latest/wavegraph_compiler/struct.CompiledPatch.html

use crate::{Event, Port, Process, ProcessContext, dsp::Dsp};
use core::{fmt, marker::PhantomData};
use heapless::Vec;

pub use wavegraph_core::bytecode::{DecodeError, Op, VERSION};

/// Indicates which part of a program or render request could not be accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Missing or unsupported version byte.
    Version,
    /// Unknown opcode or incomplete operands.
    Instruction(DecodeError),
    /// The program exceeds an instruction, bus, or per-object port limit.
    Capacity,
    /// A source refers to a bus which has not yet been produced.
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
        let Some((&VERSION, mut code)) = code.split_first() else {
            return Err(Error::Version);
        };

        // Before the first instruction no bus is readable. Object indices
        // are bytes, so one flag per possible index covers every call.
        let mut ops = Vec::new();
        let mut buses: usize = 0;
        let mut called = [false; 256];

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
                    // Run each instance at most once per block. Calling a
                    // voice again to feed a second listener would advance
                    // its phase twice. Both listeners can read its bus.
                    if core::mem::replace(&mut called[usize::from(object)], true) {
                        return Err(Error::Object);
                    }

                    // The renderer gathers one slice per signal port into
                    // two fixed-size tables. Check each side separately.
                    let outputs = usize::from(outputs);
                    if inputs.len() > PORTS || outputs > PORTS {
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
            ops.push(op).map_err(|_| Error::Capacity)?;
        }
        Ok(Self { ops, buses })
    }

    /// Number of mono block buffers required by this program.
    ///
    /// For `F` frames per block and sample type `S`, the sample storage
    /// alone takes `buses() * F * size_of::<S>()` bytes. A two-bus,
    /// 256-frame patch needs 2,048 bytes for either `f32` or `I24`. The
    /// latter stores each [24-bit sample](crate::dsp) in a 32-bit word.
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
            buses: self.buses,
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
    /// Switch schedules between blocks, retaining every object's state.
    ///
    /// Object indices still refer to the same instances. An omitted voice
    /// receives no processing calls while disconnected. Bus numbers, however,
    /// belong to the new schedule. Update the host's output selection too.
    ///
    /// # Rerouting a held note
    ///
    /// Slow the sample clock to 1,760 Hz so one cycle of A4 (440 Hz) takes
    /// exactly four frames. A rising saw visits phases 0, 1/4, 1/2, and
    /// 3/4. Render three frames, then insert a gain stage. The next sample
    /// tells us whether the edit preserved the oscillator's phase.
    ///
    /// The voice takes the top 16 bits of phase and centers the ramp
    /// on zero. At these quarter turns, phase `p` gives `65536 * p - 32768`.
    /// With the default open filter and gate, velocity 8 cancels the voice's
    /// scaling (`256 * 8 / 2048 = 1`), so we can read the ramp directly in
    /// PCM counts.
    ///
    /// ```rust
    /// use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
    /// use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform};
    /// use wavegraph_core::sample::I24;
    ///
    /// // Both schedules call voice 0. Only the second writes bus 1.
    /// let dry = Program::<1>::decode(&[1, 1, 0, 0, 1])?;
    /// let half = Program::<2>::decode(&[1, 1, 0, 0, 1, 2, 0, 64])?;
    /// let tuning = Tuning::new(1760, 1).unwrap();
    /// let mut synth = SubtractiveVoice::new(&tuning);
    /// let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut synth];
    /// let mut patch = dry.bind(&mut objects)?;
    /// let mut buses = [[I24::SILENCE; 3]; 2];
    ///
    /// // The first three samples land at phases 0, 1/4, and 1/2.
    /// let notes = [
    ///     Message::Waveform(Waveform::Sawtooth),
    ///     Message::NoteOn { note: 69, velocity: 8 },
    /// ].map(|message| Event { frame: 0, port: 0, message });
    /// patch.render(&mut Software, &mut buses, &[&notes], |_, e| Err(e))?;
    /// assert_eq!(buses[0].map(I24::inner), [-32768, -16384, 0]);
    ///
    /// // At phase 3/4 the ramp reaches +16384 counts before wrapping.
    /// // Bus 1 starts at half that value. No second note was sent.
    /// patch.replace(&half, buses.len())?;
    /// patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
    /// assert_eq!(buses[0].map(I24::inner), [16384, -32768, -16384]);
    /// assert_eq!(buses[1].map(I24::inner), [8192, -16384, -8192]);
    /// # Ok::<(), wavegraph_dsp::bytecode::Error>(())
    /// ```
    ///
    /// # Errors
    /// If the program needs more than `available_buses` or the object layouts
    /// are incompatible, the current schedule remains active.
    pub fn replace<const OPS: usize>(
        &mut self,
        program: &'run Program<'_, OPS, PORTS>,
        available_buses: usize,
    ) -> Result<(), Error> {
        // Check both resources against the proposed schedule before
        // changing either field. A rejected edit leaves the old bus count
        // paired with the instructions that proved it sufficient.
        if program.buses > available_buses {
            return Err(Error::Buffers);
        }
        program.check_objects(self.objects)?;

        self.ops = &program.ops;
        self.buses = program.buses;
        Ok(())
    }

    /// Render one block into caller-owned mono buses. The host chooses
    /// which bus to send to each physical output.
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
    /// Events and their sink have the same semantics as [`Self::render`]. A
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

    fn render_buffers<B: AsRef<[S]> + AsMut<[S]>>(
        &mut self,
        dsp: &mut impl Dsp<S>,
        buffers: &mut [B],
        frames: usize,
        events: &[&[Event<M>]],
        mut emit: impl FnMut(u8, Event<M>) -> Result<(), Event<M>>,
    ) -> Result<(), Error> {
        // Discover a bad message for the last object before the first
        // object advances its phase or writes into a caller's buffer.
        self.check_events(frames, events)?;

        // Replay the decoder's count B[i] as used. All inputs are in
        // ready, and free has room for this and every later result.
        let mut used = 0;
        for op in self.ops {
            let (ready, free) = buffers.split_at_mut(used);
            let produced = match *op {
                Op::Call {
                    object,
                    inputs,
                    outputs,
                } => {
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
                    let mut outputs: Vec<_, PORTS> =
                        free[..count].iter_mut().map(AsMut::as_mut).collect();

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
                    count
                }
                Op::Gain { input, level } => {
                    dsp.gain(ready[usize::from(input)].as_ref(), level, free[0].as_mut());
                    1
                }
                Op::Mix { left, right } => {
                    dsp.mix(
                        ready[usize::from(left)].as_ref(),
                        ready[usize::from(right)].as_ref(),
                        free[0].as_mut(),
                    );
                    1
                }
            };

            // Only completed outputs join the readable prefix.
            used = used.saturating_add(produced);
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

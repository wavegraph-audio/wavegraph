//! Keep Q23 sums wide without replaying the graph after each CALL.
//! Bind each result to its original plane immediately. Wait to compute
//! the samples until a processor needs them or the host gets the block.
//! A meter gets PCM, while a later MIX can reuse the retained wide sum.
//!
//! A wide count is live while a pending GAIN or MIX reads it. Keep the
//! resident counts until their last use. If all live counts fit, each
//! instruction runs once. Recover missing counts from native outputs.

use super::{BusFormat, Dsp, Indices, Op};
use heapless::Vec;

#[cfg(kani)]
mod proofs;

/// Planes retained across native calls. Four cover two stereo pairs,
/// such as the dry signal of a stereo insert beside a stereo sum.
const PLANES: usize = 4;

/// Hosted audio uses 128-frame blocks. Longer blocks get as many whole
/// planes as fit. On bare metal, leave the cache off the stack while a
/// native processor is running. Both paths compute exactly the same
/// counts for every accepted frame count.
#[cfg(not(target_os = "none"))]
const WORDS: usize = PLANES * 128;
#[cfg(target_os = "none")]
const WORDS: usize = 0;

#[cfg(not(target_os = "none"))]
const BUSES: usize = 256;
#[cfg(target_os = "none")]
const BUSES: usize = 0;

/// A plane needs one word for every frame. Leave a partial plane unused
/// and use no cache for empty blocks or blocks larger than the store.
fn plane_count(frames: usize) -> usize {
    WORDS.checked_div(frames).unwrap_or(0).min(PLANES)
}

/// Stack storage for one render call.
pub(super) struct Store {
    words: [i32; WORDS],
    readers: [u8; BUSES],
}

impl Store {
    pub(super) fn new() -> Self {
        Self {
            words: [0; WORDS],
            readers: [0; BUSES],
        }
    }
}

/// Distinguish an exact arithmetic result from a native PCM plane once
/// per wire. An inlet and a tap can still observe the PCM projection.
#[derive(Clone, Copy)]
enum Source {
    Native(u8),
    Wide(u8),
}

#[derive(Clone, Copy)]
enum Step {
    Gain(Source, u8),
    Mix(Source, Source),
}

/// Which wide counts survive the current batch, and where.
struct Cache<'a> {
    /// One group of `planes` signed counts per frame.
    words: &'a mut [i32],
    /// Per bus, the number of instructions not yet run that read it.
    /// Each has its own higher destination, so a `u8` cannot overflow.
    readers: &'a mut [u8],
    held: [Option<u8>; PLANES],
    planes: usize,
}

impl Cache<'_> {
    fn holds(&self, bus: u8) -> bool {
        self.held.contains(&Some(bus))
    }

    /// A newly computed instruction no longer keeps its sources live.
    fn release(&mut self, [left, right]: [u8; 2]) {
        if self.planes == 0 {
            return;
        }
        let mut release = |bus: u8| {
            let count = &mut self.readers[usize::from(bus)];
            *count = count.saturating_sub(1);
        };
        release(left);
        if right != left {
            release(right);
        }
    }

    /// The backwards walk visits each selected producer once. Every
    /// consumer has a higher destination, so all its readers in this
    /// batch have already been released. Any left need the wide count.
    fn consider(&self, bus: u8, candidates: &mut Vec<u8, PLANES>) {
        if candidates.len() < self.planes && self.readers[usize::from(bus)] != 0 {
            // The first candidates have the highest bus IDs. No more
            // than one per plane can be retained.
            candidates.push(bus).expect("bounded by plane count");
        }
    }

    /// Keep a resident value until its last arithmetic reader. A short
    /// dry path can then share a batch with a long running sum without
    /// evicting it. Only newly assigned planes need sample writes.
    fn retain(&mut self, candidates: &[u8]) -> Vec<(u8, u8), PLANES> {
        // Cached producers never enter the backwards walk. Hence the
        // candidates are distinct from one another and from held buses.
        let mut next = candidates.iter().copied();
        let mut fresh = Vec::new();
        for (index, slot) in self.held[..self.planes].iter_mut().enumerate() {
            if slot.is_some_and(|bus| self.readers[usize::from(bus)] > 0) {
                continue;
            }
            *slot = next.next();
            if let Some(bus) = *slot {
                let plane = u8::try_from(index).expect("four planes");
                fresh.push((plane, bus)).expect("one write per free slot");
            }
        }
        fresh
    }
}

/// Each result has one producer. `pending` tracks the planes still
/// unwritten, while `arithmetic` also remembers those projected to PCM.
pub(super) struct Deferred<'a, S> {
    pub(super) format: BusFormat<S>,
    arithmetic: Indices,
    pending: Indices,
    cache: Cache<'a>,
}

impl<'a, S> Deferred<'a, S> {
    pub(super) fn new(
        ops: &[Op<'_>],
        store: &'a mut Store,
        frames: usize,
        format: BusFormat<S>,
    ) -> Self {
        let planes = match format {
            BusFormat::Q23 { .. } => plane_count(frames),
            _ => 0,
        };
        let cache = Cache {
            words: &mut store.words,
            readers: &mut store.readers,
            held: [None; PLANES],
            planes,
        };
        if planes > 0 {
            for op in ops {
                let inputs = match *op {
                    Op::Call { .. } => continue,
                    Op::Gain { input, .. } => [input, input],
                    Op::Mix { left, right } => [left, right],
                };
                let mut count = |bus: u8| {
                    let count = &mut cache.readers[usize::from(bus)];
                    *count = count.saturating_add(1);
                };
                count(inputs[0]);
                if inputs[1] != inputs[0] {
                    count(inputs[1]);
                }
            }
        }
        Self {
            format,
            arithmetic: Indices::default(),
            pending: Indices::default(),
            cache,
        }
    }

    pub(super) fn push(&mut self, bus: usize) {
        let bus = u8::try_from(bus).expect("verified bus");
        self.arithmetic.insert(bus);
        self.pending.insert(bus);
    }

    /// An inlet may read a plane twice or share it with another call.
    /// Once written, its projection is valid for the rest of the block.
    pub(super) fn before_call<B: AsRef<[S]> + AsMut<[S]>, D: Dsp<S>>(
        &mut self,
        dsp: &mut D,
        prefix: &[Op<'_>],
        buses: usize,
        buffers: &mut [B],
        inputs: &[u8],
    ) {
        let mut wanted = Indices::default();
        for &id in inputs {
            if self.pending.contains(id) {
                wanted.insert(id);
            }
        }
        if !wanted.is_empty() {
            self.flush(dsp, prefix, buses, buffers, wanted);
        }
    }

    /// The host may inspect even unconnected planes after rendering.
    pub(super) fn finish<B: AsRef<[S]> + AsMut<[S]>, D: Dsp<S>>(
        &mut self,
        dsp: &mut D,
        ops: &[Op<'_>],
        buses: usize,
        buffers: &mut [B],
    ) {
        if !self.pending.is_empty() {
            self.flush(dsp, ops, buses, buffers, self.pending);
        }
    }

    /// Resolve dependencies backwards, then evaluate the selected wires
    /// forwards. All instructions use smaller source indices, so a single
    /// backwards walk suffices. Stop as soon as the oldest producer is
    /// found, even if the prefix contains many unrelated channel strips.
    #[inline(never)]
    fn flush<B: AsRef<[S]> + AsMut<[S]>, D: Dsp<S>>(
        &mut self,
        dsp: &mut D,
        prefix: &[Op<'_>],
        buses: usize,
        buffers: &mut [B],
        mut wanted: Indices,
    ) {
        let mut plan = Plan::default();
        let mut candidates = Vec::new();
        let mut chained = false;
        let mut bus = buses;
        for (at, op) in prefix.iter().enumerate().rev() {
            let inputs = match *op {
                Op::Call { outputs, .. } => {
                    bus = bus.saturating_sub(usize::from(outputs));
                    continue;
                }
                Op::Gain { input, .. } => [input, input],
                Op::Mix { left, right } => [left, right],
            };
            bus = bus.saturating_sub(1);
            let dst = u8::try_from(bus).expect("verified bus");
            if !wanted.contains(dst) {
                continue;
            }
            wanted.remove(dst);
            plan.selected.insert(dst);
            self.cache.consider(dst, &mut candidates);
            if self.pending.contains(dst) {
                self.pending.remove(dst);
                plan.publish.insert(dst);
                self.cache.release(inputs);
            }

            // In a metered mixer the predecessor of each running sum is
            // still cached, so the walk ends at the current strip.
            for id in inputs {
                if self.arithmetic.contains(id) {
                    chained = true;
                    if !self.cache.holds(id) {
                        wanted.insert(id);
                    }
                }
            }

            if wanted.is_empty() {
                plan.first = bus;
                plan.ops = &prefix[at..];
                break;
            }
        }

        plan.load = self.cache.held;
        plan.store = self.cache.retain(&candidates);

        // Terminal trims and sums on PCM sources use the original block
        // kernels. A live result needs its full count even on the first
        // observation, before any later arithmetic has been scheduled.
        if chained || !plan.store.is_empty() {
            let BusFormat::Q23 { read, write } = self.format else {
                unreachable!("only Q23 defers arithmetic");
            };
            self.wide(&plan, buffers, read, write);
        } else {
            for (dst, op) in plan.steps() {
                block(dsp, op, buffers, dst, &self.format);
            }
        }
    }

    /// One scratch count per bus, reused at every frame. Cached planes
    /// are read before the steps and written after them, so a plane can
    /// pass from one bus to another within the same batch.
    #[inline(never)]
    fn wide<B: AsRef<[S]> + AsMut<[S]>>(
        &mut self,
        plan: &Plan<'_>,
        buffers: &mut [B],
        read: fn(&S) -> i32,
        write: fn(i32) -> S,
    ) {
        // The operands and publication decision are the same for every
        // frame. On hosts, compact them once to skip unrelated CALLs
        // in the sample loop. On bare metal walk the selected wires in
        // place so the stack holds only one 256-word scratch frame.
        let source = |id| {
            if self.arithmetic.contains(id) {
                Source::Wide(id)
            } else {
                Source::Native(id)
            }
        };
        let steps = plan.steps().map(|(dst, op)| {
            let dst = u8::try_from(dst).expect("verified bus");
            let step = match op {
                Op::Gain { input, level } => Step::Gain(source(input), level),
                Op::Mix { left, right } => Step::Mix(source(left), source(right)),
                Op::Call { .. } => unreachable!("native outputs already exist"),
            };
            (dst, plan.publish.contains(dst), step)
        });
        // Each instruction writes a distinct byte-addressed bus, so at
        // most 256 entries can be selected. Bound their storage separately
        // from the 256 signed counts used below.
        #[cfg(not(target_os = "none"))]
        const {
            assert!(size_of::<(u8, bool, Step)>() <= 8)
        };
        #[cfg(not(target_os = "none"))]
        let compiled: Vec<_, 256> = steps.collect();
        #[cfg(not(target_os = "none"))]
        let steps = compiled.iter().copied();

        let mut counts = [0_i32; 256];
        let frames = buffers[plan.first].as_ref().len();
        // Interleave the planes so all counts needed at this frame
        // are adjacent. With zero planes both transfer lists are empty.
        let mut rows = self.cache.words.chunks_exact_mut(self.cache.planes.max(1));
        let loads: Vec<_, PLANES> = plan
            .load
            .into_iter()
            .enumerate()
            .filter_map(|(plane, bus)| bus.map(|id| (plane, usize::from(id))))
            .collect();
        for frame in 0..frames {
            let row = rows.next().unwrap_or_default();
            for &(plane, bus) in &loads {
                counts[bus] = row[plane];
            }
            for (dst, publish, step) in steps.clone() {
                let input = |source| match source {
                    Source::Wide(id) => counts[usize::from(id)],
                    Source::Native(id) => read(&buffers[usize::from(id)].as_ref()[frame]),
                };
                let value = match step {
                    Step::Gain(id, level) => gain(input(id), level),
                    Step::Mix(left, right) => input(left).saturating_add(input(right)),
                };
                let dst = usize::from(dst);
                counts[dst] = value;
                if publish {
                    buffers[dst].as_mut()[frame] = write(value);
                }
            }
            for &(plane, bus) in &plan.store {
                row[usize::from(plane)] = counts[usize::from(bus)];
            }
        }
    }
}

/// A slice and two bit sets identify a batch without copying native calls.
/// Reconstructing a wide count never rewrites an already published plane.
#[derive(Default)]
struct Plan<'a> {
    first: usize,
    ops: &'a [Op<'a>],
    selected: Indices,
    publish: Indices,
    load: [Option<u8>; PLANES],
    store: Vec<(u8, u8), PLANES>,
}

impl Plan<'_> {
    fn steps(&self) -> impl Iterator<Item = (usize, Op<'_>)> + Clone {
        let mut bus = self.first;
        self.ops.iter().filter_map(move |&op| {
            if let Op::Call { outputs, .. } = op {
                bus = bus.saturating_add(usize::from(outputs));
                return None;
            }
            let dst = bus;
            bus = bus.saturating_add(1);
            self.selected
                .contains(u8::try_from(dst).expect("verified bus"))
                .then_some((dst, op))
        })
    }
}

/// Use block kernels when the inputs need no reconstruction.
pub(super) fn block<S, B: AsRef<[S]> + AsMut<[S]>, D: Dsp<S>>(
    dsp: &mut D,
    op: Op<'_>,
    buffers: &mut [B],
    bus: usize,
    format: &BusFormat<S>,
) {
    let (ready, free) = buffers.split_at_mut(bus);
    let out = free[0].as_mut();
    match op {
        Op::Gain { input, level } => {
            let input = ready[usize::from(input)].as_ref();
            if let BusFormat::Float { read, write } = format {
                let scale = f32::from(level) / 128.0;
                for (dst, x) in out.iter_mut().zip(input) {
                    *dst = write(finite(read(x) * scale));
                }
            } else {
                dsp.gain(input, level, out);
            }
        }
        Op::Mix { left, right } => {
            let left = ready[usize::from(left)].as_ref();
            let right = ready[usize::from(right)].as_ref();
            if let BusFormat::Float { read, write } = format {
                for ((dst, x), y) in out.iter_mut().zip(left).zip(right) {
                    *dst = write(finite(read(x) + read(y)));
                }
            } else {
                dsp.mix(left, right, out);
            }
        }
        Op::Call { .. } => unreachable!("a run ends before the next CALL"),
    }
}

/// Enough doublings of a finite input can produce infinity. Limit only
/// this machine overflow so a later zero gain still yields silence.
fn finite(value: f32) -> f32 {
    value.clamp(f32::MIN, f32::MAX)
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "The product fits in 40 signed bits and the shift precedes the i32 clamp."
)]
fn gain(count: i32, level: u8) -> i32 {
    // The largest numerator has magnitude 2^31 * 255 < 2^39.
    // Shift the exact product to floor negative fractions as well.
    let shifted = (i64::from(count) * i64::from(level)) >> 7;
    i32::try_from(shifted.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).expect("clamped to i32")
}

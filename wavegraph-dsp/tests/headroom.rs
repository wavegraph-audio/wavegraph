//! A tapped bus can still feed later arithmetic. Observe both branches
//! through the ordinary block and runtime-sized rendering entry points.

use core::{cell::Cell, fmt::Debug};
use wavegraph_core::{BusFormat, sample::I24};
use wavegraph_dsp::{
    Port, Process, ProcessContext,
    bytecode::{Error, Program, VERSION},
    dsp::{Dsp, Software},
};

/// Swapping the two opposite samples exercises both rails in one block.
struct Opposites<S>([S; 2]);

impl<S: Copy> Process<(), S> for Opposites<S> {
    fn inlets(&self) -> &[Port] {
        &[]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal, Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, (), S>) {
        let [x, y] = self.0;
        cx.outputs[0].copy_from_slice(&[x, y]);
        cx.outputs[1].copy_from_slice(&[y, x]);
    }
}

fn check_taps<S>(source: [S; 2], rails: [S; 2], trimmed: [S; 2]) -> Result<(), Error>
where
    S: Copy + Debug + Default + PartialEq,
    Software: Dsp<S>,
{
    // Two ways to add x, x, and -x must agree here. The left grouping
    // goes over full scale, while the right first cancels x and -x.
    // A separate path amplifies x by 192/128 before halving it.
    let program = Program::<7>::load(
        &[
            VERSION, 1, 0, 0, 2, // 0, 1 = x, -x
            3, 0, 0, // 2 = x + x
            3, 2, 1, // 3 = (x + x) + -x
            3, 0, 1, // 4 = x + -x
            3, 0, 4, // 5 = x + (x + -x)
            2, 0, 192, // 6 = 1.5x
            2, 6, 64, // 7 = 0.75x
        ],
        &[2, 3, 5, 6, 7],
    )?;
    let mut node = Opposites(source);
    let mut objects: [&mut dyn Process<(), S>; 1] = [&mut node];
    let mut patch = program.bind(&mut objects)?;

    // The host gets clipped copies of 2x and 1.5x. Their other
    // consumers must still receive the full sum and product.
    let check = |buses: [[S; 2]; 8]| {
        assert_eq!(buses[2], rails);
        assert_eq!(buses[6], rails);
        assert_eq!(buses[3], source);
        assert_eq!(buses[5], source);
        assert_eq!(buses[7], trimmed);
    };
    let mut fixed = [[S::default(); 2]; 8];
    patch.render(&mut Software, &mut fixed, &[], |_, e| Err(e))?;
    check(fixed);

    let mut sliced = [[S::default(); 2]; 8];
    patch.render_slices(
        &mut Software,
        &mut sliced.each_mut().map(|bus| &mut bus[..]),
        2,
        &[],
        |_, e| Err(e),
    )?;
    check(sliced);
    Ok(())
}

#[test]
fn float_overshoots_can_cancel_or_attenuate() -> Result<(), Error> {
    check_taps([0.8_f32, -0.8], [1.0, -1.0], [0.6, -0.6])
}

#[test]
fn q23_overshoots_can_cancel_or_attenuate() -> Result<(), Error> {
    // The nearest Q23 count to 0.8 is 6,710,886. Multiplying by 3/4
    // gives 5,033,164.5, so the negative result rounds one count lower.
    check_taps(
        [6_710_886, -6_710_886].map(I24::from_pcm_i32),
        [I24::MAX, I24::MIN],
        [5_033_164, -5_033_165].map(I24::from_pcm_i32),
    )
}

struct Monitor {
    called: bool,
}

impl Process<(), I24> for Monitor {
    fn inlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn outlets(&self) -> &[Port] {
        &[]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, (), I24>) {
        assert!(
            !self.called,
            "a shared signal must not replay a native call"
        );
        self.called = true;
        assert_eq!(cx.inputs[0], &[I24::MAX, I24::MIN]);
    }
}

#[test]
fn a_native_inlet_only_clips_its_own_copy() -> Result<(), Error> {
    // A PCM processor observes 2x at the rails. The later gain still
    // reads the full sum. Its numerator 2 * 6,710,886 * 192 exceeds i32,
    // and the final division by four brings both results back into range.
    let program = Program::<5>::load(
        &[
            VERSION, 1, 0, 0, 2, // 0, 1 = x, -x
            3, 0, 0, // 2 = 2x
            1, 1, 1, 0, 2, // monitor(2)
            2, 2, 192, // 3 = 3x
            2, 3, 32, // 4 = 0.75x
        ],
        &[4],
    )?;
    let mut source = Opposites([6_710_886, -6_710_886].map(I24::from_pcm_i32));
    let mut monitor = Monitor { called: false };
    let mut objects: [&mut dyn Process<(), I24>; 2] = [&mut source, &mut monitor];
    let mut patch = program.bind(&mut objects)?;
    let mut buses = [[I24::SILENCE; 2]; 5];
    patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
    assert!(monitor.called);
    assert_eq!(buses[4].map(I24::inner), [5_033_164, -5_033_165]);
    Ok(())
}

#[test]
fn only_declared_float_taps_clip_a_native_plane() -> Result<(), Error> {
    // The first outlet feeds both channels and a half-level monitor.
    // Even a repeated tap must not affect the monitor's input.
    let code = [VERSION, 1, 0, 0, 2, 2, 0, 64];
    let raw = Program::<2>::decode(&code)?;
    let tapped = Program::<2>::load(&code, &[0, 0, 2])?;
    let mut node = Opposites([1.5_f32, -1.5]);
    let mut objects = [&mut node];
    let mut patch = raw.bind_nodes(&mut objects)?;
    let mut buses = [[0.0_f32; 2]; 3];
    patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
    assert_eq!(buses[0], [1.5, -1.5]);
    patch.replace(&tapped, buses.len())?;
    patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
    assert_eq!(buses, [[1.0, -1.0], [-1.5, 1.5], [0.75, -0.75]]);
    Ok(())
}

#[test]
fn accumulator_overload_does_not_wrap_or_poison_a_mute() -> Result<(), Error> {
    // Use every wire index. Repeated doubling eventually overflows
    // either machine format. The penultimate result retains its sign
    // and zero gain on bus 255 must still give silence.
    let mut code = vec![VERSION, 1, 0, 0, 2, 3, 0, 0];
    for bus in 2..254 {
        code.extend([3, bus, bus]);
    }
    code.extend([2, 254, 0]);
    let program = Program::<256>::load(&code, &[254, 255])?;
    let mut source = Opposites([0.75_f32, -0.75]);
    let mut floats = [[0.0_f32; 2]; 256];
    program
        .bind_nodes(&mut [&mut source])?
        .render(&mut Software, &mut floats, &[], |_, e| Err(e))?;
    assert_eq!(floats[254], [1.0, -1.0]);
    assert_eq!(floats[255], [0.0, 0.0]);

    let mut source = Opposites([I24::MAX, I24::MIN]);
    let mut pcm = [[I24::SILENCE; 2]; 256];
    program
        .bind_nodes(&mut [&mut source])?
        .render(&mut Software, &mut pcm, &[], |_, e| Err(e))?;
    assert_eq!(pcm[254], [I24::MAX, I24::MIN]);
    assert_eq!(pcm[255], [I24::SILENCE; 2]);
    Ok(())
}

thread_local! {
    // Count actual loads independently in concurrent tests. An elapsed
    // time threshold would depend on the speed of the build machine.
    static READS: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

impl Dsp<I24> for Counting {
    fn gain(&mut self, input: &[I24], level: u8, output: &mut [I24]) {
        Software.gain(input, level, output);
    }

    fn mix(&mut self, left: &[I24], right: &[I24], output: &mut [I24]) {
        Software.mix(left, right, output);
    }

    fn bus_format() -> BusFormat<I24> {
        BusFormat::Q23 {
            read: |sample| {
                READS.set(READS.get().saturating_add(1));
                sample.inner()
            },
            write: I24::from_pcm_i32,
        }
    }
}

/// A source without an inlet, or an insert passing its inlet through.
struct Strip(&'static [Port]);

impl Process<(), I24> for Strip {
    fn inlets(&self) -> &[Port] {
        self.0
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, (), I24>) {
        match cx.inputs.first() {
            Some(input) => cx.outputs[0].copy_from_slice(input),
            None => cx.outputs[0].fill(I24::MAX),
        }
    }
}

#[test]
fn interleaved_strips_read_each_insert_once_per_frame() -> Result<(), Error> {
    // Each channel is source -> trim -> insert -> running sum, declared
    // in that order. Only the trim has to run before the channel's CALLs
    // end. Recomputing the sum at every channel would load O(n^2) samples.
    const CHANNELS: usize = 8;
    const FRAMES: usize = 4;
    let mut code = vec![VERSION];
    let (mut bus, mut sum) = (0, 0);
    for channel in 0..u8::try_from(CHANNELS).map_err(|_| Error::Capacity)? {
        let (source, insert) = (2 * channel, 2 * channel + 1);
        code.extend([1, source, 0, 1]);
        code.extend([2, bus, 64]);
        code.extend([1, insert, 1, 1, bus + 1]);
        bus += 3;
        if channel == 0 {
            sum = bus - 1;
        } else {
            code.extend([3, sum, bus - 1]);
            sum = bus;
            bus += 1;
        }
    }
    // Eight half-rail channels reach four times full scale.
    code.extend([2, sum, 32]);
    let tap = [bus];
    let program = Program::<40>::load(&code, &tap)?;

    let mut strips: [Strip; 2 * CHANNELS] =
        core::array::from_fn(|i| Strip(if i % 2 == 0 { &[] } else { &[Port::Signal] }));
    let mut objects = strips.each_mut();
    let mut buses = [[I24::SILENCE; FRAMES]; 40];
    READS.set(0);
    program
        .bind_nodes(&mut objects)?
        .render(&mut Counting, &mut buses, &[], |_, e| Err(e))?;

    assert_eq!(
        buses[usize::from(bus)],
        [I24::from_pcm_i32(8_388_606); FRAMES]
    );
    assert!(READS.get() <= CHANNELS * FRAMES);
    Ok(())
}

#[test]
fn meters_share_a_running_sum_without_replaying_earlier_strips() -> Result<(), Error> {
    // Feed the same source into eight strips. A meter copies each
    // partial sum at PCM precision. The next addition must still read
    // the full sum. Dividing by eight at the end recovers the source.
    let mut code = vec![VERSION, 1, 0, 0, 1];
    let mut sum = 0;
    for meter in 1..8 {
        code.extend([3, sum, 0]);
        sum = 2 * meter - 1;
        code.extend([1, meter, 1, 1, sum]);
    }
    code.extend([2, sum, 16]);
    let program = Program::<16>::load(&code, &[15])?;
    let mut nodes: [Strip; 8] =
        core::array::from_fn(|i| Strip(if i == 0 { &[] } else { &[Port::Signal] }));
    let mut objects = nodes.each_mut();
    let mut patch = program.bind_nodes(&mut objects)?;
    let mut buses = [[I24::SILENCE; 513]; 16];

    // One plane suffices through 512 frames. Cross each change in
    // capacity and return from uncached to cached blocks on this patch.
    for frames in [128, 129, 170, 171, 256, 257, 512, 513, 1, 0, 127] {
        buses.fill([I24::SILENCE; 513]);
        READS.set(0);
        patch.render_slices(
            &mut Counting,
            &mut buses.each_mut().map(|plane| &mut plane[..frames]),
            frames,
            &[],
            |_, e| Err(e),
        )?;
        for plane in &buses {
            assert!(plane[..frames].iter().all(|&s| s == I24::MAX));
            assert!(plane[frames..].iter().all(|&s| s == I24::SILENCE));
        }
        if frames <= 512 {
            assert!(READS.get() <= 8 * frames);
        }
    }
    Ok(())
}

#[test]
fn stereo_inserts_keep_both_dry_signals_and_both_sums() -> Result<(), Error> {
    // Each channel trims a shared source into a stereo insert, mixes it
    // back with the dry pair, and meters both running sums. Four wide
    // counts are live at once: two trims and two sums.
    const CHANNELS: usize = 4;
    const FRAMES: usize = 128;
    let mut code = vec![VERSION, 1, 0, 0, 1];
    let (mut bus, mut object) = (1_u8, 1_u8);
    let mut sums = [None; 2];
    for _ in 0..CHANNELS {
        let (dry_left, dry_right, wet) = (bus, bus + 1, bus + 2);
        code.extend([2, 0, 128, 2, 0, 128, 1, object, 2, 1, dry_left, dry_right]);
        code.extend([3, dry_left, wet, 3, dry_right, wet]);
        let mixed = [bus + 3, bus + 4];
        object += 1;
        bus += 5;
        for (sum, input) in sums.iter_mut().zip(mixed) {
            let next = match *sum {
                None => input,
                Some(previous) => {
                    code.extend([3, previous, input]);
                    bus += 1;
                    bus - 1
                }
            };
            *sum = Some(next);
            code.extend([1, object, 1, 1, next]);
            object += 1;
            bus += 1;
        }
    }
    for sum in sums.into_iter().flatten() {
        code.extend([2, sum, 16]);
    }
    let outputs = [bus, bus + 1];
    let program = Program::<64>::load(&code, &outputs)?;
    // Object 0 is the source. Every third object after it is an insert.
    let mut nodes: [Strip; 1 + 3 * CHANNELS] = core::array::from_fn(|i| {
        Strip(match i {
            0 => &[],
            i if i % 3 == 1 => &[Port::Signal, Port::Signal],
            _ => &[Port::Signal],
        })
    });
    let mut objects = nodes.each_mut();
    let mut buses = [[I24::SILENCE; FRAMES]; 64];
    READS.set(0);
    program
        .bind_nodes(&mut objects)?
        .render(&mut Counting, &mut buses, &[], |_, e| Err(e))?;

    for output in outputs {
        assert_eq!(buses[usize::from(output)], [I24::MAX; FRAMES]);
    }
    // Per channel: two trims of the source and two reads of the insert.
    assert!(READS.get() <= 4 * CHANNELS * FRAMES);
    Ok(())
}

#[derive(Default)]
struct Traced(Vec<u8>);

impl Dsp<I24> for Traced {
    fn gain(&mut self, input: &[I24], level: u8, output: &mut [I24]) {
        self.0.push(level);
        Software.gain(input, level, output);
    }

    fn mix(&mut self, left: &[I24], right: &[I24], output: &mut [I24]) {
        Software.mix(left, right, output);
    }
}

#[test]
fn custom_kernels_keep_program_order() -> Result<(), Error> {
    // Only the second gain feeds the insert. Scheduling the first
    // one at block end would reverse the calls to this backend.
    let program = Program::<4>::decode(&[VERSION, 1, 0, 0, 1, 2, 0, 64, 2, 0, 32, 1, 1, 1, 1, 2])?;
    let mut nodes = [Strip(&[]), Strip(&[Port::Signal])];
    let mut dsp = Traced::default();
    let mut buses = [[I24::SILENCE; 1]; 4];
    program
        .bind_nodes(&mut nodes.each_mut())?
        .render(&mut dsp, &mut buses, &[], |_, e| Err(e))?;
    assert_eq!(dsp.0, [64, 32]);
    Ok(())
}

Add a fader to the [tone](crate::guide::tone) and bring a peak reading back to the display.

# One block carries data both ways

A panel task on CPU0 reads the knob. The renderer on CPU1 needs the level
at the start of each block. The meter on CPU0 needs the peak after rendering.
Put all three pieces in the block and let the existing ownership transfer
carry them. The oscillator and its envelope stay in the renderer.

This example wraps any mono [`Render`](crate::Render), including `Tone`.
Try the calculation on your computer with a constant input first.

```
use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, OutputBlock, Render};

struct Block {
    level: u8, // CPU0 supplies 0..=127
    samples: [i32; OUTPUT_FRAMES],
    peak: u32, // CPU1 reports the largest magnitude before MASTER
}

impl AudioBlock for Block {
    fn write(&self, out: &mut OutputBlock) {
        self.samples.write(out);
    }
}

struct Fader<S>(S);

impl<S: Render<Block = [i32; OUTPUT_FRAMES]>> Render for Fader<S> {
    type Block = Block;

    fn render(&mut self, first_frame: u64, block: &mut Block) {
        self.0.render(first_frame, &mut block.samples);

        // A linear fader has gain level / 127. Widen before multiplying
        // so an i32 sample with mixing headroom cannot overflow. Clamping
        // the level to unity keeps the result within the input range.
        let level = i64::from(block.level.min(127));
        block.peak = 0;
        for sample in &mut block.samples {
            let scaled = i64::from(*sample) * level / 127;
            *sample = i32::try_from(scaled).expect("gain at most one");
            block.peak = block.peak.max(sample.unsigned_abs());
        }
    }
}

// A known input makes the result easy to check without a sound device.
struct Constant;
impl Render for Constant {
    type Block = [i32; OUTPUT_FRAMES];

    fn render(&mut self, _: u64, samples: &mut Self::Block) {
        samples.fill(-1270);
    }
}

let mut voice = Fader(Constant);
let mut block = Block { level: 64, samples: [0; OUTPUT_FRAMES], peak: 0 };
voice.render(0, &mut block);
assert_eq!(block.peak, 640);

let mut out = [[0; 2]; OUTPUT_FRAMES];
block.write(&mut out);
assert_eq!(out[0], [-640, -640]);
```

This deliberately uses one gain per block. Sudden level steps can click.
A production fader can keep the previous gain in the renderer and ramp
towards the new one across the block. Measure the cost on the target,
especially before using wide integer division on every sample.

# Connect it to the panel

In your [own app](crate::guide::project), keep the `Block` and `Fader` definitions.
Leave the test source `Constant` on the computer.

1. Change the worker type to `Fader<Tone>` and the audio task's driver to
   `Driver<Block, ()>`. Initialize a static `Block` with silent samples,
   a zero peak, and an audible level, such as 64. The first request uses
   these initial values.
2. Pass `|| Fader(Tone::new())` to
   [`start_blocking`](crate::Startup::start_blocking). Have a panel task
   update a shared level. Read it under a short RTICX lock in the
   [`request`](crate::Driver::request) closure below.
3. In ALNK0, inspect the [`Refilled`](crate::Refilled) result before
   reusing the slot. The two callbacks in this sketch stand for your
   own shared resources. Copy the peak to the display task and let it
   do the drawing later.

```text
if let Some(half) = driver.refill(output, master)? {
    if half.current && half.result == fm1_audio::Refill::Written {
        if let Some(job) = half.completed {
            publish_peak(job.slot.peak);
        }
    }

    driver.request(|block, host| {
        block.level = read_panel_level();
        host.begin_block(|()| Ok(()))
    });
}
```

A late job may still contain a peak. Checking both flags ties the meter to
the block accepted by the output. This meter is **before MASTER**. For
recording the final stereo samples after the gain ramp and clipping,
use [`refill_with_tap`](crate::Driver::refill_with_tap).

Follow the same route in the rack. [The audio task][app] calls
`RenderBlock::snapshot` in `request`. [The renderer][renderer] applies
mixer settings, renders the channels and effects, and measures peaks.
`RenderBlock::write` interleaves the master buses on CPU0. The audio task
publishes the accepted block's readings to the display.

# When does a change need a receipt?

A fader usually needs only its latest position. A note press and release
must both reach the instrument, so preserve their order in an event queue
and drain it inside `request`. The closure can be skipped while CPU1 owns
the block. Removing events before it runs would lose them.

For a graph edit, a control task may need to know the first frame that
used the change. The rack uses a `bool` to switch the half-gain route.

1. Allocate a static [`EditQueue<bool>`](crate::control::EditQueue) and
   pass it to [`Startup::prime`](crate::Startup::prime) with the render
   block and constructor. Keep the controller on CPU0. If the worker
   failed to boot, read the status captured before priming and leave
   audio idle.
2. Move the driver to a task like `StartAudio`. With RTICX's deadline
   clock running, await [`wait_first`](crate::Driver::wait_first). Start
   the output and publish it together with the driver under the same
   lock that excludes ALNK0.
3. The editor awaits [`commit`](crate::control::Controller::commit).
   In `request`, call [`begin_block`](crate::control::Host::begin_block)
   to apply the change to the settings carried by the block. Retain the
   new setting for subsequent requests. Return the revision it supplies.
4. The driver confirms the edit only when a current block with that
   revision reaches the DAC buffer. A missed deadline leaves the edit
   pending. See [`control`](crate::control) for a worked timeline.

# If audio stops

- **One late block.** Keep servicing ALNK0. A missing or stale result
  leaves the staging buffer silent. When the block returns, use the next
  `first_frame` to catch up the sequencer. [`OutputHealth`](crate::OutputHealth)
  tracks how long delivery of current audio has been interrupted.
- **Terminal [`Fault`](crate::Fault).** CPU1 is held. Drop the driver so
  pending editors wake up, service the output with silence on CPU0,
  and report the fault. A held peer may still own the block. Never
  reclaim its storage by hand.
- **Saving to flash.** A sector erase can exceed a block period. Stop
  issuing requests, use [`park`](crate::Driver::park) to recover the slot,
  and coordinate the DMA pause separately. The worker can park in SRAM
  between jobs. Follow the [BSP storage requirements][storage] and retry
  a busy save with the same bank snapshot.
- **Stack pressure.** Keep large buses and node tables in static storage.
  The linker reserves 12 KiB for CPU1's user stack. Check the [stack
  measurements](crate::peer) on the owning core while exercising demanding
  patches. The rack exposes these in its [timing display][timing].

[app]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/src/firmware.rs
[renderer]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/src/firmware/render.rs
[storage]: https://github.com/fm1-rust/fm1-rust/blob/a9abdfe846cef088d531fbd1882255cf68d9566c/fm1/README.md#flash-storage
[timing]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-fm1/README.md#audio-timing-and-stack-measurements

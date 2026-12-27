# AAC-LC on the FM-1

Run the host model and build the standalone image from the workspace root.

    cargo test --locked -p wavegraph-aac
    cargo test --locked -p wavegraph-djfm --features browser --example aac-bench
    CODEC_EXAMPLE=aac-bench wavegraph-djfm/build-codec-bench.sh

The last command needs the DJFM firmware toolchain. The image is
`target/pi32v2-none/firmware/examples/aac-bench.fwsc`. CI also includes
it as `wavegraph-djfm.bench-aac.fwsc` in the browser artifact. Flashing
it replaces the application. The test starts at boot with CPU1 parked.
Photograph the results and press PLAY for download mode. Restore the
normal browser image to resume DJFM.

## Reading the display

Each timing is for decoding 1,024 stereo frames at 44.1 kHz on CPU0.
TIMER4 measures the whole decoder call from an SRAM payload to planar
PCM. This includes spectral reconstruction, rotations, windowing, and
overlap. The hardware rows also pay for conversion, submission, and the
completion wait. Planning, ADTS framing, PCM checks, and LCD updates are
outside the interval. No USB, mixer, resampler, or DAC work runs.

| Row | Packets per run | FFT choice |
| --- | ---: | --- |
| SW512 / HW512 | 27 each | One 512-point transform per channel, software / hardware |
| SW64 / HW64 | 18 each | Eight 64-point transforms per channel, software / hardware |
| ALLSW / ALLHW | 45 each | All active packets, software / hardware |
| MIXED | 45 | Hardware on long windows and software on short windows |

The two columns show mean and maximum microseconds, rounded down.
Each mode replays the same six packets from the AAC stereo test stream.
Reset once per replay so overlap crosses packet and backend boundaries.
A warmup captures software PCM and counts nonzero inputs. Nine timed
passes rotate the starting mode to balance order. The two long starts,
one long stop, and two active short packets determine the aggregate.
The last short packet has empty spectra but carries overlap, so compare
its output and omit its timing. There is no steady long-only passage.
Use these numbers to compare implementations on this stream only.

ERR PPM is the largest absolute sample error relative to full scale
across both channels and both accelerated modes. PCM PASS requires
finite output, bit-exact software repeats, and peak error at most
0.0001 (100 ppm) before display rounding. This is a screening threshold.
HW JOBS counts completed hardware transforms across both timed modes.
The adapter skips silent transforms. A job count mismatch or decoder
failure stops the run.

STREAM B shows private bytes per stream on the target. The benchmark
borrows 20 KiB of scratch from the unused tails of two 4,608-sample
PCM planes, after the 1,024 output samples in each. Forming the views
is outside the timed interval. STREAM B excludes these planes, the
reference outputs, the input, stack, and shared DMA storage. Compare
ALLSW with the earlier inline decoder on the same board and toolchain.
The reference is generated at warmup by this build, so PCM PASS alone
cannot detect a change common to all modes.

The host uses the independent integer-input DFT model from wavegraph-fft
and a synthetic wrapping clock. It checks routing, gain, sample error,
and failure handling. Internal fixed-point rounding and elapsed time
require the board.

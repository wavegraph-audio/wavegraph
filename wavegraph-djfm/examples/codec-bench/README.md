# FM-1 packet decoder benchmark

Build the example from the repository root with the DJFM firmware toolchain.
Set CODEC_LABEL to identify the build in a photograph. Keep it to 13 ASCII
characters or fewer.

```sh
CODEC_LABEL="B OPT" wavegraph-djfm/build-codec-bench.sh
```

Flash `target/pi32v2-none/firmware/examples/codec-bench.fwsc`. The benchmark
replaces the application and starts automatically. It needs no USB drive,
controller, or audio connection. After the run, photograph the LCD and press
PLAY to return to download mode. Repeat with the same toolchain, board, and
fixtures for each candidate. Flash the regular browser firmware to resume DJFM.

## Compare the long-block transforms

Save the B image before building C. The following command overwrites the
same file. The label identifies the photo. The DJFM feature makes the
benchmark pass `wavegraph_mp3::fft_dct4` to `decode_with_dct4`. Enabling
only the codec feature leaves the ordinary decoder on the scaled DCT.

```sh
CODEC_LABEL="C DCT" wavegraph-djfm/build-codec-bench.sh --features fft-dct
```

Both builds should show **PCM PASS** and **MP3 SMALL**. B uses the scaled
cosine transforms from Lee's algorithm. C computes the same 18-point
DCT-IV with a nine-point complex FFT. Each kernel has its own full-width
MP3 references because the operations round in a different order. The
three short windows, synthesis DCT-II, filters, and FLAC cases are unchanged.

Compare each MP3 row with B. Use the FLAC rows as controls. For small
differences, run B, C, C, B under the same conditions to check repeatability.

## Read the display

The left timing column is the mean and the right column is the maximum,
both in microseconds per compressed packet. Lower is faster. Compare the
same row across builds. At 44,100 Hz a 1,152-frame MP3 packet covers about
26,122 us of playback. A 4,096-frame FLAC packet covers about 92,880 us.
Divide the mean by that duration to estimate one deck's decoder load.

| Row | Stereo input at 44.1 kHz | Timed packets |
| --- | --- | ---: |
| MP128 | 128 kbit/s MP3, noise | 50 |
| MP192 | 192 kbit/s MP3, transients over a sweep | 50 |
| MP320 | 320 kbit/s MP3, sweep | 50 |
| FIX0 | 16-bit FLAC, fixed predictor of order 0 | 5 |
| FIX4 | 16-bit FLAC, fixed predictor of order 4 | 5 |
| LPC8 | 16-bit FLAC, 8 coefficients | 5 |
| LPC12 | 24-bit FLAC, 12 coefficients | 5 |
| LPC32 | 16-bit FLAC, 32 coefficients, stress case | 5 |

CPU0 copies each input to SRAM and runs one warmup pass, then five measured
passes. Each MP3 pass resets the decoder once and keeps the reservoir,
overlap, and synthesis history across ten consecutive packets. Each FLAC
pass decodes one frame with both CRC checks. TIMER4 counts ticks of the
24 MHz crystal around each call. The example converts ticks to whole
microseconds after averaging. Interrupt time inside a call counts.

Input copying, setup, locating packet boundaries, checksum comparisons,
and LCD painting are outside the timed calls. CPU1 stays held. These
measurements exclude USB, analysis, the mixer, and the DAC. The largest
observed time is a sample maximum, not a real-time bound.

Check for **PCM PASS**. Every pass checks the frame count and a checksum
over both output planes of every packet, including all 32 bits of each
float or left-aligned integer. MP3 FULL and MP3 SMALL identify which
reference matched on the transient and sweep. The 128 kbit/s input has
the same output in both modes. The four 16-bit FLAC packets represent
the same PCM, so they share a reference. A failed row shows FAIL in
place of a timing. Check any changed transform against reference PCM
before accepting new checksums.

## Host checks and fixtures

```sh
cargo run --locked --release -p wavegraph-djfm --features browser --example codec-bench
cargo test --locked -p wavegraph-djfm --features browser --example codec-bench
```

The host prints nanoseconds per packet. Use the same host and build
settings to compare two revisions. The host normally uses the full MP3
table and portable FLAC prediction.

The checked-in inputs are synthetic test signals. To reproduce the
compressed bytes, use FFmpeg 7.1.6 with libmp3lame and run the following
in this directory. Other encoder versions can change the output.

```sh
rustc --edition 2024 -O fixtures.rs -o /tmp/codec-fixtures
/tmp/codec-fixtures /tmp/new-codec-data
diff -qr data /tmp/new-codec-data
```

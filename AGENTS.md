# WaveGraph Agent Instructions

## Continuous integration

Give every workspace crate its own `.github/workflows/<crate>.yml`, using
the Cargo package name even for crates under `instruments/`. Add or rename
the workflow in the same change as the crate.

Set both flags in the workflow's top-level `env`.

```yaml
env:
  RUSTFLAGS: -Dwarnings
  RUSTDOCFLAGS: -Dwarnings
```

Preserve `-Dwarnings` when adding target-specific flags. Reusable workflows
do not inherit the caller's `env`, so check the flags where Cargo runs.
Fix warnings on every supported toolchain, including the crate's MSRV.

When the crate's MSRV permits it, use `as_chunks::<N>()` and
`as_chunks_mut::<N>()` wherever they can replace `chunks_exact(N)`
and `chunks_exact_mut(N)`, respectively. This includes tests.

## Prevent recurring bugs at the source

When two pieces of state can disagree, find the operation that lets
them diverge. Prefer one source of truth and derive the other value.
Where a rule must hold across callers, encode it in the owning type or
a checked transition. Add a regression test at that boundary. Keep
hardware access narrow so the same safe logic runs in host tests.

Start with a concrete use case and put the invariant where the data
lives. Give callers a safe default. When several callers repeat the
same bookkeeping, move it behind a shared operation. Keep register
access, DMA ownership, and interrupt synchronization in the BSP.
Prefer `#![forbid(unsafe_code)]` for the software built on top of it.

Make CI reject violations of each rule it can check. Prefer a type
error for an invalid operation and a compile-fail test that keeps it
invalid. Exercise the real implementation with simulated inputs and
check the observable result. Verify the relevant job actually runs on
changes to the owning crate and its dependencies. When practical,
reintroduce the failure locally and confirm that the check catches it.
Document what still needs a physical device.

## Instrument UI design

Consult [wavegraph-ui/DESIGN.md](wavegraph-ui/DESIGN.md) when making UI
design decisions in this workspace. It describes how to measure an
instrument, allocate rack space, and keep drawing and input aligned.

### Light the controls for the current FM-1 page

**Light a label when it helps the player use the current page.**
Include ways out, modifiers, chords, and long presses that belong to
the app. A system shortcut such as holding OCT- and OCT+ to enter
M-Bootloader never justifies lighting a label on its own. Keep the
shortcut working with the lamps off.

In DJFM, reserve the OCT lamps for paging in the file picker. Light
OCT- only when there are rows above the visible list and OCT+ only
when there are rows below it. Leave both dark everywhere else, even
when the focused deck accepts a transposition shortcut. WaveGraph
FM-1 uses OCT for its keyboard register, FX banks, and sequencer
bars. For paging, light only the directions that can move. Piano keys
have separate musical feedback.

The [fm1-controls button API](https://docs.rs/fm1-controls/latest/fm1_controls/buttons/)
couples input to light. WaveGraph decides which actions belong on the
current page. Use `ButtonGroup` to register each action once on
`FunctionButtons`, then read the same binding by `FunctionButtonId`.
A registered action lights its label by default. Unregistering it
disables its input and clears its lamp. For example, if DJFM opens
a picker with EDIT only in FX, leaving FX must remove that binding.
Never maintain a second list of visible labels.

Keep normal startup states steady. Use the BSP's equal on/off blink
for an explicit mode such as EDIT or solo, and pulse on a musical
division. Use `register_toggle` when every press flips a local switch.
If a preset, remote command, hold, or chord can change the result, use
`register` and derive the indication from the owner of that state.

For example, SEL reflects pattern playback on the scope and the strip
activator in the mixer. Show enabled at full brightness and disabled
with `Animation::Dim`. Keep modifiers such as SEL+key erase steady.
Only blink SEL for the focused solo. A second latch would drift from
the mix. A dim label still accepts input on every sweep.

Call `update` once per complete sweep. Read edges and chords from
the binding even during a blink's dark interval. Keep one `ButtonLights`
across page changes and call `apply` once per sweep. Pass the audio
clock's position via `LightTime::synced` for musical pulses. Let the
BSP handle pulse PWM and both PLAY/STOP colors. Use the shared
`wavegraph_fm1_core::lamps` settings for pulse floors and dim duty.
If the column interrupt can repeat an image, advance the dim clock
at each physical sweep boundary. Keep binding, gesture handling, and
animation rendering out of the column interrupt.

Test input and lamp output together at boot and after changes to the
page, focus, connected devices, or held modifiers. Include a chord in
one sweep, a press during a blink, and both PLAY/STOP channels going
dark on unbind. Verify the duty limits over a complete PWM cycle in
CI. On hardware, watch a full fade in the dark. The label should stay
readable at the bottom and the change in brightness should be clear.
Record the selected setting and any visible flicker with the test
results. Keep board defaults in the BSP and share any WaveGraph
adjustments across both apps.

### Bind external buttons and lamps together

For DJFM, derive one `wavegraph_controller::panel::Buttons` layout
from the live decks. Use it to decode presses and drive the lamps.
Register a control for steady light or a blink. Use `indicate` when
the lamp represents state, such as an occupied hot cue. Preserve
releases across layout changes. Leave hardware mode lamps to the device.
Keep one `ButtonLights` per connection and invalidate it on reconnect
or a dropped packet. Test both accepted inputs and emitted MIDI.

### Keep DJFM waveforms visible

**Never flash a loaded track's waveform blank during normal operation.**
Keep the last usable lane visible until the next one can replace it
in a single display update. Only complete starvation of the waveform
pipeline can justify losing the image for the same track. A silent
passage is valid waveform data. Invalidate old data on unload or track
replacement so another recording can never inherit it.

Preserve overlapping samples and analysis across scrubs, backspins,
cue jumps, and USB retries. Refill behind a reversing playhead in place.
Do not turn each jog message into a transport reset. Test the piano
keys and controller jogs across multiple buffer boundaries, both playing
and paused. Check intermediate display frames during delayed refills
as well as the final playhead and audio.

### Preserve two-handed performance

**Dedicated controls should never steal focus from the selected control.**
Keep the selected parameter separate from the last parameter that moved.
Selecting a parameter must also leave the dedicated controls on that
page mapped to their usual parameters. MIDI, automation, and remote
edits must leave the selection intact.

On the FM-1's 303 scope, a player can select Overdrive with SELECT and
ride it with the left hand on ALGORITHM while the right hand sweeps
Cutoff, Resonance, Env Mod, and Decay on knobs 1 through 4. Each dial
should show its own movement while the highlight and numeric readout
stay on Overdrive.

When changing control routing or feedback, cover two-handed use in a
regression test through the host's normal input path. On the FM-1,
turn ALGORITHM and a numbered knob in the same scan and in alternating
scans. Verify both edits reach the voice, then turn ALGORITHM alone.
It must still adjust Overdrive without reselection. Press HOME and
verify ALGORITHM browses presets again.

## Choosing a crate for shared code

Keep application-specific code in the application crate. `wavegraph-fm1`
owns its flash layout and panel wiring, `wg338` owns its rack layout, and
`wavegraph-dj` owns its deck workflow and controller bindings.

Share behavior common to WaveGraph FM-1 and DJFM in `wavegraph-fm1-core`.
Keep it usable by a third app without importing either firmware. Each
app chooses its actions and mappings. General button groups, scanning,
and lamp patterns belong in `fm1-controls`. Use the pinned BSP's APIs
where available and keep any compatibility code at the shared boundary.

Upstream crates provide reusable components. Name their modules, types,
and Cargo features for the instrument, format, or operation they provide.
For example, the saved pattern format belongs in `wavegraph_patterns::bank`.
Each app decides where to store those bytes and when to exchange them.
Keep target-specific optimizations such as a `pi32v2` DSP kernel with
the operation they accelerate.

Start with the crates that need the code. Identify the behavior they
share, then put it in the most specific existing crate that owns that
behavior.

Only applications and the high-level host select concrete instruments.
Instruments and libraries share oscillators, filters, voice allocation,
percussion, and PCM playback through `wavegraph-voices`. Shared envelope
logic belongs in `wavegraph-envelopes`. Tests and examples of the low-level
engine can bind a voice through `Process` without importing an instrument.

Use `wavegraph-core` sparingly. Reserve it for contracts that apply to
WaveGraph as a whole, primarily traits such as `Process` and the sample
types in `wavegraph_core::sample`. If the only reason to put something in core is
that several crates use it, keep looking for a more specific home.

## Sharing instrument controls across hosts

The instrument crate owns a control's typed parameter, native units, range,
response curve, MIDI mapping, and encoder detents. Use those definitions
for both edits and readback. Round only at a boundary that requires discrete
values. Use `wavegraph-ui` for widget mechanics shared across instruments.
Draw and hit-test each faceplate variant from the same geometry.

Before adding a control to a host, trace how existing hosts edit the
parameter and display its sounding value. When a second host needs the same
musical rule, move the existing formula, table, or gesture to its owning
crate, switch the callers, and remove their copies in the same change.
Changing the 303 cutoff curve should require a production edit only in
`wavegraph-303`.

Keep MIDI as the common language for playing the rack. Two 303s can play
in unison on one channel while a knob edits just one filter. Preserve
channel routing for MIDI. Address an instrument edit by instance and
parameter, and a track edit by track ID. Never silently turn an instance
edit into a channel broadcast.

Derive discovery, edits, and feedback from the same parameter definitions.
Keep public keys stable across panel rearrangements and subpatch refactors.
Let a client list an instance's controls, inspect their units, ranges, and
allowed operations, and subscribe to changes from any source, including
preset recall and automation. OSCQuery is a useful model for discovery.
Keep the instrument definitions independent of the transport.

Resolve names to typed targets before rendering. Interpret CC numbers in
the destination's MIDI map. CC18 controls Muffler on WaveGraph's 303 and
delay time on an external TB-03.

For a pointer gesture, capture the instrument instance and typed parameter
on press. Emit a begin event, changes in native units, and an end or cancel
event for that target. Reading the sounding value must be side-effect free.
Each host binds input, places the panel, routes edits, and decides how
gestures participate in automation, recording, and undo.

Drive controller feedback from applied state. Where automation can own a
parameter, distinguish its editable base, effective value, and owner.
Echoing even an unchanged value as live MIDI can take control away from a
clip. Test the next automation change as well as the immediate readback.
Start a subscription with a snapshot. Refresh it on reconnect or after a
gap in updates. When a slot can be reused, check its generation before
applying a queued edit.

Test endpoints, rounding, and readback in the owning crate. Exercise each
host's routing and automation policy through its normal input path. For
multi-instance controls, cover two instruments on the same MIDI channel
and a change of selection during a drag.

## Wiring a rack in WGL

> Everyone's re-routing their cables. Creating paths that are crystal clear.
>
> Joe Goddard, "Electric Lines"

WaveGraph Language (WGL) describes how a rack is wired. Explain a patch
by tracing a MIDI cable from the sequencer to the instrument, then an
audio cable from the instrument's output to the input it feeds. In the
[909 note patch], MIDI note 36 triggers the kick. In the [3389 rack],
`connect tr909.1.kick strip1.key` sends that kick's audio to the
sidechain of the first 303's compressor. Move the source to
`tr808.1.kick` and the bass ducks in time with the 808.

One MIDI hub and one audio interface plugged directly into the host give
you one place to watch notes leave and one to record the sound coming
back. Keep both paths measurable even when they share a USB cable. For a
late FM-1 hit, line up the host's Note On, its arrival on the device, the
frame where the kick starts, and the attack in the host recording on a
common timeline before attributing the delay to a USB transfer or a DMA
buffer.

[909 note patch]: instruments/wavegraph-909/tr909.wg
[3389 rack]: wavegraph/patches/3389.wg

## Composing WaveGraph instruments

Build composite instruments from small voices that can also be used independently.
Before writing an oscillator, envelope, filter, noise source or sample player,
look for an existing voice that owns that behavior. When a voice needs a
new synthesis operation, add it to the smallest component that can use it.
Keep hardware-specific tuning, transients, choke rules and mix levels in the
instrument that gives them meaning.

Describe message selection and signal connections in WGL when they are patch
wiring. Keep one source of truth for receive keys, transmit keys and their
aliases. Each instance owns its mutable DSP state. Compile fixed wiring before
rendering so a subpatch boundary adds no audio buffer, queue or task.

For embedded changes, compare the dry stems and the mix at the same sample
rate and event offsets. Check linked size and per-voice state on the target.
Identify hardware measurements, emulator results and static estimates when
reporting stack depth or render time.

## WGL instance addresses

A cable names either a local alias or a stable instrument instance.
In the 3389 rack, `acid.out` and `tb303.1.out` refer to the same outlet.

```text
node acid tb303 track=1 instance=tb303.1 strip=strip1 mix=mixer.a ch=1
connect tb303.1.out strip1.in
```

Use one case-sensitive grammar for the entire endpoint token.

```text
name     = [A-Za-z][A-Za-z0-9_]*
serial   = [1-9][0-9]*
instance = name "." serial
port     = name ("." name)*
endpoint = name "." (serial ".")? port
```

After the first dot, a digit starts a serial and a letter starts a port.
A serial is a nonzero `u32` with no leading zeros. Reject `tb303.0.out`,
`tb303.01.out`, and overflow. A bare `tb303.1` is an ID and needs a port
in a connection. Parse before lookup. Never retry a failed instance lookup
as an alias.

In `tb303.1.audio.left`, the kind is `tb303` and the port is `audio.left`.
In `acid.audio.left`, the alias is `acid` and the port is still `audio.left`.
Only public ports cross a subpatch boundary. A dot inside a port never
descends into a private node. Validate catalog ports with the same rule.
Flag old spellings such as `1.out` at the declaration and suggest `voice1.out`.

Keep these rules when changing the grammar or migrating a host.

1. Use `wavegraph_core::InstrumentId` for parsing and formatting. Preserve
   each kind's allocation counter. Use `parse_saved` only for ID fields. Leave
   aliases such as `tb303_1` and kinds such as `super_saw` intact.
2. Collect explicit `instance=` bindings before resolving cables. Reject
   duplicate IDs and mismatched instrument kinds. Preserve scope and
   forward references. Use `wavegraph_compiler::Endpoint` in `connect`, `gain`, `mix`,
   `outlet`, `output`, and the host's `mix=` binding. Test identical bytecode
   for both spellings and source locations for invalid or unknown targets.
3. Keep both v1 remote alias formats intact. Publish explicit instance
   bindings and named ports in remote v2. Preserve patch scope, including
   IDs on nodes without tracks. Never flatten dotted paths into underscores.
   Keep `wr select` channel-based and make instance edits explicit.
   Use the same instrument descriptors for the panel, remote queries, and
   native edits. Check that `explain` matches each host's actual MIDI route.
4. Keep factory patches, saved projects, examples, and clients in sync. Restore
   Rust API checks against the v0.2.0 baseline and keep compatibility tests
   for WGL, saves, and the wire format throughout v0.2.x. Defer any further
   breaking changes to v0.3.0 or later and document the migration.

## Scheduling performance events

Handle live input promptly. For scheduled events, carry the intended time
through to the sample offset inside the render block. Distinguish arrival,
rendering, and output when measuring latency. Test a transition partway
through a block and again at a block boundary. Compare the resulting audio.

Preserve sender order for events at the same frame. A 303 slide can use
CC102 on, Note On for the new pitch, Note Off for the old pitch, and
CC102 off. Sorting releases first or keeping only the final CC102 value
changes the articulation. When merging sources, define the order of ties
and keep each ordered group together.

A meter can skip intermediate updates. Preserve note events, button
presses and releases, and relative encoder motion. When adding a queue,
define how late events, overflow, and disconnects affect held notes and
controls. Test that Stop and releases still work under load and that old
events cannot reach a replacement instrument.

## Mathematical Prose Comments

Write for a reader who knows Rust and wants to learn the algorithm.
Treat the implementation as a mathematical exposition. Follow each step
of the explanation immediately with the code that performs it.

- Introduce the algorithm in crate, module, type, or function rustdoc.
  Put the details beside the calculations they explain.
- Within functions and methods, group statements by mathematical idea.
  Put a `//` comment directly above each nontrivial group. Leave a blank
  line before the next group. Let names and spacing carry simple steps.
- Explain what each step computes, why it is needed, and how it follows
  from the previous step. Avoid paraphrasing individual statements.
- Define symbols, units, assumptions, and saved state before use. Derive
  non-obvious equations and constants. Show enough intermediate steps
  to match each term in the final equation to a Rust variable.
- For an optimization or approximation, start with the original formula.
  Explain why the shortcut works, what it preserves, and its limits.
- Cite the relevant paper, section, or equation and credit upstream
  implementations. Make the explanation self-contained.

For example, consider one stage of the [TB-303 diode ladder]. For a pole
at `f` Hz and an internal rate of `F` samples per second, the prewarped
coefficient is `h = tan(pi * f / F)`. The caller approximates `h` by
`p / q`, so it can compute the gain `g = h / (1 + h)` as `p / (p + q)`
with a single division when the cutoff changes.

```rust
fn stage(x: f32, g: f32, z: &mut f32) -> f32 {
    // For input x and saved state z, the output y satisfies
    // y = z + h*(x - y). Rearranging gives (1 + h)*(y - z) = h*(x - z).
    // With g precomputed, the change v = y - z takes one multiplication.
    let v = g * (x - *z);
    let y = v + *z;

    // Save y + v so the next tick gives y_next = (y + v) + v_next.
    // The change in output is then v + v_next, the sum of the two
    // half-steps required by the trapezoidal rule.
    *z = y + v;
    y
}
```

Read the comments alone. They should explain the algorithm coherently.
Then check each comment against the code immediately below it.

### Explaining instrument DSP

Follow the [full wavegraph-303 documentation commit] from circuit to code.
Give each substantial model a descriptive heading reachable from the
instrument's public docs.

Keep the instrument README short. Trace a note or strike from input to
output, including the control paths that shape what the player hears.
Link each stage to its public rustdoc, as in the [303 signal path].
Keep tuning and circuit choices with the voice. When instruments share
a DSP operation, link to the derivation on the type or function that
implements it.

For a hardware recreation, start with the original signal path. Name the
components that determine its behavior, explain how they interact, and cite
the relevant schematic page or circuit analysis. Show how the circuit
equations become digital updates. Trace significant constants to their
sources. Identify approximations, fits, and choices made by ear. State
where agreement with the hardware is uncertain. For a measurement, say
what produced it (hardware, WaveGraph, or another model) and under what
conditions.

When the sound depends on earlier events, show which state carries over
and how changing one input or its timing changes what the reader hears.
Make the prediction testable. The [303 accent experiment] calls
`sweep_peaks` twice, changing only the rests between identical accents.
With 40 ms rests, each successive sweep peaks higher. With four-second
rests, C13 has time to discharge and all three peaks are nearly equal.

[TB-303 diode ladder]: https://github.com/wavegraph-audio/wavegraph/pull/345
[full wavegraph-303 documentation commit]: https://github.com/wavegraph-audio/wavegraph/commit/08f9ee9a6baa3642f76388171b80a398b54993e5
[303 signal path]: instruments/wavegraph-303/README.md#follow-a-note
[303 accent experiment]: instruments/wavegraph-303/src/envelopes.rs

## Performance Instructions

These are instructions about how to optimize the applications and their upstream
crates.

### DJ playback performance

For every change that can affect `wavegraph-dj` during playback, benchmark
the base and candidate release builds and report both results with the patch
or PR. This includes rendering, input, transport, audio, background loading
and analysis, and dependencies on those paths. Use the
[two-deck playback benchmark](wavegraph-dj/PERFORMANCE.md).

Target one fresh frame per display refresh. On the fixed 60 Hz hardware
benchmark, require at least 99% of refreshes over the run, at least 57 new
frames in every rolling 60 refreshes, and no frame held for more than two
refreshes. Each scale and run must pass independently. Report FPS, frame
intervals, missed refreshes, and any audio or input stalls. Check visual
timing against the audio transport when either path changes.

Require passing hardware runs for performance signoff before merging.
Investigate a repeatable slowdown even above the floor. Report
software-renderer or submission-only results under their own names and
mark missing hardware evidence unverified.

### Graphics rendering performance

Keep graphics CPU time proportional to what changed. On GPU-backed targets,
keep reusable artwork and buffers on the GPU. Use GPU transforms, sampling,
and compositing for repeated draws. Reuse allocations and upload only changed
data. A moving meter, scope, or playhead should update independently of the
faceplate beneath it. On embedded displays, redraw only the affected regions.
Let an idle UI sleep.

Choose retained mode for artwork that survives many frames while its position,
clip, or a small overlay changes. A stationary GPUI overview can replay cached
scene primitives beneath its playhead. For a scrolling waveform, keep bounded
strips in track coordinates and move the visible strips under the cursor.
Keep cheap, changing primitives such as the cursor itself in the frame draw.
The [graphics design notes](wavegraph-ui/DESIGN.md#keep-layout-off-the-playback-path)
describe how WG-338 applies the same split to faceplates and live controls.

During a window resize or divider drag, preserve each Scaled panel’s authored
layout. Transform its cached artwork on the GPU and use the inverse transform
for hit testing. Reflow only the Responsive groups whose constraints changed.
A cached list of vector commands still costs CPU if every resize replays every
path and glyph. Keep presenting frames and updating live controls throughout
the drag. Refresh affected artwork when its content or presentation changes,
and redraw at native resolution once the size settles.

When changing a rendering hot path, compare release builds before and after
using the same interaction, backend, and pixel density. For WG-338, exercise
continuous resizing at 1× and 2× with playback running and stopped. Check p99
CPU draw-and-submit time with --timings, frame delivery during the drag, and
final sharpness and hit-target alignment.

Give each retained layer an owner, a lifetime, and explicit invalidation rules.
Key it by the source content actually drawn and the presentation that affects
its pixels, including resolution and color. A tempo change, knob movement, or
sequencer edit should refresh only the regions that display it. Keep playback
position out of the key when it only places the artwork. For progressive
data, refresh the strips that overlap new samples and any neighbors that use
those samples at an edge.

Bound scrolling caches to the viewport and any deliberate prefetch margin.
Drop a deck's cache when its track is replaced.

Count path builds, rasterizations, or uploads alongside CPU draw and submit
time during playback and live resize. Verify that moving an overlay reuses
its backdrop and that scrolling prepares only newly exposed or changed
content. Compare settled frames at 1× and 2× and check seeks, partial
analysis, and track boundaries for stale pixels, seams, or misaligned input.

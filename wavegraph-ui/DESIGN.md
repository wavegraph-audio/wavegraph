# Designing a WaveGraph instrument

Start with the control a producer will reach for while the instrument is
playing. On a 303 that might be cutoff. It should still be easy to find in
a folded rack, on a phone held sideways, or beside a sixteen-step editor
on a large display. Give those views one instrument state and as many
presentations as the instrument needs.

## Give the instrument a face

Use Ableton Live's brutalist minimalism as the foundation. Draw clean vector
shapes, group controls by musical function, and make a playing step easy to
pick out at a glance. Borrow the playful hardware identity of Propellerhead's
ReBirth and Reason. A silver faceplate, a familiar knob order and red step
lights can carry the character of a 303 even after its keyboard folds away.
Skip literal flourishes such as animated patch cables. **When in doubt, favor
color.** [1, 2]

**Color should never be necessary to understand the interface.** Pair
color with text, shape, or position. In DJFM, an A or B beside each
track title identifies the deck, a solid triangle shows focus, and
an underline marks playback. All three cues work in grayscale.

Live's Device View and Reason's rack both let a producer fold a device to
make room for another. In WaveGraph, decide which actions still belong on the
strip. A pattern selector and a cutoff knob can be enough to play a bass
line while a different instrument has the full editor. Folding is a change
of presentation. Playback and parameter values carry through it. [1, 3]

## Make controls discoverable

Don Norman calls signifiers "perceptible signals of what can be done."
He recommends pairing words with familiar visual cues so a person can
tell both what action is possible and where to take it. [27, 28]

On a transport, join Play and Record in one bezel. Round the outside
corners and give the keys a straight seam where they meet. Mark Record
with the familiar circle and light it while recording. Give a two-position
switch a labeled lamp for each position. Center the keys, displays, and
labels in a rack row on one horizontal axis. Keep short labels beside the
controls they name. If a routine action needs a paragraph on the
faceplate, revisit the control's name, placement, and feedback. Put
longer explanations in help where a musician can open them on demand.

## Carry the rack from one display to another

WG-338, WaveGraph FM-1 and WaveGraph VIBEFM use one visual vocabulary.
Choose a surface by asking **what the producer is editing**. Cutoff, an
amplitude envelope and the instrument's pattern belong to its faceplate.
A fader, send, or insert belongs to the mixer. WG-338 places a charcoal mixer
strip beside each instrument and its effects shelf directly underneath.
The channel number and instrument name identify the signal being edited.
Device pickers, panel guides and the FM-1's song-wide JAM and tempo pages
also belong to the host.

The startup marks have one deliberate hardware-specific detail. On FM-1,
pair the green WaveGraph wordmark with the original pink `FM-1` brush
lettering. Its slanted strokes and pale pink highlights recall the 1980s
Roland instruments in the rack. Use the supplied model artwork so those
letterforms survive at LCD resolution. On WG-338, set both lines in green.

### Rack controls

Use the colors in `wavegraph_ui::palette::rack`. Lay device groups on
`PLATE` against `BACK`. Use `TEXT` for names and values, `MUTED` for
units and hints, and `EDGE` for control outlines and idle buttons. Put
the identifying color on the dial pointer, fader travel, section rule
or enabled key. Carry it through to the same control on a different page.

| Control or state | Color | Where to look |
| --- | --- | --- |
| Level, enable and navigation | Mint (`LEVEL`) | Channel fader, output, selected rack tab or picker row |
| Reverb | Light blue (`REVERB`) | Channel send and shared return |
| Delay | Lavender (`DELAY`) | Channel send, shared return and Beat FX Echo |
| EQ and other Beat FX | Ochre (`EQ`) | EQ controls, flanger, slicer and pattern filter |
| Dynamics | Coral (`DYNAMICS`) | Compressor, limiter and gain reduction |
| Channel inserts | Ochre for slot 1, coral for slot 2 | The slot keeps its color when its assigned effect changes |
| Playback and signal level | Lime (`LIVE`), amber (`HOT`), red (`PEAK`) | Running step, upper meter range and peak |

Keep **focus, enable and playback** legible independently. In the FM-1
mixer a rule beside the channel number shows where the encoders will act.
The ON/OFF key says whether the channel passes audio. The meter shows what
is sounding. On a step grid, a lit lens marks a programmed hit and an
underline can pass beneath an empty step. Pair color with text, position
or shape so each state is still identifiable on a small display.

### Instrument panels

| Instrument | Keep across presentations |
| --- | --- |
| 303 | Silver face, graphite type, silver dial caps with black pointers, red lamps and a coral trace on dark glass. [22] |
| 808 | Charcoal face, warm white type, four groups of red, orange, yellow and cream step keys, amber lamps. [23] |
| 909 | Ivory face, graphite type, gray keys with orange lamps and a lighter reflection in each lens. [24] |
| Monosynth / Polysynth | Group the VCF and VCO sliders on a neutral chassis. Give the caps index lines and the rails printed graduations. One gate lamp or four voice lamps distinguish the SH-101 and SH-01A arrangements. [13, 14] |
| Hoover | Pair an Alpha Juno tone dial and LCD with a compact PG-300 programmer. Give the envelope times and levels faders, and give the discrete DCO and high-pass choices switches with visible stops. [16, 17] |
| FM Synth | Pair the DX7's brown panel and green membrane legends with vertical data-entry faders. Draw the actual two-operator route, including the modulator's feedback loop. [18] |
| Super Saw | Use the JP-8080's blue panel, filter sliders, rotary OSC 1 controls and separate envelope faders. Cutoff and resonance are a pair, as are detune and mix. [19] |
| Wavetable | Use the Microwave I's red data wheel, green readout and parameter matrix. The wheel follows the edit cursor. A separate frame indicator follows the sounding voice. [20] |
| Sampler | Put the four lettered Emulator II performance sliders under a two-line sample display. Keep the printed A–D positions as the FM-1 encoders change jobs between playback and region editing. [21] |

Start a faceplate by checking the engine's instrument guide, a straight-on
photograph and the panel diagram. Find the gesture that gives that machine
its character. On the Microwave the red wheel follows the edit cursor. [15]
On the JP-8080 a producer can read the filter and oscillator settings side
by side. Preserve that difference when bringing both onto four encoders.

Draw the moving part from the stored parameter. Clockwise raises a fader
or advances a pointer or switch through its detents. Space logarithmic
times by encoder steps so a short attack has some travel. Print the exact
time, ratio, pitch or frequency beside it when a producer might want to
recall the setting. A program number, tempo or waveform frame also has a
useful literal reading. Give playback its own indicator when it can move
independently of the control.

Group direct encoders with the material of the faceplate. On the FM-1's 303,
one silver plate holds the four numbered dials. A continuous graphite rail
carries their names in pale lettering, from Cutoff on the left to Decay on the
right. Tuning and Accent sit outside it. A thin seam catches the light above
the brighter lower panel. The rail stays readable as edit focus and sequencer
automation move independently.

Define an instrument's colors in its own crate by implementing
`wavegraph_ui::Colorable` under its optional `ui` feature. Hosts
can read `Tb303::COLOR_SCHEME` with the trait in scope, before creating
a voice. Use the shared faceplates, dial colors, drum lamps and scope colors
from `wavegraph_ui::palette` where they match the instrument. Keep display
choices such as LCD redraw width or a second channel's trace tint in the host.
The JP-8080 blue panel and the sampler's green LCD
are part of their identities. The Monosynth and Polysynth use the rack's
neutral chassis around a green phosphor scope. Keep legends readable on
each material. A bright lamp on dark glass and a small printed legend on
silver can call for different shades of the same hue.

Adapt the arrangement to the controls within reach. The FM-1 groups
303 knobs around its encoders, VIBEFM labels its four direct controls
across the top, and WG-338 fits the instrument into a rack row. Preserve
the model lettering, parameter names, knob direction and indication of
the current value. Put the channel or model where the eye first enters
the panel, keep readouts beside their controls, and give host actions
their own strip when they share space with an instrument.

The palette stores opaque sRGB as `0xRRGGBB`. Embedded renderers use
`wavegraph_ui::embedded::rgb565` to quantize at the display boundary.
Review at native size with a quiet signal as well as a playing pattern.
Check fine legends, off lamps, knob pointers and the focused row on the
actual background. On a strip-rendered display, restore that same surface
when a pointer moves, a meter falls or a picker closes.

## Choose what fits

The host supplies a rectangle in logical units. Size the instrument for that
rectangle, which might be a rack row, the usable area inside a phone's safe
insets, or a fixed hardware display. A dirty strip on the FM-1 is a painting
region within the panel. The full panel still determines the layout.

Declare each role with `Presentation::new(role, min_width, min_height)`.
Set the minima from readable labels and usable input targets. Put roles in
preference order. `select_presentation` returns the first role that fits
**both** dimensions. If none fits, the host can offer a smaller control group
or navigation to an editor. A child group can make the same decision inside
its own rectangle.

An artist can draw a family of faceplates for one instrument. Choose the
artwork and controls for each role deliberately. A desktop editor might
show a keyboard and step grid, a phone view might put cutoff under a
thumb, and the FM-1 can group parameters around its physical encoders.
Keep the colors, knob order and parameter bindings that identify the
instrument. Each view has its own readable minimum and authored proportions.
The 303 SVG example demonstrates a six-dial landscape editor, a four-dial
phone portrait, a six-dial 240 × 240 panel and a two-dial rack strip.

## Two ways to use a rectangle

The parent offers a rectangle. The component's `Layout` implementation
returns its local size and the transform into that rectangle. A container
can choose either policy for each child.

- **Scaled.** Give an authored faceplate a design width and height. Fit it
  with one zoom factor, the smaller of the available width and height
  ratios, and center it on both axes. Its labels, dials, pointers and hit
  targets keep their proportions. The surrounding frame takes up any
  difference in aspect ratio. WG-338 uses this policy for all four instruments.
- **Responsive.** Give a group the offered width and height. Declare a row
  or column of fixed and flexible spans. A fixed span acts as a strut.
  A flexible span acts as a spring with a minimum and a share of spare
  space. Either can describe a margin or a control. Two equal spring
  margins center a fixed button. Shrinking the parent retraces the same
  allocation down to the minima. Interface Builder exposed this choice
  for a view's dimensions and margins through its autoresizing mask. [12]

WG-338 composes the two. A wide window buys the master scope and stereo
meters more horizontal resolution. They divide the extra header width
two to one. The top of the left meter and the bottom of the right meter
line up with the scope glass, even when the pair moves into its own row.
The source switch sits above the transport keys. The song position and loop
locators sit alongside them. Each channel mixer fills the space beside its instrument.
The full-height pattern bank shares spare height between the keys and the
footer that holds the loop counter. The channel fader and meter span the
mixer above two equal send controls. The gate sequencers sit underneath
their effects, and the master bus spans the rack.
Both policies work with explicit Rust values and fixed-size arrays.

## Compose the rack as a page

A studio rack uses a common unit of height. A drum machine may span more
units than a bass line. Give every panel in a row the full slot height so
the instrument, pattern bank, and mixer share their top and bottom edges.
Leave a thin, uniform seam between panels. When the rack widens, extend
the channel mixer to the rail and give its fader the extra travel.

Think of the rack as a page in PageMaker. Each instrument occupies a frame
on the page. Dragging a frame edge changes the composition. Fitting the page
in a larger window magnifies the composition the producer already made.
WG-338 centers that page and draws its lettering, dials and grid lines at
the new display resolution. A single scale preserves their proportions,
and its inverse maps the pointer back to the same controls. InDesign's
*Fit Page in Window* illustrates the viewing operation. [9, 10]

Moving a divider enlarges one frame and reduces its neighbor. Each
instrument fits its entire chosen faceplate inside the new frame. The
diameter of a 303 dial changes in the same proportion as the width of
its keys and the distance to its legend. When width limits further
growth, leave room above and below the faceplate. Drawing its paths at
the output resolution keeps the lettering and outlines sharp. [7, 8]

**Measure the controls in each presentation.** At the available logical
width, work out how many rows each group occupies. Sixteen step buttons
in one row cost one row of height. A second row adds its own button height
and spacing. For groups placed side by side, take the height of the tallest
group. Include room for legends, hit targets and the gaps between groups.
Do this before assigning the frames, so the choice to hide controls cannot
feed back into the weight calculation during the same layout.

Each editor reports two heights. Its **minimum** is the smallest frame in
which the visible controls can be played. Its **preferred height** gives
them their normal spacing and supplies the initial weight. A presentation
with a requirement its ordinary measurement cannot express may raise its
minimum with `SizeRequest::with_minimum`. That request is a hard floor
for this presentation. For example, a future editor could reserve enough
height to read two traces against the same scale. A larger preferred
height is enough when extra space is simply desirable. The factory
instruments use their measured sizes directly.

**Allocate the frames together.** Reserve space for transport, footer,
gutters, folded strips and the shared drum ruler. Divide the available
editor height in proportion to the weights, as with fractional tracks in
a typeset grid. If a share falls below an editor's minimum, give it that
minimum and divide the remaining height among the other editors. Repeat
until the frames fit. Equal weights yield equal frame heights whenever
both minima permit. `layout::arrange_split` reports an infeasible budget
if the minima themselves cannot fit. [11]

In the factory rack a 303 prefers 118 logical units for its dial row,
keyboard and margins. The 909 grid prefers 178 for six lanes and their
margins. The 808 and 909 share the larger drum preference, giving the
rack weights of 118, 118, 178 and 178. Of the 554 units available for
editors, each 303 gets about 110 and each drum machine about 167. The
four-lane 808 and six-lane 909 keep their individual playable minima.
Drag the grip below the second 303 downward and the 808 gives it room
until the 808 reaches its own minimum. Drag another gutter width
(8 rack units) and the 808 folds into a strip. The second 303 receives
the released space. Reverse the gesture before releasing to recover the
earlier split, or reopen the strip with its triangle. Intervening strips
keep their height and the other editors keep their allocation.

**Fold individual instruments and effects shelves.** The full 303 exposes
pitch keys and a step editor. Its performance strip keeps the knobs, pattern
bank, and running overview. Each bank contains its editable step count.
Each channel fader sits above its two sends on either presentation. Track
effects shelves start folded and open independently.
Resizing zooms the composition the musician chose, including on a small screen.

### Fixed controls and foldable groups

Flutter describes how constraints flow from a parent to its children and the
parent places them. SwiftUI's `ViewThatFits` tries presentations in preference
order. Linebender's Xilem/Masonry flex layout establishes each child's starting
size and distributes spare space by weight. WaveGraph takes one further
step. **A successful row or column covers the entire assigned axis.** [4, 5, 6]

Use `layout::arrange` for groups that offer discrete presentations and
priorities for spare space. The horizontal controls and time axis of
WG-338 are one example. Declare the tracks and let the resolver calculate
their edges.

1. Reserve minima first. Use `Track::fixed` for controls or gaps with a
   known extent, `Track::flex` for a minimum that can grow, and
   `Track::foldable` for an editor with compact and expanded sizes.
2. Offer expansion to the preferred track first, then to the others in
   declaration order. The preferred index changes who gets first claim,
   while the visual order stays the same. Store a manual fold as a user
   preference and declare a fixed strip until the producer opens it again.
3. Declare shared chrome with `Track::header`. Two drum grids can reference
   the same ruler by track index. Opening either grid pays for it once.
   With both grids folded, its extent is zero.
4. Assign surplus with `Growth::new(priority, weight)`. Only the highest
   eligible priority with positive weight grows. Within it, a weight of two
   gets twice the extra space of a weight of one. A compact foldable track
   keeps its strip size. Give the all-folded layout a flexible receiver,
   such as a scope.
5. Use the returned `Slot` boundaries directly. Each end is the next start,
   and the last end is the parent's extent, even at fractional display
   scales. If the minima exceed the budget or surplus has nowhere to go,
   `arrange` returns `None`. Choose another presentation or revise the
   declaration so every supported size has a layout.

In this sequencer, the scope uses the height released by folding the step
editor. The editor needs 100 units to open, including the ruler and the
scope's minimum.

```rust
use wavegraph_ui::layout::{Growth, Track, arrange};

let rows = [
    Track::header(12),
    Track::foldable(24, 72, Growth::new(1, 1), Some(0)),
    Track::flex(16, Growth::new(0, 1)),
];

let [ruler, steps, scope] = arrange(99.5, &rows, None).expect("compact editor fits");
assert!(!steps.expanded);
assert_eq!([ruler.extent(), steps.extent(), scope.extent()], [0., 24., 75.5]);

let [ruler, steps, scope] = arrange(120., &rows, None).expect("expanded editor fits");
assert!(steps.expanded);
assert_eq!([ruler.extent(), steps.extent(), scope.extent()], [12., 92., 16.]);
```

## Keep the instruments in sync

Design the rack for someone listening to the whole pattern. A producer
following a 303 accent against the 909 kick should be able to glance from
one to the other and keep their place in the bar. Give each faceplate its
own character. Give the instruments one transport and draw their playheads
from the same playback snapshot. Each playhead can then show the correct
step in its own clip, even when the clips have different lengths.

At the factory size, align the drum lanes under a common ruler and the
pattern banks in one column. If a deliberate divider edit gives the two
drums different horizontal scales, WG-338 puts two labeled counts in the
same ruler lane, each aligned with its own grid. In either case the 909
kick and the 303 accent still show where they land in the bar.

## Keep layout off the playback path

Resolve geometry when the allocation, available roles or sizing preference
changes. Both policies require only `core` and use fixed-size storage.
The responsive axis takes a linear pass over each stage. The weighted
split may revisit its handful of panes as they reach their minima.
A host with physical encoders
can choose its presentation once and keep the controls aligned with them.

Cache the resolved spans. Paint from them and use the inverse of the same
`PanelTransform` for pointer input. WG-338 retains each static faceplate's
vector commands in its authored coordinates. During a window resize the GPU
scales the cached rack image. If the master bus reflows, the renderer paints
its new layout and samples each instrument from its rectangle in the cache.
The renderer replays the vectors at the final resolution once resizing settles.
The instrument supplies new artwork when its presentation or content changes.

WebRender retains a tree of pictures built from drawing commands. Its
picture cache reuses rasterized tiles across frames. Each tile tracks the
primitives, images, and transforms that affect it, so WebRender can repaint
just the damaged rectangle within it. [25, 26]

WG-338 uses faceplate and control bounds to decide what to repaint.
An edit to one pattern can reuse the other instruments' pixels. Keep control
positions and readouts independently refreshable so a tempo click or a fader
drag can update its own area.
During playback the GPU reuses the cached rack image while playheads, meters,
and scopes follow the audio engine.
A transport tick needs fresh playback data. It can reuse the existing layout.

WaveGraph DJ has two views of the same audio. The [deck overview](../wavegraph-dj/src/ui/deck.rs)
keeps its full-track trace while the playhead moves above it. Its height stays
fixed so the DJ can find a transition even with that channel turned down.
The [detail lanes](../wavegraph-dj/src/ui/stack/strips.rs) scroll beneath a
fixed cursor. Both renderers keep strips in audio-frame coordinates, select a
peak resolution from the physical viewport, and place strips using the same
transport snapshot as the overview. A channel volume edit scales the trace
about its centerline. Cue flags and the grid use the original lane bounds.

Spectrum belongs to the track. The analysis worker measures three band levels
per time bin. Both decks use the same palette so a recording has the same
visual landmarks on either deck. GPUI caches the colored pixels. The
experimental [mesh](../wavegraph-dj/src/ui/stack/mesh.rs) retains the upper
and lower vertices for each bin, with the same color on each pair. Neighboring
strips share an endpoint. Seeking evicts strips outside the new viewport,
and advancing analysis replaces the affected tail. Volume and playhead changes
are draw parameters and do not invalidate the vertex buffers.

Use `Painter` for common controls and `PathPainter` for custom vector outlines.
Moves, lines, quadratic and cubic curves, and closes map to Pathfinder's
`Path2D`, Linebender's `kurbo::PathEl`, and SVG paths. That lets a desktop GPU
or an SVG backend paint the same geometry. Each host owns clipping, caching
and frame scheduling. [7, 8, 9]

## Examples and sources

- [Responsive 303](examples/responsive_303.rs) shows role selection and stable
  control bindings. Run `cargo run -p wavegraph-ui --example responsive_303 -- 390 844`
  from the repository to write a portrait panel as SVG.
- [WG-338 rack layout](../wg338/src/panel/layout.rs) shows both axes of a
  playable rack. The [layout tests](tests/linear_layout.rs) exercise folding,
  shared headers, weighted growth and fractional boundaries.

1. Ableton, [Working with Instruments and Effects](https://www.ableton.com/en/live-manual/12/working-with-instruments-and-effects/).
2. Reason Studios, [the origins of ReBirth and Reason](https://www.reasonstudios.com/about).
3. Reason Operation Manual, [Working with the Rack](https://docs.reasonstudios.com/reason13/working-with-the-rack).
4. Flutter, [Understanding constraints](https://docs.flutter.dev/ui/layout/constraints).
5. Apple, [SwiftUI ViewThatFits](https://developer.apple.com/documentation/swiftui/viewthatfits).
6. Linebender, [Xilem/Masonry flex layout](https://docs.rs/xilem_masonry/latest/xilem_masonry/view/fn.flex.html).
7. Pathfinder, [Canvas and Path2D](https://docs.rs/pathfinder_canvas/latest/pathfinder_canvas/).
8. Linebender, [Kurbo path elements](https://docs.rs/kurbo/latest/kurbo/enum.PathEl.html).
9. W3C, [SVG 2 paths](https://www.w3.org/TR/SVG2/paths.html).
10. Adobe, [InDesign zoom and view controls](https://helpx.adobe.com/indesign/desktop/get-started/settings-and-preferences/zoom-and-view-options.html).
11. Typst, [Fractional space in a layout](https://typst.app/docs/reference/layout/fraction/).
12. Apple, [Cocoa View Programming Guide, resizing subviews](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CocoaViewsGuide/WorkingWithAViewHierarchy/WorkingWithAViewHierarchy.html).
13. Roland, [SH-101 owner's manual, front panel and patch sheets](https://synthfool.com/docs/Roland/SH_Series/Roland%20SH-101%20Owners%20%26%20Service%20Manuals.pdf).
14. Roland, [SH-01A panel photographs and voice modes](https://www.roland.com/us/products/sh-01a/).
15. WaveGraph, [Wavetable panel and scan controls](../wavegraph-fm1/README.md#wavetable).
16. Roland, [Alpha Juno-2 owner's manual](https://cdn.roland.com/assets/media/pdf/JUNO-2_OM.pdf).
17. Roland, [PG-300 programmer panel](https://cdn.roland.com/assets/media/pdf/PG-300_OM.pdf).
18. Yamaha Design Laboratory, [DX7 photographs and designer's commentary](https://www.yamaha.com/en/tech-design/design/insights/id_009/).
19. Roland, [JP-8080 owner's manual, oscillator and filter panels](https://static.roland.com/assets/media/pdf/JP-8080_OM.pdf).
20. Waldorf, [Microwave 1 and its original hardware interface](https://waldorfmusic.com/microwave-1/).
21. E-mu Systems, [Emulator II owner's manual, realtime controls](https://www.theemus.com/documentation/emulatorii/Emulator_II_Manual.pdf).
22. Roland, [TB-303 owner's manual and panel drawings](https://cdn.roland.com/assets/media/pdf/TB-303_OM.pdf).
23. Roland, [TR-808 front-panel photographs](https://www.roland.com/global/promos/roland_tr-808/).
24. Roland, [TR-909 front-panel photographs](https://www.roland.com/global/promos/roland_tr-909/).
25. Mozilla Gfx Team, [WebRender: Picture Caching](https://mozillagfx.wordpress.com/2018/11/02/webrender-picture-caching/).
26. WebRender, [Picture caching and invalidation](https://doc.servo.org/webrender/picture/#picture-caching).
27. Don Norman, [Preface to the revised edition of *The Design of Everyday Things*](https://jnd.org/preface-design-of-everyday-things-revised-edition/).
28. Don Norman, [Affordances and Design](https://jnd.org/affordances-and-design/).

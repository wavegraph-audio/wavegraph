# wavegraph-ui

[![crates.io][crate-badge]][crate]
[![docs.rs][docs-badge]][docs]
[![Build status][ci-badge]][ci]
[![Project Chat][chat-image]][chat-link]

Allocation-free instrument controls for WaveGraph. The FM-1 uses the shared
dial for its 303 faceplate and the same 17-position pointer sweep for its mixer
knobs. The rectangular `Led` draws the rim, lens and optional bright core
used by the FM-1 and WG-338 drum machines. A host supplies the panel layout,
colors and scale. Enable an instrument's `ui` feature and import
`Colorable` to read its panel, selection and scope colors through
`InstrumentType::COLOR_SCHEME`. The `palette` module supplies the WG-338,
FM-1 and VIBEFM faceplates, scope glass and rack control colors. See the
[instrument design guide](https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ui/DESIGN.md#carry-the-rack-from-one-display-to-another)
for conventions shared by the three apps.

Implement `Painter` to receive filled rectangles, filled circles and line
strokes in drawing order. `Paint<P>` lets a control draw through a concrete
painter with static dispatch. The default build uses only `core`. For an
example vector backend, render the 303 dial at double size:

```sh
cargo run -p wavegraph-ui --example svg > dial.svg
```

## Use a drawing backend

Enable the feature for the surface your app already owns.

| Feature | Backend crate in `wavegraph_ui` | Where to paint |
| --- | --- | --- |
| `embedded-graphics` | `embedded_graphics` | Wrap a display or dirty strip in `Embedded::new`. |
| `gpui` | `gpui` | In a canvas paint callback, pass the window and canvas bounds to `GpuiPainter::new`. |
| `vello-cpu` | `vello_cpu` | Pass a software `RenderContext` to `VelloPainter::new`, then render into an RGBA `Pixmap`. |
| `vello-gpu` | `vello_gpu`, `vello_cpu` | Pass a GPU `Scene` to the same painter for accelerated presentation. |

Pass the resulting painter to a control's `paint` method. Both desktop
backends also implement `PathPainter` for custom vector artwork. The app
owns its event loop, window or display, and decides when to repaint. GPUI
apps can select their window system through `gpui_platform`, as WaveGraph
DJ does. When using GPUI 0.3 macros such as `actions!`, include a direct
`gpui` dependency so their generated paths resolve.

The `vello-cpu` feature runs on headless hosts without WGPU.
`vello-gpu` includes the CPU renderer, so an app can choose its target
at startup and share its control drawing code. WG-338 selects Metal,
Vulkan, and DX12 through the `wgpu` crate.

A workspace app can ship a CPU-only build by default and opt in to GPU
presentation with `cargo build --features gpu`.

```toml
[dependencies]
wavegraph-ui = { workspace = true, features = ["vello-cpu"] }

[features]
gpu = ["wavegraph-ui/vello-gpu"]
```

The portable controls and embedded backend support Rust 1.88. WG-338
uses Vello and targets Rust 1.95. WaveGraph DJ uses GPUI and requires
Rust 1.101 for its audio decoders.

## Responsive instrument panels

Give each instrument one musical state and several **presentations**. A folded
303 might show its silver nameplate, cutoff and resonance. A performance view
can add envelope modulation and decay. A wide editor can also expose accent
and tuning. Across those views, a cutoff gesture still addresses the same
parameter, and the knob still looks like it belongs to the same instrument.

- **Measure the space the host assigns.** Give each presentation a minimum
  usable width and height in logical units. Size it for its labels and input
  targets. A touch host can reserve larger targets or offer fewer roles.
  On iOS, use the space left after safe areas and host chrome. On the FM-1,
  use the full panel allocation even when painting a single dirty strip.
- **Choose a layout policy per component.** `Scaled` fits an authored faceplate
  with one uniform transform. `Responsive` accepts the offered size and can
  divide a row or column into fixed and flexible spans. Both implement
  `layout::Layout`. Use `select_presentation` for alternative sets of controls.
  A rack can coordinate this choice for all its instruments.
- **Keep deliberate folds separate from automatic fits.** The host can offer
  just the folded role when a producer tucks a device away. Remember this
  preference through resizes. If no offered role fits, the selector returns
  `None`. The host can offer navigation to a larger editor.
- **Use one layout for drawing and input.** Bind each visible control's bounds
  to an instrument instance and its parameter or action. The same binding
  follows a control across rows, columns and views. `Rect::row` and `column`
  partition odd sizes without gaps.
  `layout::PanelTransform` maps logical coordinates to the surface and maps
  pointer coordinates back. Recompute geometry when the allocation changes.
- **Let the audio output drive visual time.** In WG-338 the faceplate is
  cached. A presented frame reads the latest output snapshot for transport,
  playheads and meters. During a resize the GPU scales the cached instruments
  while the master bus adapts to the available space.
  Playback and parameter edits continue through the audio host.

The `responsive_303` example renders one parameter snapshot with stable MIDI
CC identifiers. Open the resulting SVGs in a browser to see the same instrument
in a rack strip, a portrait pane, a landscape pane and an FM-1-sized panel.

```sh
cargo run -p wavegraph-ui --example responsive_303 -- 844 44 > strip.svg
cargo run -p wavegraph-ui --example responsive_303 -- 390 844 > portrait.svg
cargo run -p wavegraph-ui --example responsive_303 -- 844 390 > landscape.svg
cargo run -p wavegraph-ui --example responsive_303 -- 240 240 > square.svg
```

### Allocating a rack

`layout::arrange` fills a row or column. Declare fixed controls, foldable
editors and a flexible receiver for the space they free. Every successful
layout covers the complete axis, including at fractional display sizes.
The same array of spans drives painting and hit testing.

```rust
use wavegraph_ui::layout::{Growth, Track, arrange};

// A touch instrument with a transport, a foldable step editor and a scope.
let tracks = [
    Track::fixed(32),
    Track::foldable(24, 96, Growth::new(1, 1), None),
    Track::flex(16, Growth::new(0, 1)),
];
let [_, editor, scope] = arrange(100., &tracks, None).expect("compact panel fits");
assert!(!editor.expanded);
assert_eq!((scope.start, scope.end), (56., 100.));
let [_, editor, scope] = arrange(200., &tracks, None).expect("editor fits");
assert!(editor.expanded);
assert_eq!((editor.extent(), scope.extent()), (152., 16.));
```

For user-adjustable dividers, measure each presentation's minimum and
preferred size. Use the preferred size as its initial weight in
`layout::arrange_split`. The panes share the available extent in that
proportion. A pane that reaches its minimum keeps it while the others
divide the remaining space. `layout::drag_split` updates the weights of
two panes from their sizes at pointer-down. WG-338 remembers these weights
through window zooms and switches to compact strips as a rack. A
presentation may request an exception with `SizeRequest::keep_open_at`, and
the rack grants it only if its remaining width and height allow it. Both
layout functions work on fixed-size arrays and require only `core`.

### Vector backends

`Painter` covers ordinary controls with rectangles, circles and lines. For a
custom outline, a `PathPainter` accepts a borrowed slice of moves, lines,
quadratic and cubic Béziers, and closes. A backend can fill or stroke the
outline. This vocabulary maps directly to Pathfinder's `Path2D`, Linebender's
`kurbo::PathEl`, and SVG path data. WG-338 sends paths to Vello GPU. The SVG
example writes paths and groups knobs by parameter ID, which also gives a
browser host a place to attach styles and input. Clipping, caching and frame
scheduling belong to the host.
[Pathfinder paths](https://docs.rs/pathfinder_canvas/0.5.0/pathfinder_canvas/struct.Path2D.html) ·
[Kurbo path elements](https://docs.rs/kurbo/latest/kurbo/enum.PathEl.html) ·
[SVG path commands](https://developer.mozilla.org/en-US/docs/Web/SVG/Reference/Attribute/d)

## Embedded graphics

Enable the `embedded-graphics` feature to draw into a `DrawTarget`. Pass the
current strip or clipped target to `Embedded::new`. Use `target_mut()` to
draw native labels or decorations between shared controls. The host decides
which regions need repainting and when to transfer pixels to the display.

Every `NativePainter` lends a `Surface` with the painter's color and error
types. A panel can clear the background and lay out controls using the target's
reported bounds. On the FM-1 the band reports the whole panel, so the dial
keeps its position across dirty-strip repaints. An SVG surface reports its
viewBox and also gives native code access to its writer.

The VIBEFM 303 has a fixed 480 × 320 allocation and its four dials line up
with the host's encoder columns. A hardware host can pick its presentation
once and keep the physical control mapping throughout playback.

Here `prepare_panel` works with either backend. The separate `draw_native`
helper asks for a `DrawTarget` so it can draw an `embedded-graphics` shape.

```rust
# #[cfg(feature = "embedded-graphics")] {
use wavegraph_ui::embedded_graphics::{
    geometry::Point as EgPoint,
    mock_display::MockDisplay,
    pixelcolor::{Rgb565, RgbColor},
    prelude::{DrawTarget, Drawable, Pixel},
};
use wavegraph_ui::{Dial, NativePainter, Paint, Point, Surface, dial_pointer, embedded::{Embedded, tb303}};

fn prepare_panel<P: NativePainter>(panel: &mut P, background: P::Color) -> Result<Point, P::Error> {
    let surface = panel.target_mut();
    surface.clear(background)?;
    Ok(surface.bounds().center())
}

fn draw_native<P, D, S>(panel: &mut P, shape: &S) -> Result<S::Output, P::Error>
where
    P: NativePainter<Target = D>,
    D: DrawTarget<Color = P::Color, Error = P::Error>,
    S: Drawable<Color = P::Color>,
{
    shape.draw(panel.target_mut())
}

let mut target = MockDisplay::<Rgb565>::new();
target.set_allow_overdraw(true);
let mut panel = Embedded::new(&mut target);
let dial = Dial {
    center: prepare_panel(&mut panel, tb303::METAL)?,
    scale: 1,
    pointer: dial_pointer(64, 127),
    colors: tb303::DIAL,
};
dial.paint(&mut panel)?;
draw_native(&mut panel, &Pixel(EgPoint::new(40, 24), Rgb565::RED))?;
# assert_eq!(target.get_pixel(EgPoint::new(40, 24)), Some(Rgb565::RED));
# }
# Ok::<(), core::convert::Infallible>(())
```

## Panel lettering

The `lettering` module exposes the same two-bit glyphs and model marks used by
the FM-1. `LEGEND`, `HEADING` and `GRID` cover printable ASCII. A glyph or
wordmark can be sampled at native size or drawn at an integer scale by passing
a rectangle callback to `Mask::draw_scaled`. The callback receives ink coverage
from 1 to 3, so an RGB565 framebuffer and a desktop renderer can each blend
with their own background.

The [packed assets and generator](https://github.com/wavegraph-audio/wavegraph/tree/main/wavegraph-ui/assets/panel-type)
use Matt McInerney's Orbitron Bold from
[theleagueof/orbitron at 13e6a52](https://github.com/theleagueof/orbitron/tree/13e6a5222aa6818d81c9acd27edd701a2d744152).
Standalone applications can use `lettering::FONT_LICENSE` to include
the font license.

## Oscilloscope capture

`TriggeredSweep<T, N>` collects a fixed-size window of signed samples starting
on a rising zero crossing. Pass it samples at the desired display rate. When
`push` returns a complete window, the caller can publish it to the display.
The sampler uses fixed storage and keeps running through silence or DC.

When a sweep contains more samples than the display has columns, use
`waveform_columns` to find the minimum and maximum in each column. A one-sample
drum transient is still visible after downsampling. The iterator borrows the
sweep and needs no allocation. The renderer chooses how to draw each pair.

```rust
use wavegraph_ui::waveform_columns;

let sweep = [0_i16, 24_000, 0, 0, -12_000, 0];
assert!(waveform_columns(&sweep, 2).eq([(0, 24_000), (-12_000, 0)]));
```

## License

The Rust code is licensed under either of

- [Apache License, Version 2.0][apache]
- [MIT License][mit]

at your option.

The [Orbitron masks](#panel-lettering) are distributed under the
[SIL Open Font License 1.1][ofl].

### Contribution

Unless you explicitly state otherwise, you license any contribution you
intentionally submit for inclusion in this work (as defined in the Apache-2.0
license) under both licenses above, without additional terms or conditions.

[crate-badge]: https://img.shields.io/crates/v/wavegraph-ui?logo=rust
[crate]: https://crates.io/crates/wavegraph-ui
[docs-badge]: https://docs.rs/wavegraph-ui/badge.svg
[docs]: https://docs.rs/wavegraph-ui/
[ci-badge]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-ui.yml/badge.svg?branch=main&event=push
[ci]: https://github.com/wavegraph-audio/wavegraph/actions/workflows/wavegraph-ui.yml
[chat-image]: https://img.shields.io/badge/discord-join_chat-blue.svg
[chat-link]: https://discord.gg/bq8NYQWzm5
[apache]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ui/LICENSE-APACHE
[mit]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ui/LICENSE-MIT
[ofl]: https://github.com/wavegraph-audio/wavegraph/blob/main/wavegraph-ui/assets/panel-type/OFL.txt

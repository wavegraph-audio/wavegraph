//! Scope and envelope pages for the FM-1 display.

use crate::overload::Severity;
use crate::{
    bass::{Control, Controls, Knob, envelope as bass_env, presets::PRESETS},
    capture::{HEIGHT, Trace, WIDTH},
    envelope::{EnvelopeControls, EnvelopeTarget},
    firmware::{Frame, Labels, Motion, Timing},
    instrument::{GuitarMode, Part},
    panel::{Channel, MemoryView, PresetRole, View, preset_feedback_visible},
    scope::{Damage, GRID, Palette, Pen, Sweep},
    sequencer::SeqPage,
};
use core::{
    future::{Future, poll_fn},
    ops::Range,
    pin::{Pin, pin},
    task::{Context, Poll},
};
use fm1_graphics::embedded_graphics::pixelcolor::{IntoStorage, raw::ToBytes};
use fm1_graphics::{Rgb565, WaveformStyle, palette};
use fm1_rticx::{
    bsp::{
        display::{Display, Error, SIZE},
        time::ticks,
    },
    time::Clock,
};
use static_cell::{ConstStaticCell, StaticCell};
use wavegraph_core::Preset as _;
use wavegraph_ui::{embedded::rgb565, palette::rack};
use wavegraph_voices::VoiceMode;

// Format through one capacity-erased writer. Each widget still owns its exact-sized buffer.
macro_rules! panel_format {
    ($capacity:literal; $($args:tt)*) => {{
        let mut text = heapless::String::<$capacity>::new();
        core::fmt::Write::write_fmt(text.as_mut_view(), format_args!($($args)*))
            .map(|()| text)
    }};
}

mod arp;
mod badge;
mod beat_fx;
mod channel_fx;
mod controls;
mod drums;
mod envelope_plot;
mod fm;
mod grid;
mod guitar;
mod help;
mod hoover;
mod jam;
mod jp8080;
mod keyboard;
mod lettering;
mod lfo;
mod polyphony;
mod reveal;
use grid::TextGrid;
mod master_fx;
mod microwave;
mod mixer;
mod outline;
mod sampler;
mod selector;
mod sequencer;
mod splash;
mod style;
use style::{InstrumentStyle, PanelColors};
mod tb303;
mod tr808;
mod viewport;
use viewport::{PanelDisplay, Viewport};

use envelope_plot::Plot;
use selector::{ChannelHud, Menu, Selector};

// The startup waveform uses the original green CRT.
const STYLE: WaveformStyle = style::waveform(&style::MONO);
const LANE_X: u16 = 42;
const LANE_TOPS: [u16; 3] = [64, 112, 160];
type Lane = Plot<{ bass_env::WIDTH }, { bass_env::HEIGHT as usize }>;

const BAND: usize = 8;
const DOT_X: u16 = SIZE - 10;
const DOT_Y: u16 = 4;
const DOT: [u8; 7] = [0x1c, 0x3e, 0x7f, 0x7f, 0x7f, 0x3e, 0x1c];
// The 11-by-6 outline fits below the dot and inside the swap frame.
const BATTERY_X: u16 = SIZE - outline::EDGE as u16 - 11;
const BATTERY_Y: u16 = DOT_Y + 7 + 1;
const BATTERY: [(u16, u16, u16, u16); 6] = [
    (0, 0, 9, 1),
    (0, 5, 9, 1),
    (0, 1, 1, 4),
    (8, 1, 1, 4),
    (9, 2, 2, 2),
    (2, 2, 2, 2),
];
fn lamp_color(lamp: Severity) -> Rgb565 {
    match lamp {
        Severity::Amber => Rgb565::new(31, 40, 0),
        Severity::Red => palette::RED,
    }
}

// Keep large panel DMA state machines out of paint_page's poll function.
// The combined function exceeds the pi32v2 conditional branch range.
#[inline(never)]
fn poll_page<F: Future>(page: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<F::Output> {
    page.poll(cx)
}

// Leave room for the phosphor halo at both limits of a partial-height plot.
fn fit_trace(trace: &Trace, rows: &Range<u16>) -> Trace {
    let span = rows.end - rows.start - 4;
    trace.map(|y| (rows.start + 2 + u16::from(y) * span / HEIGHT as u16) as u8)
}

fn paper(style: WaveformStyle, x: usize, y: usize) -> Rgb565 {
    if y == WIDTH / 2 {
        style.center
    } else if x.is_multiple_of(usize::from(GRID)) || y.is_multiple_of(usize::from(GRID)) {
        style.grid
    } else {
        style.background
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Page {
    Splash,
    Timing,
    Help,
    BeatFx(beat_fx::Panel),
    Clipboard(
        Channel,
        Part,
        crate::clipboard::Options,
        crate::clipboard::Status,
        bool,
    ),
    Scope(Channel, Part, VoiceMode, u8, bool),
    Arp(Channel, Part),
    VoiceMode(Channel, Part, VoiceMode, GuitarMode, MemoryView),
    Lfo(Channel, Part, crate::lfo::Controls),
    Fx(Channel, Part),
    MasterFx,
    Mixer,
    Sequencer(SeqPage, Channel, Part, u32),
    Envelope(Channel, Part, EnvelopeTarget, EnvelopeControls, bool, i16),
    GuitarEnvelope(Channel, wavegraph_guitar::Bend),
    HooverEnvelope(
        Channel,
        wavegraph_hoover::Patch,
        crate::instrument::HooverPage,
    ),
    BassEnvelope(Channel, Controls, Option<Control>, u8, u8),
    DrumEnvelope(Part, drums::Envelope),
}

pub(super) struct Screen {
    plot: &'static mut Plot<WIDTH, WIDTH>,
    lanes: &'static mut [Lane; 3],
    text: &'static mut TextGrid,
    strip: &'static mut [[u8; 2]; BAND * WIDTH],
    selector: &'static mut Selector,
    drums: drums::Panel,
    bass: tb303::Panel,
    jp: jp8080::Panel,
    wave: microwave::Panel,
    fm: fm::Panel,
    sampler: sampler::Panel,
    controls: controls::Strip,
    tempo: Option<u16>,
    keyboard: keyboard::Panel,
    mixer: mixer::Surface,
    rack: master_fx::Rack,
    channel_fx: channel_fx::Rack,
    arp: arp::Panel,
    sequence: sequencer::Grid,
    sweep: Option<Sweep>,
    scope_palette: Option<Palette>,
    badge: Option<badge::Swap>,
    swap_phase: usize,
    channel_hud: Option<ChannelHud>,
    channel_badge: Option<Channel>,
    machine: crate::visualizer::Machine,
    battery_low: bool,
    dot: Option<Severity>,
    dot_background: Rgb565,
    page: Option<Page>,
}

impl Screen {
    pub(super) fn new() -> Self {
        static PLOT: ConstStaticCell<Plot<WIDTH, WIDTH>> = ConstStaticCell::new(Plot::new());
        static LANES: ConstStaticCell<[Lane; 3]> = ConstStaticCell::new([const { Plot::new() }; 3]);
        // Initialize the overlay buffers in SRAM instead of storing empty pixels in flash.
        static SELECTOR: StaticCell<Selector> = StaticCell::new();
        static TEXT: StaticCell<TextGrid> = StaticCell::new();
        static STRIP: ConstStaticCell<[[u8; 2]; BAND * WIDTH]> =
            ConstStaticCell::new([[0; 2]; BAND * WIDTH]);
        Self {
            plot: PLOT.take(),
            lanes: LANES.take(),
            text: TEXT.init_with(|| TextGrid::with_background(STYLE.background)),
            strip: STRIP.take(),
            selector: SELECTOR.init_with(Selector::new),
            drums: drums::Panel::default(),
            bass: tb303::Panel::default(),
            jp: jp8080::Panel::default(),
            wave: microwave::Panel::default(),
            fm: fm::Panel::default(),
            sampler: sampler::Panel::default(),
            controls: controls::Strip::default(),
            tempo: None,
            keyboard: keyboard::Panel::default(),
            mixer: mixer::Surface::default(),
            rack: master_fx::Rack::default(),
            channel_fx: channel_fx::Rack::default(),
            arp: arp::Panel::default(),
            sequence: sequencer::Grid::new(),
            page: None,
            badge: None,
            swap_phase: 0,
            channel_hud: None,
            channel_badge: None,
            machine: crate::visualizer::Machine::default(),
            battery_low: false,
            dot: None,
            dot_background: STYLE.background,
            sweep: None,
            scope_palette: None,
        }
    }

    fn change_view(&mut self, background: Rgb565) {
        self.dot = None;
        self.dot_background = background;
        // A new page can reuse the same colors over different artwork.
        self.plot.invalidate();
        *self.text = TextGrid::with_background(background);
        self.sweep = None;
        self.scope_palette = None;
        self.sequence.invalidate();
        self.controls = controls::Strip::default();
        self.tempo = None;
    }

    pub(super) fn set_battery_low(&mut self, low: bool) {
        if self.battery_low && !low {
            // Rebuild the current artwork, including the instrument-swap header.
            self.page = None;
            self.badge = None;
        }
        self.battery_low = low;
    }

    /// The strip is exclusively feedback storage while this page owns the LCD.
    /// The BSP double buffers scanout separately and flushes the last row.
    pub(super) async fn visual(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        scene: crate::visualizer::Scene,
        frame: &Frame,
        severity: Option<Severity>,
        now: u32,
    ) -> Result<Option<u32>, Error> {
        use crate::visualizer::{DisplayState, Step, Surface};
        if self.page.take().is_some() {
            self.badge = None;
            self.channel_hud = None;
            self.channel_badge = None;
            self.selector.select(None);
            self.selector.set_channel_feedback(false);
            self.change_view(style::RACK.face);
        }
        let low = self.battery_low;
        let labels = &frame.labels;
        let badge = labels
            .preset_since
            .filter(|&since| preset_feedback_visible(since, now, PresetRole::Channel))
            .map(|_| labels.channel);
        let state = DisplayState {
            tuning: labels.tuning,
            playing: labels.seq.transport.playing(),
            badge,
            lamps: (severity, low),
        };
        let mut surface = Surface::new(scene, self.strip);
        match self.machine.advance(&mut surface, &frame.trace, now, state) {
            Step::Sleep => return Ok(None),
            Step::Wait(ms) => return Ok(Some(ms)),
            Step::Paint => {}
        }
        let legend = self.machine.legend_visible();
        let mut display = lcd.as_async(clock)?;
        display
            .write_rect_rows(0, 0, SIZE, SIZE, |y, row| {
                surface.row(usize::from(y), row);
                // Composite directly in the LCD row. Neither overlay may
                // borrow the feedback strip or become part of the trails.
                if let Some(channel) = badge {
                    badge::row(row, y, channel);
                }
                if legend && y >= SIZE - 30 {
                    use fm1_graphics::embedded_graphics::{prelude::Point, text::Alignment};
                    let mut band = mixer::Band::new(row, 0, y, SIZE, 1, style::RACK.surface);
                    if y < SIZE - 16 {
                        band.label(
                            "ALGO",
                            Point::new(83, 213),
                            Alignment::Center,
                            style::RACK.ink,
                        );
                        band.label(
                            labels.tuning.mode.title(scene),
                            Point::new(137, 213),
                            Alignment::Center,
                            style::RACK.ink,
                        );
                    } else {
                        for (x, name) in [
                            (30, "K1 MOVE"),
                            (90, "K2 TRAILS"),
                            (150, "K3 SIZE"),
                            (210, "K4 COLOR"),
                        ] {
                            band.label(
                                name,
                                Point::new(x, 226),
                                Alignment::Center,
                                style::RACK.ink,
                            );
                        }
                    }
                }
                if let Some(lamp) = severity
                    && let Some(&bits) = DOT.get(usize::from(y.wrapping_sub(DOT_Y)))
                {
                    let color = lamp_color(lamp).to_be_bytes();
                    for (x, pixel) in row[usize::from(DOT_X)..].iter_mut().take(7).enumerate() {
                        if bits & (1 << x) != 0 {
                            *pixel = color;
                        }
                    }
                }
                if low && (BATTERY_Y..BATTERY_Y + 6).contains(&y) {
                    for (dx, dy, w, h) in BATTERY {
                        if (BATTERY_Y + dy..BATTERY_Y + dy + h).contains(&y) {
                            row[usize::from(BATTERY_X + dx)..][..usize::from(w)]
                                .fill(palette::RED.to_be_bytes());
                        }
                    }
                }
            })
            .await?;
        Ok(match self.machine.after_paint() {
            Step::Wait(ms) => Some(ms),
            _ => None,
        })
    }

    pub(super) async fn paint_battery(lcd: &mut Display, clock: &mut Clock) -> Result<(), Error> {
        let mut lcd = lcd.as_async(clock)?;
        for (dx, dy, w, h) in BATTERY {
            lcd.fill_rect(
                BATTERY_X + dx,
                BATTERY_Y + dy,
                w,
                h,
                palette::RED.into_storage(),
            )
            .await?;
        }
        Ok(())
    }

    async fn paint_global(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        labels: &Labels,
        motion: &Motion,
    ) -> Result<(), Error> {
        if labels.view == View::Clipboard {
            let page = Page::Clipboard(
                labels.channel,
                labels.focus,
                labels.clip_options,
                motion.clipboard,
                labels.seq.transport.playing(),
            );
            if self.page != Some(page) {
                let previous_focus = match self.page {
                    Some(Page::Clipboard(_, part, options, status, playing))
                        if options == labels.clip_options
                            && status == motion.clipboard
                            && playing == labels.seq.transport.playing() =>
                    {
                        Some(part)
                    }
                    _ => None,
                };
                if previous_focus.is_none() {
                    self.change_view(mixer::BACKGROUND);
                }
                let mut draw = pin!(sampler::clipboard(
                    lcd,
                    self.strip,
                    labels,
                    motion.clipboard,
                    previous_focus
                ));
                poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
                self.page = Some(page);
            }
            return Ok(());
        }
        if let View::MasterFx(selected) = labels.view {
            if self.page.replace(Page::MasterFx) != Some(Page::MasterFx) {
                self.change_view(mixer::BACKGROUND);
                self.rack = master_fx::Rack::default();
            }
            return self
                .rack
                .paint(
                    lcd,
                    self.strip,
                    (labels.fx, selected, labels.half_gain),
                    motion.reduction,
                )
                .await;
        }
        if self.page.replace(Page::Mixer) != Some(Page::Mixer) {
            self.change_view(self.selector.shade(mixer::BACKGROUND));
            self.mixer.reset();
        }
        self.mixer
            .paint(lcd, self.strip, self.selector, labels, motion.peaks)
            .await
    }

    async fn paint_envelope(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        labels: &Labels,
        theme: &PanelColors,
        target: EnvelopeTarget,
        controls: EnvelopeControls,
    ) -> Result<(), Error> {
        let focus = labels.focus;
        let alternate_source = target == EnvelopeTarget::Modulation
            && match focus {
                Part::Mono | Part::Polysynth => {
                    labels.filter_source == wavegraph_monosynth::FilterEnvelopeSource::Amp
                }
                Part::Wavetable => labels.wave.scan.mode != wavegraph_wavetable::Mode::Envelope,
                _ => false,
            };
        let cents = if target == EnvelopeTarget::Pitch {
            labels.fm.patch.pitch_cents
        } else {
            0
        };
        let page = Page::Envelope(
            labels.channel,
            focus,
            target,
            controls,
            alternate_source,
            cents,
        );
        let previous = self.page.replace(page);
        if previous != Some(page) {
            let entering = !matches!(previous, Some(Page::Envelope(_, part, ..)) if part == focus);
            let style = style::waveform(theme);
            let (face, label, ink) = (theme.face, theme.ink, theme.accent);
            let header = 32;
            if entering {
                self.change_view(theme.face);
            }
            let mut trace = controls.trace();
            if target == EnvelopeTarget::Pitch {
                // The center line is concert pitch. The signed depth labels the peak.
                for y in &mut trace {
                    let height = i16::from(172u8.saturating_sub(*y)) / 2;
                    *y = (120 - cents.signum() * height) as u8;
                }
            }
            self.plot
                .paint(lcd, self.strip, (0, 0), style, &trace)
                .await?;
            if entering {
                // The curve's dirty tiles stay between the two label bands.
                lcd.fill_rect(0, 0, SIZE, header, face.into_storage())
                    .await?;
            }
            if entering
                || !matches!(previous, Some(Page::Envelope(_, _, old, _, source, depth)) if old == target && source == alternate_source && depth == cents)
            {
                match focus {
                    Part::Mono | Part::Polysynth => {
                        let (title, hint) = if target == EnvelopeTarget::Amp {
                            (b"AMP ENVELOPE    ", b"SEL NEXT            ")
                        } else {
                            let title = if alternate_source {
                                b"FILTER: AMP ADSR"
                            } else {
                                b"FILTER: OWN ADSR"
                            };
                            (title, b"ALG SOURCE  SEL NEXT")
                        };
                        self.text.text(0, 0, title, ink);
                        self.text.text(0, 1, hint, label);
                    }
                    Part::Sampler => {
                        let title = if target == EnvelopeTarget::Amp {
                            b"SAMPLER AMP ENV"
                        } else {
                            b"SAMPLER VCF ENV"
                        };
                        self.text.text(0, 0, title, ink);
                        self.text.text(0, 1, b"SEL  AMP / FILTER", label);
                    }
                    Part::Fm => {
                        self.text.text(
                            0,
                            0,
                            match target {
                                EnvelopeTarget::Amp => b"FM OP1 CARRIER",
                                EnvelopeTarget::Modulation => b"FM OP2 MOD    ",
                                EnvelopeTarget::Pitch => b"FM PITCH      ",
                            },
                            ink,
                        );
                        self.text.text(0, 1, b"SEL NEXT           ", label);
                        if target == EnvelopeTarget::Pitch {
                            self.text.text(9, 1, b"ALG", ink);
                            self.text.signed_number(12, 1, 5, i32::from(cents), label);
                            self.text.text(17, 1, b"ct", label);
                        }
                    }
                    Part::Wavetable => {
                        microwave::envelope_header(lcd, self.strip, target, alternate_source)
                            .await?
                    }
                    Part::Supersaw => {
                        jp8080::envelope_header(lcd, self.strip, target, entering).await?
                    }
                    _ => self.text.text(0, 0, b"VCA ENVELOPE", ink),
                }
            }
            // Negative FM pitch envelopes can reach the bottom of the plot.
            let (x, y) = if focus == Part::Fm { (15, 0) } else { (8, 11) };
            self.text.text(x, y, labels.channel.label(), theme.muted);
            let faders = controls::envelope(focus, controls.adsr());
            self.controls
                .paint(lcd, self.strip, self.selector, labels, &faders)
                .await?;
        }
        self.text.paint_panel(lcd).await
    }

    fn bass_envelope_labels(&mut self, labels: &Labels, theme: &PanelColors) {
        let (controls, selected) = (labels.bass, labels.bass_control);
        let (ink, muted) = (theme.accent, theme.muted);
        self.text.text(0, 0, b"TB-303", ink);
        self.text.text(7, 0, b"ALG", ink);
        self.text.text(15, 0, labels.channel.short_label(), muted);
        let focus = match selected {
            Some(Control::Knob(knob)) => Some(knob),
            _ => None,
        };
        // Auxiliary knobs have no numbered field. Their selection follows the full readout.
        let mut field = (13, 0..TextGrid::COLUMNS);
        for (i, &knob) in Knob::direct().iter().enumerate() {
            let (x, width) = if i % 2 == 0 { (0, 7) } else { (9, 9) };
            let y = 1 + i / 2;
            if Some(knob) == focus {
                field = (y, x..x + 2 + width);
            }
            self.text.text(x, y, [b"1234"[i]], ink);
            self.text.text(x + 2, y, &knob.name()[..width], muted);
        }
        self.text.highlight(field.0, field.1, theme.selected);
        self.text.text(0, 13, b"                    ", muted);
        if selected == Some(Control::Muffler) {
            self.text.text(0, 13, b"MUFFLER", ink);
            self.text
                .text(10, 13, controls.muffler_label().as_bytes(), ink);
            return;
        }
        if selected == Some(Control::Waveform) {
            self.text.text(0, 13, b"WAVEFORM", ink);
            let shape = if labels.voice.waveform == 0 {
                b"SAW     "
            } else {
                b"SQUARE  "
            };
            self.text.text(10, 13, shape, ink);
            return;
        }
        let Some(focus) = focus else {
            self.text
                .number(0, 13, 1, u32::from(labels.bass_preset) + 1, ink);
            self.text.text(
                2,
                13,
                PRESETS[usize::from(labels.bass_preset)]
                    .program
                    .name()
                    .as_bytes(),
                ink,
            );
            return;
        };
        let (name, value, units) = controls.readout(focus);
        self.text.text(0, 13, name, ink);
        if focus == Knob::Tuning {
            self.text.signed_number(9, 13, 5, value, ink);
        } else {
            self.text.number(9, 13, 5, value.unsigned_abs(), ink);
        }
        self.text.text(15, 13, units, muted);
    }

    async fn paint_bass_envelope(
        &mut self,
        lcd: &mut PanelDisplay<'_>,
        labels: &Labels,
        theme: &PanelColors,
    ) -> Result<(), Error> {
        let (controls, selected) = (labels.bass, labels.bass_control);
        let lanes = style::ACID_LANES;
        let page = Page::BassEnvelope(
            labels.channel,
            controls,
            selected,
            labels.voice.waveform,
            labels.bass_preset,
        );
        let previous = self.page.replace(page);
        if previous != Some(page) {
            // Each lane and text cell tracks its own previous pixels, including across channels.
            let entering = !matches!(previous, Some(Page::BassEnvelope(..)));
            if entering {
                self.change_view(theme.face);
                for lane in &mut *self.lanes {
                    lane.invalidate();
                }
                self.text.text(11, 0, b"ENV", theme.accent);
                for (i, x) in bass_env::STRIKES.into_iter().enumerate() {
                    let label: &[u8] = if i == 0 { b"PLAIN" } else { b"A" };
                    self.text
                        .text((usize::from(LANE_X) + x) / 12, 3, label, theme.muted);
                }
                for (i, label) in [b"VCF", b"ACC", b"VCA"].into_iter().enumerate() {
                    self.text.text(0, 5 + i * 3, label, lanes[i]);
                }
                self.text.text(0, 14, b"PREVIEW    96 MS/DIV", theme.muted);
            }
            if entering
                || !matches!(previous, Some(Page::BassEnvelope(_, old, ..)) if old == controls)
            {
                for (i, (lane, trace)) in self
                    .lanes
                    .iter_mut()
                    .zip(&bass_env::traces(controls.program(labels.voice)))
                    .enumerate()
                {
                    let style = WaveformStyle {
                        trace: lanes[i],
                        grid_y: 0,
                        center: theme.surface,
                        ..style::panel(theme)
                    };
                    lane.paint(lcd, self.strip, (LANE_X, LANE_TOPS[i]), style, trace)
                        .await?;
                }
            }
            if entering {
                // The three plots are already opaque. Clear only the surround, keeping
                // those curves visible while the header, lane labels and footer arrive.
                let width = bass_env::WIDTH as u16;
                let height = u16::from(bass_env::HEIGHT);
                let right = LANE_X + width;
                let [top, middle, bottom] = LANE_TOPS;
                let end = bottom + height;
                for (x, y, w, h) in [
                    (0, 0, SIZE, top),
                    (0, top, LANE_X, end - top),
                    (right, top, SIZE - right, end - top),
                    (LANE_X, top + height, width, middle - top - height),
                    (LANE_X, middle + height, width, bottom - middle - height),
                    (0, end, SIZE, SIZE - end),
                ] {
                    lcd.fill_rect(x, y, w, h, theme.face.into_storage()).await?;
                }
            }
            self.bass_envelope_labels(labels, theme);
        }
        self.text.paint_panel(lcd).await
    }

    async fn paint_sequencer(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        view: SeqPage,
        labels: &Labels,
        theme: &PanelColors,
        motion: &Motion,
    ) -> Result<(), Error> {
        let viewport = self.viewport();
        let (seq, part) = (&labels.seq, labels.focus);
        let (ink, muted, active) = (theme.ink, theme.muted, theme.accent);
        let page = Page::Sequencer(view, seq.channel, part, seq.edit_revision);
        let previous = self.page.replace(page);
        if !matches!(previous, Some(Page::Sequencer(old_view, _, old_part, _)) if old_view == view && old_part == part)
        {
            self.change_view(theme.face);
            let mut display = PanelDisplay::new(lcd, clock, viewport)?;
            let background = theme.face.into_storage();
            if !matches!(
                view,
                SeqPage::Tempo | SeqPage::Generate | SeqPage::Jam | SeqPage::Take
            ) {
                // The roll and its labels draw all 160 middle rows on entry.
                let rows = sequencer::ROLL_ROWS;
                display
                    .fill_rect(0, 0, SIZE, rows.start, background)
                    .await?;
                display
                    .fill_rect(0, rows.end, SIZE, SIZE - rows.end, background)
                    .await?;
                self.text.text(4, 2, b"1   2   3   4", muted);
                self.text.text(15, 0, b"B", muted);
                self.text.text(16, 1, b"S", muted);
            } else {
                display.fill_rect(0, 0, SIZE, SIZE, background).await?;
            }
            if !matches!(view, SeqPage::Tempo | SeqPage::Jam | SeqPage::Take) {
                self.text.text(8, 1, b"BPM", muted);
            }
        }
        if matches!(view, SeqPage::Jam | SeqPage::Take) {
            jam::paint(self.text, labels, motion, theme);
            return self.text.paint_async(lcd, clock, viewport).await;
        }
        self.text.text(
            12,
            0,
            [b"C1", b"C2", b"C3", b"C4"][seq.channel.index()],
            ink,
        );
        let mut kit_title = *b"909        ";
        let title: &[u8] = match part {
            Part::Mono => b"SEQ MONO",
            Part::Polysynth => b"SEQ POLY",
            Part::Bass if view == SeqPage::Step && seq.entry.active() => b"303 PHRASE ",
            Part::Bass if seq.channel == Channel::Two => b"SEQ 303 HI ",
            Part::Bass => b"SEQ 303 LOW",
            Part::Tr808 | Part::Tr909 if view == SeqPage::Pattern => {
                if part == Part::Tr808 {
                    b"808 PATTERN"
                } else {
                    b"909 PATTERN"
                }
            }
            Part::Tr808 | Part::Tr909 if seq.drum_row(part).is_some() => {
                // Rewrite the whole field so switching from COWBELL to KICK leaves no suffix.
                if part == Part::Tr808 {
                    kit_title[..3].copy_from_slice(b"808");
                }
                let name = sequencer::drum_label(part, seq.drum_voice).as_bytes();
                kit_title[4..][..name.len()].copy_from_slice(name);
                &kit_title
            }
            Part::Tr909 => b"SEQ TR-909 ",
            Part::Tr808 => b"SEQ TR-808 ",
            Part::Supersaw => b"SEQ JP-8080",
            Part::Wavetable => b"SEQ WAVE",
            Part::Hoover => b"SEQ HOOVER",
            Part::Guitar => b"SEQ GUITAR",
            Part::Fm => b"SEQ FM",
            Part::Sampler => b"SEQ SAMPLER",
        };
        self.text.text(0, 0, title, ink);
        let (status, colors) = if view == SeqPage::Record {
            (
                b"REC ",
                style::RowColors::new(rgb565(rack::PEAK), rgb565(rack::INK)),
            )
        } else if view == SeqPage::Step {
            let status = if seq.drum_row(part).is_some() {
                b"STEP"
            } else if part.is_kit() {
                b"PADS"
            } else {
                b"EDIT"
            };
            (status, theme.selected)
        } else if seq.transport.playing() {
            (
                b"PLAY",
                style::RowColors::new(rgb565(rack::LIVE), rgb565(rack::INK)),
            )
        } else {
            (b"STOP", style::RowColors::new(theme.face, muted))
        };
        self.text.text(0, 1, status, colors.ink);
        self.text.highlight(1, 0..4, colors);
        if view != SeqPage::Tempo {
            self.text.number(5, 1, 3, u32::from(seq.transport.bpm), ink);
        }
        let enabled = seq.enabled[seq.channel.index()];
        self.text.text(
            12,
            1,
            if enabled { b"ON " } else { b"OFF" },
            if enabled { active } else { muted },
        );
        if view == SeqPage::Generate {
            sequencer::generator(self.text, labels, theme);
            if previous != Some(page) {
                self.page = None;
                self.sequence
                    .preview(lcd, clock, self.strip, labels, theme)
                    .await?;
                self.page = Some(page);
            }
        } else if view == SeqPage::Tempo {
            if self.tempo != Some(seq.transport.bpm) {
                let mut display = PanelDisplay::new(lcd, clock, viewport)?;
                sequencer::tempo(&mut display, self.strip, seq.transport.bpm, theme).await?;
                self.tempo = Some(seq.transport.bpm);
            }
            let status = seq.save.label();
            self.text.text(
                0,
                14,
                if status.is_empty() {
                    b"SELECT L BANK  R JAM".as_slice()
                } else {
                    status.as_bytes()
                },
                muted,
            );
        } else {
            self.sequence
                .paint(
                    lcd,
                    clock,
                    self.text,
                    self.strip,
                    (labels, theme),
                    motion.position,
                    motion.banks[seq.channel.index()],
                )
                .await?;
        }
        self.text.paint_async(lcd, clock, viewport).await
    }

    pub(super) async fn timing(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        t: Timing,
    ) -> Result<(), Error> {
        self.machine.reset();
        if self.page.replace(Page::Timing) != Some(Page::Timing) {
            self.badge = None;
            self.selector.select(None);
            self.change_view(style::RACK.face);
            lcd.as_async(clock)?
                .fill_rect(0, 0, SIZE, SIZE, style::RACK.face.into_storage())
                .await?;
        }
        let title = match t.boot {
            0 => "CPU1 BOOT TIMEOUT   ",
            1 if t.starving => "AUDIO STARVATION    ",
            1 => "CPU0 UI / CPU1 DSP  ",
            2 => "CPU1 BAD CONTEXT    ",
            3 => "CPU1 BAD REPLY      ",
            4 => "CPU1 FAULT          ",
            5 => "CPU1 STALLED        ",
            _ => "CPU1 UNKNOWN STATUS ",
        };
        self.text.text(
            0,
            0,
            title,
            if t.boot == 1 && !t.starving {
                style::RACK.accent
            } else {
                rgb565(rack::PEAK)
            },
        );
        // Peak request-to-ready time, then minimum slack on ordinary and scanned blocks.
        self.text.text(0, 1, "R", style::RACK.muted);
        self.text.number(
            1,
            1,
            5,
            t.ready.div_ceil(24).min(99_999),
            style::RACK.accent,
        );
        for (x, label, value) in [(7, "N", t.margin), (14, "W", t.scan_margin)] {
            self.text.text(x, 1, label, style::RACK.muted);
            if let Some(ticks) = value {
                let color = if ticks < 0 {
                    rgb565(rack::PEAK)
                } else {
                    style::RACK.accent
                };
                // Floor toward a miss, including a result one TIMER4 tick late.
                self.text.signed_number(
                    x + 1,
                    1,
                    5,
                    ticks.div_euclid(24).clamp(-9999, 9999),
                    color,
                );
            } else {
                self.text.text(x + 1, 1, "    -", style::RACK.muted);
            }
        }
        let (user_free, supervisor_free) = wavegraph_fm1_core::peer::cpu0_stack_free();
        for (i, (label, value)) in [
            ("USP FREE B", user_free),
            ("SSP FREE B", supervisor_free),
            ("REFILL US", t.refill.div_ceil(24)),
            ("PLAY US", t.playing_refill.div_ceil(24)),
            ("WRITE US", t.commit.div_ceil(24)),
            ("ALNK US", t.irq.div_ceil(24)),
            ("WORKER US", t.worker.div_ceil(24)),
            ("OVERRUNS", t.overruns),
            ("SILENCES", t.silences),
            ("DISCARDS", t.discards),
            ("DROP BLOCK", t.last_discard),
            ("EDIT BLOCK", t.last_edit),
        ]
        .into_iter()
        .enumerate()
        {
            self.text.text(0, 2 + i, label, style::RACK.muted);
            self.text.number(10, 2 + i, 10, value, style::RACK.accent);
        }
        self.text.text(0, 14, "C1 FREE B", style::RACK.muted);
        if let Some(bytes) = t.worker_stack {
            self.text.number(10, 14, 10, bytes, style::RACK.accent);
        } else {
            self.text.text(10, 14, "         -", style::RACK.accent);
        }
        self.text.paint_async(lcd, clock, Viewport::Full).await
    }

    pub(super) async fn paint(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        frame: &Frame,
        severity: Option<Severity>,
        motion: &Motion,
    ) -> Result<(), Error> {
        self.machine.reset();
        let labels = &frame.labels;
        let theme = match labels.view {
            View::Mixer | View::Channel | View::Clipboard | View::MasterFx(_) => None,
            View::Fx | View::BeatFx(_) => Some(InstrumentStyle::RACK),
            View::Sequencer
                if matches!(
                    labels.seq.page,
                    Some(SeqPage::Tempo | SeqPage::Jam | SeqPage::Take)
                ) =>
            {
                Some(InstrumentStyle::RACK)
            }
            View::Scope
            | View::SampleEdit
            | View::VoiceMode
            | View::Envelope
            | View::Arp
            | View::Lfo
            | View::Sequencer => Some(InstrumentStyle::for_part(labels.focus)),
        };
        let feedback_visible = labels
            .preset_since
            .is_some_and(|since| preset_feedback_visible(since, ticks(), labels.preset_role));
        let badge = match labels.preset_role {
            PresetRole::Audition(selected) if labels.view == View::Scope => Some(badge::Swap {
                channel: labels.channel,
                live: labels.focus,
                selected,
            }),
            _ => None,
        };
        let was_swap = self.badge.is_some();
        let changed = self.badge != badge;
        let picker_was_visible = self.selector.visible();
        let previous_dot = self.dot;
        if was_swap && badge.is_none() {
            self.page = None; // Restore the artwork under the instrument-swap frame.
        }
        self.badge = badge;

        let previous_hud = self
            .channel_hud
            .filter(|_| matches!(self.page, Some(Page::Scope(..))));
        let channel_feedback = feedback_visible && labels.preset_role == PresetRole::Channel;
        // The FX tabs include the digit. GLO marks the focused channel strip.
        let channel_badge = (channel_feedback
            && !matches!(labels.view, View::Fx | View::BeatFx(_) | View::Mixer))
        .then_some(labels.channel);
        let previous_badge = self
            .channel_badge
            .filter(|_| !matches!(self.page, None | Some(Page::Help | Page::Timing)));
        if previous_badge != channel_badge {
            if let Some(channel) = channel_badge {
                badge::paint(lcd, clock, self.strip, channel).await?;
            } else if matches!(self.page, Some(Page::Sequencer(..))) {
                self.text.uncover_channel_badge();
            } else {
                self.page = None;
            }
        }
        self.channel_badge = channel_badge;
        self.channel_hud = (channel_feedback && labels.view == View::Scope).then_some(ChannelHud {
            focus: labels.channel,
            parts: labels.assignments,
        });
        self.selector
            .set_channel_feedback(self.channel_hud.is_some());
        if let Some(hud) = self.channel_hud
            && previous_hud != Some(hud)
        {
            hud.paint(lcd, clock, self.strip, previous_hud).await?;
        }

        self.paint_page(lcd, clock, frame, motion, theme, feedback_visible)
            .await?;
        if let Some(state) = badge {
            self.dot_background = style::RACK.face;
            let header_changed = changed || picker_was_visible != self.selector.visible();
            // The three-pixel outline leaves the overload and battery lamps untouched.
            self.dot = previous_dot;
            let phase = outline::phase(ticks());
            if header_changed || phase != self.swap_phase {
                let mut display = PanelDisplay::new(lcd, clock, Viewport::Full)?;
                if header_changed {
                    badge::swap(&mut display, self.strip, state, self.selector).await?;
                    self.dot = None;
                }
                badge::outline(
                    &mut display,
                    self.strip,
                    crate::scope::Window::new(0, 0, WIDTH, WIDTH),
                    self.selector,
                    Some(phase),
                )
                .await?;
                display.flush().await?;
                self.swap_phase = phase;
            }
        }
        if severity != self.dot {
            let color = severity.map_or(self.dot_background, lamp_color);
            // Seven pixels in the reserved final header cell. The rectangle is
            // rewritten only when the lamp or page changes.
            let pixels = DOT.map(|row| {
                core::array::from_fn::<_, 7, _>(|x| {
                    if row & (1 << x) != 0 {
                        color
                    } else {
                        self.dot_background
                    }
                    .to_be_bytes()
                })
            });
            let mut lcd = lcd.as_async(clock)?;
            lcd.write_rect_buffered(DOT_X, DOT_Y, 7, 7, pixels.as_flattened().as_flattened())
                .await?;
            lcd.flush().await?;
            self.dot = severity;
        }
        Ok(())
    }

    fn viewport(&self) -> Viewport {
        match self.badge {
            Some(_) if self.selector.visible() => Viewport::SwapWithPicker,
            Some(_) => Viewport::Swap,
            _ if self.channel_hud.is_some() => Viewport::ChannelHud,
            _ if self.channel_badge.is_some() => Viewport::ChannelBadge,
            _ => Viewport::Full,
        }
    }

    async fn paint_page(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        frame: &Frame,
        motion: &Motion,
        style: Option<InstrumentStyle>,
        feedback_visible: bool,
    ) -> Result<(), Error> {
        let labels = &frame.labels;
        let menu = if feedback_visible {
            match labels.preset_role {
                PresetRole::Audition(selected) => Some(Menu::Instruments(selected)),
                PresetRole::Insert(slot) => {
                    Some(Menu::Effects(labels.inserts[usize::from(slot)].kind()))
                }
                PresetRole::Channel => None,
            }
        } else {
            None
        };
        let audition = matches!(labels.preset_role, PresetRole::Audition(_));
        let previous = self.selector.instrument();
        if self.selector.select(menu) {
            if let Some(Menu::Instruments(selected)) = menu
                && audition
            {
                self.selector
                    .paint_instruments(lcd, clock, self.strip, previous, selected)
                    .await?;
                if previous.is_none() {
                    self.page = None;
                }
            } else {
                self.page = None;
            }
        }
        let Some(style) = style else {
            let mut display = PanelDisplay::new(lcd, clock, self.viewport())?;
            let mut page = pin!(self.paint_global(&mut display, labels, motion));
            return poll_fn(|cx| poll_page(page.as_mut(), cx)).await;
        };
        let theme = style.colors;
        if let View::BeatFx(effect) = labels.view {
            let state = beat_fx::Panel::new(effect, labels, motion);
            let previous = match self.page {
                Some(Page::BeatFx(old)) if old.part == labels.focus => Some(old),
                _ => None,
            };
            if previous != Some(state) {
                if previous.is_none() {
                    self.change_view(theme.face);
                }
                let mut draw = pin!(state.paint(lcd, clock, self.strip, theme, previous));
                poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
                self.page = Some(Page::BeatFx(state));
            }
            let rows = beat_fx::SCOPE;
            let envelope = effect == crate::fx::BeatEffect::Slicer;
            if previous.is_some_and(|p| p.effect != effect) {
                self.sweep = None;
            }
            let center = if envelope {
                rows.end - 3
            } else {
                rows.start + (rows.end - rows.start) / 2
            };
            return self
                .paint_scope(
                    lcd,
                    clock,
                    Sweep {
                        trace: fit_trace(&frame.trace, &rows),
                        head: None,
                    },
                    style,
                    (rows, center),
                )
                .await;
        }
        if let Some(page) = labels.seq.page {
            return self
                .paint_sequencer(lcd, clock, page, labels, theme, motion)
                .await;
        }
        if labels.view == View::VoiceMode {
            let page = Page::VoiceMode(
                labels.channel,
                labels.focus,
                labels.mode,
                labels.guitar_mode,
                labels.memory,
            );
            if self.page == Some(page) {
                return Ok(());
            }
            let previous = match self.page {
                Some(Page::VoiceMode(channel, part, mode, guitar, memory))
                    if part == labels.focus =>
                {
                    Some((channel, mode, guitar, memory))
                }
                _ => None,
            };
            if previous.is_none() {
                self.change_view(theme.face);
            }
            let mut display = PanelDisplay::new(lcd, clock, self.viewport())?;
            let mut draw = pin!(polyphony::paint(
                &mut display,
                self.strip,
                labels,
                theme,
                previous
            ));
            poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
            self.page = Some(page);
            return Ok(());
        }
        if labels.view == View::Lfo {
            let page = Page::Lfo(labels.channel, labels.focus, labels.lfo);
            if self.page == Some(page) {
                return Ok(());
            }
            let previous = match self.page {
                Some(Page::Lfo(channel, part, c)) if part == labels.focus => Some((channel, c)),
                _ => {
                    self.change_view(theme.face);
                    None
                }
            };
            let mut display = PanelDisplay::new(lcd, clock, self.viewport())?;
            let mut draw = pin!(lfo::paint(
                &mut display,
                self.strip,
                labels,
                theme,
                previous
            ));
            poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
            self.page = Some(page);
            return Ok(());
        }
        if labels.view == View::Arp {
            let page = Page::Arp(labels.channel, labels.focus);
            let entering = !matches!(self.page.replace(page), Some(Page::Arp(_, part)) if part == labels.focus);
            if entering {
                self.change_view(theme.face);
            }
            let mut display = PanelDisplay::new(lcd, clock, self.viewport())?;
            return self
                .arp
                .paint(
                    &mut display,
                    self.strip,
                    labels,
                    motion.arp_notes[labels.channel.index()],
                    (theme, entering),
                )
                .await;
        }
        let head = motion
            .position
            .map(|p| usize::from(p.beat_phase) * WIDTH / 256);
        if labels.view == View::Fx {
            let page = Page::Fx(labels.channel, labels.focus);
            let entering =
                !matches!(self.page.replace(page), Some(Page::Fx(_, part)) if part == labels.focus);
            if entering {
                self.change_view(self.selector.shade(theme.face));
            }
            {
                let mut draw = pin!(self.channel_fx.paint(
                    lcd,
                    clock,
                    self.strip,
                    (labels, motion.shape_offset(labels.channel)),
                    (theme, entering),
                    self.selector
                ));
                poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
            }
            let rows = channel_fx::SCOPE;
            let height = rows.end - rows.start;
            let trace = fit_trace(&frame.trace, &rows);
            let center = rows.start + height / 2;
            return self
                .paint_scope(lcd, clock, Sweep { trace, head }, style, (rows, center))
                .await;
        }
        if labels.view == View::Envelope {
            let mut display = PanelDisplay::new(lcd, clock, self.viewport())?;
            match labels.focus {
                Part::Guitar => {
                    let mut page = pin!(self.paint_guitar_env(&mut display, labels));
                    return poll_fn(|cx| poll_page(page.as_mut(), cx)).await;
                }
                Part::Hoover => {
                    let mut page = pin!(self.paint_hoover_env(&mut display, labels));
                    return poll_fn(|cx| poll_page(page.as_mut(), cx)).await;
                }
                Part::Bass => {
                    return self.paint_bass_envelope(&mut display, labels, theme).await;
                }
                Part::Mono
                | Part::Polysynth
                | Part::Supersaw
                | Part::Wavetable
                | Part::Fm
                | Part::Sampler => {
                    let (target, controls) = match labels.focus {
                        Part::Mono | Part::Polysynth => (labels.envelope_target, labels.envelope),
                        Part::Sampler => {
                            let p = labels.sampler.timbre;
                            let shape = if labels.envelope_target == EnvelopeTarget::Amp {
                                p.amp
                            } else {
                                p.filter
                            };
                            (labels.envelope_target, EnvelopeControls::new(shape.adsr()))
                        }
                        Part::Fm => (
                            labels.envelope_target,
                            labels.fm.envelope(labels.envelope_target),
                        ),
                        Part::Supersaw if labels.envelope_target == EnvelopeTarget::Modulation => {
                            (labels.envelope_target, labels.saw.filter_envelope)
                        }
                        Part::Wavetable if labels.envelope_target == EnvelopeTarget::Modulation => {
                            (labels.envelope_target, labels.wave.position_envelope)
                        }
                        _ => (EnvelopeTarget::Amp, labels.envelope),
                    };
                    let mut page =
                        pin!(self.paint_envelope(&mut display, labels, theme, target, controls));
                    return poll_fn(|cx| poll_page(page.as_mut(), cx)).await;
                }
                Part::Tr808 | Part::Tr909 => {
                    let state = drums::Envelope::new(labels, motion.drums[labels.channel.index()]);
                    let page = Page::DrumEnvelope(labels.focus, state);
                    let previous = match self.page.replace(page) {
                        Some(Page::DrumEnvelope(part, old)) if part == labels.focus => Some(old),
                        _ => {
                            self.change_view(theme.face);
                            None
                        }
                    };
                    let mut draw =
                        pin!(state.paint(&mut display, self.strip, labels, theme, previous));
                    return poll_fn(|cx| poll_page(draw.as_mut(), cx)).await;
                }
            }
        }
        // Poll the instrument face separately to keep pi32v2 branches in range.
        let mut page = pin!(self.paint_instrument(lcd, clock, frame, motion, head, style));
        poll_fn(|cx| poll_page(page.as_mut(), cx)).await
    }

    async fn paint_instrument(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        frame: &Frame,
        motion: &Motion,
        head: Option<usize>,
        style: InstrumentStyle,
    ) -> Result<(), Error> {
        let theme = style.colors;
        let labels = &frame.labels;
        let viewport = self.viewport();
        let bass = labels.focus == Part::Bass;
        let drums = labels.focus.is_kit();
        let sampler = labels.focus == Part::Sampler;
        let hoover = labels.focus == Part::Hoover;
        let page = Page::Scope(
            labels.channel,
            labels.focus,
            labels.mode,
            if hoover { labels.voice.waveform } else { 0 },
            self.channel_hud.is_some(),
        );
        let previous = self.page.replace(page);
        let changed_page = match previous {
            // The 303 snapshot includes the channel, its controls and automation. Keep
            // its faceplate and scope history when only the focused instance changes.
            Some(Page::Scope(_, Part::Bass, _, _, dimmed)) if bass => {
                dimmed != self.channel_hud.is_some()
            }
            previous => previous != Some(page),
        };
        if changed_page {
            let face = if bass { tb303::HOUSING } else { theme.face };
            self.change_view(self.selector.shade(face));
        }
        let rows = match labels.focus {
            Part::Sampler => 56..160,
            Part::Tr808 | Part::Tr909 => 56..184,
            Part::Bass => tb303::SCOPE_TOP..SIZE,
            Part::Wavetable => 32..controls::TOP,
            Part::Supersaw => 32..controls::PERFORMANCE_TOP,
            _ => 40..controls::PERFORMANCE_TOP,
        };
        let (header, footer) = (rows.start, SIZE - rows.end);
        // Preserve the drum and sampler gain scales and the full excursion of the 303.
        let trace = if sampler {
            frame
                .trace
                .map(|y| (58 + u16::from(y) * 100 / HEIGHT as u16) as u8)
        } else if drums {
            frame.trace.map(|y| (60 + u16::from(y) * 5 / 8) as u8)
        } else if bass {
            const SPAN: u16 = SIZE - tb303::SCOPE_TOP - 4;
            frame
                .trace
                .map(|y| (tb303::SCOPE_TOP + 2 + u16::from(y) * SPAN / (HEIGHT as u16 - 1)) as u8)
        } else {
            fit_trace(&frame.trace, &rows)
        };
        let sweep = Sweep { trace, head };
        let center = if sampler {
            108
        } else if drums {
            SIZE / 2
        } else {
            (rows.start + rows.end) / 2
        };
        // A normal 303 boot replaces the splash from the top down.
        // Finish the opaque controls before the first full sweep. A
        // picker or badge owns part of the LCD and needs normal clipping.
        let reveal = previous == Some(Page::Splash)
            && bass
            && viewport == Viewport::Full
            && !self.selector.visible();
        if reveal {
            let mut display = PanelDisplay::new(lcd, clock, viewport)?;
            let bass = &mut self.bass;
            let first = bass.reveal(&mut display, self.strip, self.selector, labels, motion);
            let mut draw = pin!(first);
            poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
        }
        self.paint_scope(lcd, clock, sweep, style, (rows, center))
            .await?;
        if reveal {
            return Ok(());
        }
        let mut background = changed_page.then(|| {
            viewport::FaceBackground::new(
                header,
                footer,
                self.dot_background.into_storage(),
                viewport,
            )
        });
        let mut display = PanelDisplay::new(lcd, clock, viewport)?;
        if let Some(background) = background.as_mut() {
            display.complete_face(background);
        }
        {
            let mut draw = pin!(self.paint_instrument_controls(
                &mut display,
                labels,
                motion,
                theme,
                changed_page
            ));
            poll_fn(|cx| poll_page(draw.as_mut(), cx)).await?;
        }
        display.paint_background().await
    }

    async fn paint_instrument_controls(
        &mut self,
        display: &mut PanelDisplay<'_>,
        labels: &Labels,
        motion: &Motion,
        theme: &PanelColors,
        changed_page: bool,
    ) -> Result<(), Error> {
        let [ink, muted] = [theme.accent, theme.muted].map(self.selector.shader());
        if labels.focus == Part::Bass {
            return self
                .bass
                .paint(
                    display,
                    self.strip,
                    self.selector,
                    labels,
                    motion,
                    changed_page,
                )
                .await;
        }
        if labels.focus == Part::Sampler {
            let mut draw = pin!(self.sampler.paint(
                display,
                self.strip,
                self.selector,
                labels,
                (changed_page, motion.clipboard.take)
            ));
            return poll_fn(|cx| poll_page(draw.as_mut(), cx)).await;
        }
        if labels.focus == Part::Wavetable {
            return self
                .wave
                .paint(
                    display,
                    self.strip,
                    self.selector,
                    labels,
                    motion.wave_frames[labels.channel.index()],
                    changed_page,
                )
                .await;
        }
        if labels.focus.is_kit() {
            self.drums
                .paint(
                    display,
                    self.strip,
                    self.selector,
                    changed_page,
                    (labels.focus, theme),
                    motion.drums[labels.channel.index()],
                )
                .await?;
            let status = transport_status(labels);
            let source = if labels.voice_tap { b"KIT" } else { b"DAC" };
            if labels.focus == Part::Tr808 {
                self.drums
                    .controls(
                        display,
                        self.strip,
                        self.selector,
                        labels.drums808,
                        changed_page,
                    )
                    .await?;
                self.drums
                    .status808(
                        display,
                        self.strip,
                        self.selector,
                        (labels.channel, labels.voice_tap, status),
                        changed_page,
                    )
                    .await?;
            } else {
                self.text
                    .number(12, 1, 3, u32::from(labels.seq.transport.bpm), muted);
                self.text.text(16, 1, b"BPM", muted);
                self.text.text(1, 2, b"CH", muted);
                self.text
                    .number(4, 2, 1, u32::from(labels.channel as u8) + 1, muted);
                self.text.text(7, 2, source, muted);
                self.text.text(15, 2, status.as_bytes(), ink);
            }
            display.flush().await?;
            return self.text.paint_panel(display).await;
        }
        let knobs: &[_] = match labels.focus {
            Part::Guitar => {
                self.keyboard
                    .paint(display, self.strip, self.selector, labels, changed_page)
                    .await?;
                &guitar::controls(labels.guitar.bend, false)
            }
            Part::Hoover => {
                if changed_page {
                    hoover::header(display, self.strip, self.selector, labels).await?;
                }
                &hoover::controls(labels.hoover)
            }
            Part::Fm => {
                self.fm
                    .paint(display, self.strip, self.selector, labels, changed_page)
                    .await?;
                &fm::controls(labels.fm.patch)
            }
            Part::Supersaw => {
                self.jp
                    .paint(display, self.strip, self.selector, labels, changed_page)
                    .await?;
                &jp8080::controls(labels)
            }
            _ => {
                self.keyboard
                    .paint(display, self.strip, self.selector, labels, changed_page)
                    .await?;
                &keyboard::synth_controls(labels)
            }
        };
        self.controls
            .paint(display, self.strip, self.selector, labels, knobs)
            .await?;
        display.flush().await
    }
}

fn transport_status(labels: &Labels) -> &'static str {
    if !labels.seq.transport.playing() {
        "STOP"
    } else if labels.seq.enabled[labels.channel.index()] {
        "PLAY"
    } else {
        "MUTE"
    }
}

impl Screen {
    async fn paint_scope(
        &mut self,
        lcd: &mut Display,
        clock: &mut Clock,
        sweep: Sweep,
        style: InstrumentStyle,
        (rows, center): (Range<u16>, u16),
    ) -> Result<(), Error> {
        if self.sweep.as_ref() == Some(&sweep) {
            return Ok(());
        }
        let viewport = self.viewport();
        let list = &mut *self.selector;
        let palette = self.scope_palette.get_or_insert_with(|| {
            let waveform = list.style(style::waveform(style.colors));
            Palette::new(
                waveform.background.to_be_bytes(),
                waveform.grid.to_be_bytes(),
                waveform.center.to_be_bytes(),
                core::array::from_fn(|age| {
                    let (ink, halo) = style.phosphor(age);
                    Pen {
                        ink: list.shade(ink).to_be_bytes(),
                        halo: halo.map(|color| list.shade(color).to_be_bytes()),
                    }
                }),
            )
        });
        let damage = if let Some(old) = self.sweep.take() {
            sweep.damage(&old, palette, style.stripes)
        } else {
            Damage::full(
                usize::from(rows.start)..usize::from(rows.end),
                list.scope_overhang(),
            )
        };
        let mut lcd = lcd.as_async(clock)?;
        for window in damage.windows().flat_map(|window| viewport.windows(window)) {
            for w in window.strips(self.strip.len()) {
                let pixels = &mut self.strip[..w.width * w.height];
                sweep.render(w, palette, usize::from(center), pixels);
                list.overlay(w, pixels);
                lcd.write_rect_buffered(
                    w.x as u16,
                    w.y as u16,
                    w.width as u16,
                    w.height as u16,
                    pixels.as_flattened(),
                )
                .await?;
            }
        }
        lcd.flush().await?;
        self.sweep = Some(sweep);
        Ok(())
    }
}

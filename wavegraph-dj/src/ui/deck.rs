use alloc::{rc::Rc, sync::Arc};
use core::{cell::RefCell, time::Duration};
use std::time::Instant;

use gpui::{
    Bounds, Context, Entity, ExternalPaths, IntoElement, MouseButton, Path, Pixels, Render,
    RenderImage, StyleRefinement, Subscription, WeakEntity, Window, canvas, div, fill, point,
    prelude::*, px, relative, rgb, size,
};
use wavegraph_media::{MusicalMetadata, waveform::Waveform};

use super::{
    BUTTON, INK, LINE, MUTED, PANEL, TrackDragPreview, button,
    effects::Effects,
    envelope::{self, Envelope, paint_first_transient},
    mixer::{Fader, Volume, meter},
    pads::{Pads, paint_markers},
    readouts::Readouts,
    stack,
};
use crate::{
    analysis::{AnalysisPool, BeatTiming},
    audio::{Audio, Bus, DeckPosition, Transport},
    hot_cues::CueStore,
    loader::Load,
    media::{self, LibraryTrack, RowId, TrackSource},
    preferences::Settings,
};

pub(super) const COLORS: [u32; 2] = [0x6edecb, 0xffaa66];

enum TracePaint {
    Path(Path),
    Image(Arc<RenderImage>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OverviewContent {
    duration: usize,
    analyzed: usize,
    band_end: usize,
    colored: bool,
}

impl OverviewContent {
    fn is_current(self, waveform: &Waveform, frames: usize) -> bool {
        self.duration == frames
            && self.analyzed == waveform.frames()
            && self.colored == (waveform.band_frames() >= self.band_end)
    }
}

#[derive(Default)]
struct Trace {
    waveform: Option<Arc<Waveform>>,
    color: u32,
    frames: usize,
    bounds: Option<Bounds<Pixels>>,
    geometry: Option<(Bounds<Pixels>, f32, OverviewContent)>,
    paint: Option<TracePaint>,
}

#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "The overview has bounded peaks sampled at the canvas's physical pixel density."
)]
impl Trace {
    fn is_current(&self, frames: usize) -> bool {
        self.waveform.as_ref().is_none_or(|waveform| {
            waveform.frames() == 0
                || self
                    .geometry
                    .is_some_and(|(_, _, content)| content.is_current(waveform, frames))
        })
    }

    /// Returns false when the analysis worker holds the peak pyramid.
    fn prepare(&mut self, bounds: Bounds<Pixels>, scale: f32) -> bool {
        let Some(waveform) = &self.waveform else {
            return true;
        };
        let frames = self.frames;
        if frames == 0
            || waveform.frames() == 0
            || self.geometry.is_some_and(|(area, density, content)| {
                (area, density) == (bounds, scale) && content.is_current(waveform, frames)
            })
        {
            return true;
        }
        let columns = (f32::from(bounds.size.width) * scale).ceil() as usize;
        let Some((peaks, bands)) = waveform.read_detail(0..frames, columns.max(1)) else {
            return false;
        };
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let amplitude = height * 0.43 / 32768.;
        let points = envelope::columns(&peaks, frames).map(|(frame, (lo, hi))| {
            (
                width * (frame as f32 / frames as f32),
                height * 0.5 - (f32::from(hi) * amplitude + 0.6),
                height * 0.5 - (f32::from(lo) * amplitude - 0.6),
            )
        });
        self.paint = if bands.is_empty() {
            Envelope::from_points(points.map(|(x, top, bottom)| {
                (
                    bounds.left() + px(x),
                    bounds.top() + px(top),
                    bounds.top() + px(bottom),
                )
            }))
            .map(TracePaint::Path)
        } else if width > 0. && height > 0. {
            let w = columns as u32;
            let h = (height * scale).ceil() as u32;
            let [_, red, green, blue] = self.color.to_be_bytes();
            let colors = stack::color::pixel_colors(
                &peaks,
                &bands,
                0..frames,
                frames,
                columns,
                [red, green, blue],
            );
            let scaled = points.map(|(x, top, bottom)| {
                (
                    x * w as f32 / width,
                    top * h as f32 / height,
                    bottom * h as f32 / height,
                )
            });
            envelope::envelope_mask(scaled, w, h)
                .and_then(|mask| envelope::render_image(&mask, &colors))
                .map(TracePaint::Image)
        } else {
            None
        };
        // Use the data actually read. A worker may have published new bins
        // between the inexpensive atomic check above and our snapshot.
        self.geometry = Some((
            bounds,
            scale,
            OverviewContent {
                duration: frames,
                analyzed: peaks.analyzed_frames,
                band_end: peaks.end_frame(),
                colored: !bands.is_empty(),
            },
        ));
        true
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.bounds = Some(bounds);
        let scale = window.scale_factor();
        if !self.prepare(bounds, scale) {
            window.request_animation_frame();
        }
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left(), bounds.center().y),
                size(bounds.size.width, px(1.)),
            ),
            rgb(LINE),
        ));
        if let Some(paint) = &self.paint
            && self.geometry.is_some_and(|(area, density, content)| {
                (area, density, content.duration) == (bounds, scale, self.frames)
            })
        {
            match paint {
                TracePaint::Path(path) => window.paint_path(path.clone(), rgb(self.color)),
                TracePaint::Image(image) => {
                    if let Err(error) = window.paint_image(
                        bounds,
                        bounds,
                        Default::default(),
                        image.clone(),
                        0,
                        false,
                    ) {
                        tracing::warn!(%error, "could not paint waveform overview");
                    }
                }
            }
        }
    }
}

impl Render for Trace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trace = cx.entity();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                trace.update(cx, |trace, _| trace.paint(bounds, window));
            },
        )
        .size_full()
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_precision_loss,
    reason = "The playhead is clamped to the overview width."
)]
fn playhead(
    frame: usize,
    frames: usize,
    cue: Option<usize>,
    first_transient: Option<usize>,
    hot_cues: [Option<usize>; 8],
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            if frames == 0 {
                return;
            }
            let x = |frame: usize| {
                let progress = frame.min(frames) as f32 / frames as f32;
                let offset = bounds.size.width * progress;
                bounds.left() + offset.min((bounds.size.width - px(2.)).max(px(0.)))
            };
            window.paint_quad(fill(
                Bounds::new(
                    point(x(frame), bounds.top()),
                    size(px(2.), bounds.size.height),
                ),
                rgb(0xffffff),
            ));
            if let Some(frame) = first_transient.filter(|&at| at < frames) {
                paint_first_transient(bounds, x(frame), window);
            }
            paint_markers(bounds, hot_cues, |at| (at < frames).then(|| x(at)), window);
            if let Some(cue) = cue {
                let ink = rgb(wavegraph_ui::palette::rack::LEVEL);
                let left = x(cue);
                window.paint_quad(fill(
                    Bounds::new(point(left, bounds.top()), size(px(2.), px(11.))),
                    ink,
                ));
                let flag = left.min(bounds.right() - px(6.));
                window.paint_quad(fill(
                    Bounds::new(point(flag, bounds.top()), size(px(6.), px(3.))),
                    ink,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
}

struct DeckDrag {
    source: WeakEntity<Deck>,
    load: Arc<Load>,
}

pub(super) struct Deck {
    index: usize,
    settings: Entity<Settings>,
    audio: Option<Rc<Audio>>,
    effects: Entity<Effects>,
    pub(super) fader: Entity<Fader>,
    pub(super) volume: Entity<Volume>,
    readouts: Entity<Readouts>,
    levels: [u16; 2],
    _control_changes: [Subscription; 2],
    pool: Option<AnalysisPool>,
    store: Option<Rc<CueStore>>,
    pads: Entity<Pads>,
    hot_cues: [Option<usize>; 8],
    cue_error: Option<String>,
    active: Option<Arc<Load>>,
    pending: Option<Arc<Load>>,
    trace: Option<Entity<Trace>>,
    detail: Rc<RefCell<stack::Detail>>,
    position: DeckPosition,
    first_transient: Option<usize>,
    mouse_cue_down: bool,
    frames: usize,
    status: String,
    settle_until: Instant,
    musical: MusicalMetadata,
    analysis_watch: Option<gpui::Task<()>>,
}

pub(super) struct TrackUpdate(pub RowId, pub MusicalMetadata);
impl gpui::EventEmitter<TrackUpdate> for Deck {}

impl Deck {
    pub(super) fn new(
        index: usize,
        audio: Option<Rc<Audio>>,
        pool: Option<AnalysisPool>,
        effects: Entity<Effects>,
        store: Option<Rc<CueStore>>,
        settings: Entity<Settings>,
        cx: &mut Context<Self>,
    ) -> Self {
        let fader = cx.new(|_| Fader::new(index, audio.clone()));
        let volume = cx.new(|_| Volume::new(Bus::Deck(index), audio.clone()));
        let control_changes = [
            cx.observe(&fader, |_, _, cx| cx.notify()),
            cx.observe(&volume, |_, _, cx| cx.notify()),
        ];
        let deck = cx.weak_entity();
        Self {
            index,
            settings,
            pads: cx.new(|_| Pads {
                deck,
                mask: 0,
                ready: false,
            }),
            hot_cues: [None; 8],
            cue_error: None,
            store,
            fader,
            _control_changes: control_changes,
            volume,
            readouts: cx.new(|_| Readouts::default()),
            levels: [0; 2],
            audio,
            effects,
            pool,
            active: None,
            pending: None,
            trace: None,
            detail: Rc::default(),
            position: DeckPosition::default(),
            first_transient: None,
            mouse_cue_down: false,
            frames: 0,
            status: String::new(),
            settle_until: Instant::now(),
            musical: MusicalMetadata::default(),
            analysis_watch: None,
        }
    }

    pub(super) fn load_track(&mut self, track: &LibraryTrack, cx: &mut Context<Self>) {
        self.load(
            track.entry.source(),
            track.entry.analysis_files().cloned(),
            Some(track.id),
            cx,
        );
    }

    fn load(
        &mut self,
        source: TrackSource,
        files: Option<wavegraph_media::analysis_files::AnalysisFiles>,
        row: Option<RowId>,
        cx: &mut Context<Self>,
    ) {
        let path = source.name();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        self.pending = match Load::start(
            source,
            files,
            self.store.as_deref(),
            row,
            self.pool.as_ref(),
            cx,
        ) {
            Ok(load) => {
                self.status = format!("Loading {name}…");
                Some(load)
            }
            Err(error) => {
                tracing::error!(deck = self.index, %name, %error, "could not start deck load");
                self.status = format!("Couldn’t load {name}: {error}");
                None
            }
        };
        cx.notify();
    }

    fn adopt(&mut self, load: Arc<Load>, cx: &mut Context<Self>) {
        self.frames = load.media.frames();
        self.first_transient = None;
        self.trace = None;
        self.detail = Rc::default();
        // Both readers can outlive the decoder, and finish in either order.
        // Wake a paused deck only when one of its analysis results changes.
        let tempo = load.tempo().cloned();
        let key = load.key().cloned();
        let imported = load.imported.get().copied().unwrap_or_default();
        let row = load.row;
        let musical = move |timing: Option<BeatTiming>, key| {
            imported.or(MusicalMetadata {
                bpm_tenths: timing.map(|t| t.bpm),
                key,
            })
        };
        let snapshot = move || {
            (
                tempo.as_ref().map_or((None, true), |t| t.snapshot()),
                tempo.as_ref().and_then(|t| t.first_transient()),
                key.as_ref().map_or((None, true), |k| k.snapshot()),
            )
        };
        let (mut timing, mut onset, mut tonality) = snapshot();
        self.musical = musical(timing.0, tonality.0);
        if let Some(row) = row {
            cx.emit(TrackUpdate(row, self.musical));
        }
        self.effects
            .update(cx, |rack, cx| rack.set_tempo(timing.0, timing.1, cx));
        self.analysis_watch = if timing.1 && tonality.1 {
            None
        } else {
            Some(cx.spawn(async move |deck, cx| {
                while !timing.1 || !tonality.1 {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let (new_timing, new_onset, new_key) = snapshot();
                    if (timing, onset, tonality) != (new_timing, new_onset, new_key) {
                        if deck
                            .update(cx, |deck, cx| {
                                if timing != new_timing {
                                    deck.effects.update(cx, |rack, cx| {
                                        rack.set_tempo(new_timing.0, new_timing.1, cx)
                                    });
                                }
                                let values = musical(new_timing.0, new_key.0);
                                if deck.musical != values {
                                    deck.musical = values;
                                    if let Some(row) = row {
                                        cx.emit(TrackUpdate(row, values));
                                    }
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                        (timing, onset, tonality) = (new_timing, new_onset, new_key);
                    }
                }
            }))
        };
        self.active = Some(load);
        self.status.clear();
        self.refresh_cues(cx);
    }

    pub(super) fn refresh_cues(&mut self, cx: &mut Context<Self>) {
        let loaded = self.active.as_ref().and_then(|l| l.cues.as_ref()?.get());
        let bank = loaded.and_then(|result| result.as_ref().ok());
        self.cue_error = loaded
            .and_then(|result| result.as_ref().err().cloned())
            .or_else(|| bank.and_then(|bank| bank.error()));
        self.hot_cues = bank.map_or([None; 8], |bank| bank.frames());
        let mask = self
            .hot_cues
            .iter()
            .enumerate()
            .fold(0u8, |mask, (i, f)| mask | (u8::from(f.is_some()) << i));
        let ready = bank.is_some() && self.audio.is_some();
        if let Some(audio) = &self.audio {
            audio.set_pad_lights(self.index, mask);
        }
        if (self.pads.read(cx).mask, self.pads.read(cx).ready) != (mask, ready) {
            self.pads.update(cx, |pads, cx| {
                pads.mask = mask;
                pads.ready = ready;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn hot_cue(&mut self, slot: u8, clear: bool, cx: &mut Context<Self>) {
        if let Some(Ok(bank)) = self.active.as_ref().and_then(|l| l.cues.as_ref()?.get()) {
            self.transport(
                Transport::HotCue {
                    bank: bank.clone(),
                    slot,
                    clear,
                },
                cx,
            );
        } else {
            tracing::debug!(target: crate::controller::LOG_TARGET, deck = self.index, slot, clear,
                reason = ?self.cue_error, "hot cue ignored, cue bank unavailable");
        }
    }

    fn overview_trace(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let trace = self.trace.get_or_insert_with(|| {
            cx.new(|_| Trace {
                waveform: self
                    .active
                    .as_ref()
                    .and_then(|load| load.waveform().cloned()),
                color: wavegraph_dj_core::WAVEFORM_FALLBACK,
                ..Trace::default()
            })
        });
        if trace.read(cx).is_current(self.frames) {
            trace.clone().cached(StyleRefinement::default().size_full())
        } else {
            // Draw a new duration or prefix in this frame. Once the read succeeds,
            // GPUI can replay the prepared trace beneath the moving playhead.
            trace.update(cx, |trace, _| trace.frames = self.frames);
            trace.clone().into_element()
        }
    }

    fn poll_load(&mut self, cx: &mut Context<Self>) {
        let Some(load) = &self.pending else { return };
        let error = load.media.error();
        if load.media.ready().is_some() {
            if let Some(audio) = &self.audio {
                audio.load(self.index, load.media.clip().clone(), load.tempo().cloned());
            }
            let load = load.clone();
            self.pending = None;
            self.adopt(load, cx);
            self.settle();
        } else if let Some(error) = error {
            tracing::error!(deck = self.index, %error, "deck load failed");
            self.status = format!("Couldn’t load track: {error}");
            self.pending = None;
        }
    }

    fn instant_double(&mut self, drag: &DeckDrag, cx: &mut Context<Self>) {
        if drag.source == cx.weak_entity() {
            return;
        }
        let Some(source) = drag.source.upgrade() else {
            return;
        };
        let source = source.read(cx);
        // A background load may have replaced the track since the drag began.
        if !source
            .active
            .as_ref()
            .is_some_and(|load| Arc::ptr_eq(load, &drag.load))
        {
            return;
        }
        let source_index = source.index;
        let fader = source.fader.read(cx);
        let (pitch, key_lock) = (fader.value, fader.key_lock);
        self.fader
            .update(cx, |fader, cx| fader.mirror(pitch, key_lock, cx));
        // An older decode on the destination must not overwrite this double.
        self.pending = None;
        self.adopt(drag.load.clone(), cx);
        if let Some(audio) = &self.audio {
            audio.instant_double(source_index);
        }
        self.changed(cx);
    }

    fn playable_audio(&self) -> Option<&Audio> {
        self.active.as_ref()?;
        self.audio
            .as_deref()
            .filter(|audio| audio.error().is_none())
    }

    pub(super) fn transport(&mut self, action: Transport, cx: &mut Context<Self>) {
        let audio = match action {
            // Deliver releases even if the output disappeared during the gesture.
            Transport::Cue(false) | Transport::Jog(wavegraph_controller::Jog::Touch(false), ..) => {
                self.audio.as_deref()
            }
            _ => self.playable_audio(),
        };
        if let Some(audio) = audio {
            audio.transport(self.index, action);
            self.changed(cx);
        } else {
            tracing::debug!(target: crate::controller::LOG_TARGET, deck = self.index,
                loaded = self.active.is_some(), loading = self.pending.is_some(),
                audio_worker = self.audio.is_some(), output_error = ?self.audio.as_ref().and_then(|a| a.error()),
                "deck transport ignored");
        }
    }

    fn release_mouse_cue(&mut self, cx: &mut Context<Self>) {
        if core::mem::take(&mut self.mouse_cue_down) {
            self.transport(Transport::Cue(false), cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.settle();
        cx.notify();
    }

    fn settle(&mut self) {
        // Controls are consumed at an audio block boundary. Refresh through the handoff,
        // including the final seek or stop on an otherwise idle deck.
        let now = Instant::now();
        self.settle_until = now.checked_add(Duration::from_millis(150)).unwrap_or(now);
    }

    /// Finish controller loads and update the audio cue even while the decks are hidden.
    /// Request another poll only while waiting for the decoder.
    pub(super) fn poll_media(&mut self, cx: &mut Context<Self>) -> bool {
        self.poll_load(cx);
        if self.first_transient.is_none()
            && let Some(load) = &self.active
            && let Some(frame) = load.tempo().and_then(|t| t.first_transient())
        {
            if frame >= load.media.clip().available_frames() {
                return self.pending.is_some() || !load.media.clip().is_complete();
            }
            self.first_transient = Some(frame);
            if let Some(audio) = &self.audio {
                audio.refresh_cue(self.index);
                self.settle();
            }
        }
        self.pending.is_some()
    }

    /// Sample once per display frame. The detail lane, overview and clock then show
    /// the same position, including the audio engine's final frame at end-of-track.
    pub(super) fn snapshot(&mut self, online: bool, cx: &mut Context<Self>) -> (stack::Lane, bool) {
        // Read completion before duration so the last idle frame uses the final
        // sample count even if EOF arrives during this snapshot.
        let loading = self.poll_media(cx)
            || self.active.as_ref().is_some_and(|load| {
                !load.media.clip().is_complete()
                    || load
                        .waveform()
                        .is_some_and(|w| w.band_frames() < load.media.clip().available_frames())
            });
        self.frames = self.active.as_ref().map_or(0, |load| load.media.frames());
        self.position = self
            .audio
            .as_ref()
            .map_or_else(DeckPosition::default, |audio| audio.position(self.index));
        let frame = self.position.frame.min(self.frames);
        let pitch = self.fader.read(cx).value;
        let digits = Readouts::snapshot(
            COLORS[self.index],
            self.active.as_deref(),
            self.musical.bpm_tenths,
            pitch,
            frame,
            self.frames,
        );
        if *self.readouts.read(cx) != digits {
            self.readouts.update(cx, |readouts, cx| {
                *readouts = digits;
                cx.notify();
            });
        }
        let (levels, metering) = self
            .audio
            .as_ref()
            .filter(|_| online)
            .map_or(([0; 2], false), |a| a.meter(self.index));
        self.levels = levels;
        let lane = stack::Lane {
            waveform: self
                .active
                .as_ref()
                .and_then(|load| load.waveform().cloned()),
            detail: self.detail.clone(),
            hot_cues: self.hot_cues,
            frame,
            frames: self.frames,
            first_transient: self.first_transient,
            pitch,
            gain: self.volume.read(cx).gain(),
        };
        let animate = loading
            || (online && (self.position.playing || metering))
            || Instant::now() < self.settle_until;
        (lane, animate)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "Click positions are clamped to this in-memory track's frame range."
    )]
    fn seek(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.trace.as_ref().and_then(|trace| trace.read(cx).bounds) else {
            return;
        };
        if let Some(audio) = &self.audio
            && self.frames != 0
            && bounds.size.width > px(0.)
        {
            let fraction = ((x - bounds.left()) / bounds.size.width).clamp(0., 1.);
            audio.transport(
                self.index,
                Transport::Seek((f64::from(fraction) * self.frames as f64).round() as usize),
            );
            self.changed(cx);
        }
    }
}

impl Render for Deck {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trace = self.overview_trace(cx);
        let color = COLORS[self.index];
        let DeckPosition {
            frame,
            playing,
            cue: cue_point,
            ..
        } = self.position;
        let frames = self.frames;
        let ready = self.playable_audio().is_some();
        let labels = if playing {
            ["Stop deck A", "Stop deck B"]
        } else {
            ["Play deck A", "Play deck B"]
        };
        let transport = button(
            ("play", self.index),
            "▶\u{fe0e}",
            if playing && ready { color } else { BUTTON },
            ready,
        )
        .role(gpui::Role::Button)
        .aria_label(labels[self.index])
        .w(px(44.))
        .h(px(32.))
        .p_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(18.))
        .border_1()
        .border_color(rgb(if ready { color } else { BUTTON }))
        .when(ready, |el| {
            el.focusable()
                .tab_stop(true)
                .focus_visible(|s| s.border_color(rgb(INK)))
                .on_click(
                    cx.listener(|deck, _, _, cx| deck.transport(Transport::TogglePlayback, cx)),
                )
        });
        let cued = self.position.at_cue();
        let cue = button(
            ("cue", self.index),
            "CUE",
            if ready && cued { color } else { BUTTON },
            ready,
        )
        .role(gpui::Role::Button)
        .aria_label(["Cue deck A", "Cue deck B"][self.index])
        .w(px(36.))
        .h(px(32.))
        .p_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .when(ready, |el| {
            el.on_mouse_down(
                MouseButton::Left,
                cx.listener(|deck, event: &gpui::MouseDownEvent, _, cx| {
                    if event.modifiers.shift {
                        deck.transport(Transport::Rewind, cx);
                    } else {
                        deck.mouse_cue_down = true;
                        deck.transport(Transport::Cue(true), cx);
                    }
                }),
            )
        })
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|deck, _, _, cx| deck.release_mouse_cue(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|deck, _, _, cx| deck.release_mouse_cue(cx)),
        );
        // Keep small labels legible even over a white record sleeve.
        let label_ink = if self
            .active
            .as_ref()
            .is_some_and(|load| load.artwork.read(cx).has_image())
        {
            0xdce4e6
        } else {
            MUTED
        };
        let track = self.active.as_ref().and_then(|load| load.media.ready());
        let title = track.map_or("Drop a track here", |track| track.title.as_str());
        let subtitle = if let Some(error) = &self.cue_error
            && self.status.is_empty()
        {
            error.as_str()
        } else if self.status.is_empty() {
            self.active
                .as_ref()
                .and_then(|load| load.media.error())
                .unwrap_or_else(|| track.map_or("", |t| t.artist.as_str()))
        } else {
            &self.status
        };
        let mut overview = "Overview".to_owned();
        if let Some(load) = &self.active {
            let complete = load.media.clip().is_complete();
            let unknown_duration = !complete && load.media.estimated_frames().is_none();
            match load.waveform() {
                None => overview = "Waveform unavailable".into(),
                Some(_) if unknown_duration => overview = "Buffered audio".into(),
                Some(waveform) => {
                    let analyzed = waveform.frames();
                    if analyzed < frames {
                        let percent = analyzed
                            .saturating_mul(100)
                            .checked_div(frames)
                            .unwrap_or(0);
                        overview = format!("Overview · {percent}%");
                    }
                }
            }
        }
        let name = if self.index == 0 { "A" } else { "B" };
        let drop_color = rgb(if self.index == 0 { 0x284b48 } else { 0x543c2d });
        let target = cx.weak_entity();
        let wide = window.viewport_size().width >= px(960.);
        let panel = div()
            .id(("deck", self.index))
            .relative()
            .w(relative(0.26))
            .min_w(px(180.))
            .max_w(px(300.))
            .flex_shrink_0()
            .flex()
            .bg(rgb(PANEL))
            .border_t_2()
            .border_color(rgb(color))
            .drag_over::<LibraryTrack>(move |style, _, _, _| style.bg(drop_color))
            .drag_over::<DeckDrag>(move |style, drag, _, _| {
                if drag.source == target {
                    style
                } else {
                    style.bg(drop_color)
                }
            })
            .drag_over::<ExternalPaths>(move |style, paths, _, _| {
                if media::dropped_track(paths.paths()).is_some() {
                    style.bg(drop_color)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(|deck, track: &LibraryTrack, _, cx| deck.load_track(track, cx)))
            .on_drop(cx.listener(|deck, drag: &DeckDrag, _, cx| deck.instant_double(drag, cx)))
            .on_drop(cx.listener(|deck, files: &ExternalPaths, _, cx| {
                if let Some(path) = media::dropped_track(files.paths()) {
                    let source = TrackSource::local(path);
                    let files =
                        wavegraph_media::analysis_files::AnalysisFiles::adjacent(source.clone());
                    deck.load(source, Some(files), None, cx);
                } else {
                    deck.status = "Drop one supported audio file".into();
                    cx.notify();
                }
            }))
            .when_some(self.active.as_ref(), |deck, load| {
                deck.child(
                    load.artwork
                        .clone()
                        .cached(StyleRefinement::default().absolute().inset_0().size_full()),
                )
            });
        // Keep the track column in place and let the art frame the outer edge.
        let rail = StyleRefinement::default()
            .w(px(32.))
            .my(px(8.))
            .flex_shrink_0();
        let rail = self.fader.clone().cached(if self.index == 0 {
            rail.ml(px(6.))
        } else {
            rail.mr(px(6.))
        });
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .px(px(if wide { 7. } else { 4. }))
            .py(px(4.))
            .child(
                div()
                    .id(("deck-track", self.index))
                    .when_some(self.active.as_ref(), |el, load| {
                        el.cursor_grab().on_drag(
                            DeckDrag {
                                source: cx.weak_entity(),
                                load: load.clone(),
                            },
                            |drag, offset, _, cx| {
                                cx.new(|_| {
                                    let track = drag
                                        .load
                                        .media
                                        .ready()
                                        .expect("active decks have metadata");
                                    TrackDragPreview::new(track.title.clone().into(), offset)
                                })
                            },
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .bg(rgb(color))
                                    .text_color(rgb(PANEL))
                                    .px(px(5.))
                                    .child(name),
                            )
                            .child(div().min_w_0().truncate().child(title.to_string())),
                    )
                    .child(
                        div()
                            .h_5()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_sm()
                            .text_color(rgb(label_ink))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(subtitle.to_string()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .bg(rgb(PANEL))
                                    .px(px(4.))
                                    .whitespace_nowrap()
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(MUTED))
                                            .child("KEY"),
                                    )
                                    .child(super::key_badge(
                                        self.musical.key,
                                        self.settings.read(cx).values.key_notation,
                                    )),
                            ),
                    ),
            )
            .child(
                self.readouts.clone().cached(
                    StyleRefinement::default()
                        .w_full()
                        .h(px(if wide { 88. } else { 69. }))
                        .flex_shrink_0(),
                ),
            )
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(label_ink))
                    .child(div().min_w_0().truncate().child(overview)),
            )
            .child(
                div()
                    .id(("wave", self.index))
                    .relative()
                    .min_h(px(24.))
                    .max_h(px(84.))
                    .flex_1()
                    .bg(rgb(0x10171c))
                    .when(ready, |el| {
                        el.cursor_crosshair().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                this.seek(event.position.x, cx)
                            }),
                        )
                    })
                    .child(trace)
                    .child(playhead(
                        frame,
                        frames,
                        cue_point,
                        self.first_transient,
                        self.hot_cues,
                    )),
            )
            .child(
                self.pads.clone().cached(
                    StyleRefinement::default()
                        .w_full()
                        .h(px(21.))
                        .flex_shrink_0(),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.))
                    .gap_y(px(2.))
                    .bg(rgb(wavegraph_ui::palette::rack::BACK))
                    .px(px(3.))
                    .flex_shrink_0()
                    .child(transport)
                    .child(cue)
                    .child(
                        self.volume.clone().cached(
                            StyleRefinement::default()
                                .w(px(72.))
                                .h(px(32.))
                                .flex_shrink_0(),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(48.))
                            .text_size(px(9.))
                            .line_height(px(11.))
                            .text_color(rgb(label_ink))
                            .child("VU")
                            .child(meter(self.levels)),
                    ),
            );
        if self.index == 0 {
            panel.child(rail).child(body)
        } else {
            panel.child(body).child(rail)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_media::waveform::PeakPyramid;

    #[test]
    fn legacy_overview_keeps_its_shape_until_visible_bins_have_color() {
        let pcm = [[0, 128, 255, 127]; 512];
        let mut pyramid = PeakPyramid::default();
        pyramid.append(&pcm);
        let waveform = Arc::new(Waveform::default());
        waveform.restore_for_band_analysis(pyramid);
        // An estimated duration can end inside a 128-frame analysis bin.
        let mut trace = Trace {
            waveform: Some(waveform.clone()),
            frames: 129,
            ..Trace::default()
        };
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(32.)));
        assert!(trace.prepare(bounds, 1.));
        assert!(matches!(trace.paint, Some(TracePaint::Path(_))));
        waveform.append(&pcm[..129]);
        assert!(trace.is_current(129));
        waveform.append(&pcm[129..256]);
        assert!(!trace.is_current(129));
        assert!(trace.prepare(bounds, 1.));
        assert!(matches!(trace.paint, Some(TracePaint::Image(_))));
        assert!(trace.is_current(129));
    }

    #[test]
    fn overview_replays_only_the_painted_prefix_at_the_current_duration() -> Result<(), &'static str>
    {
        let waveform = Arc::new(Waveform::default());
        let mut trace = Trace {
            waveform: Some(waveform.clone()),
            frames: 1024,
            ..Trace::default()
        };
        let bounds = Bounds::new(point(px(8.), px(12.)), size(px(200.), px(32.)));
        assert!(trace.is_current(1024));

        waveform.append(&[[0, 128, 255, 127]; 256]);
        assert!(!trace.is_current(1024));
        assert!(trace.prepare(bounds, 1.));
        let Some(TracePaint::Image(image)) = &trace.paint else {
            return Err("live analysis should produce a colored overview");
        };
        let pixels = image.as_bytes(0).expect("one frame").as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] != 0));
        assert!(
            pixels
                .as_chunks::<200>()
                .0
                .iter()
                .all(|row| row[50..].iter().all(|pixel| pixel[3] == 0))
        );
        let id = image.id;
        assert!(trace.is_current(1024));
        assert!(trace.prepare(bounds, 1.));
        assert!(matches!(&trace.paint, Some(TracePaint::Image(image)) if image.id == id));

        waveform.append(&[[0; 4]; 128]);
        assert!(!trace.is_current(1024));
        assert!(trace.prepare(bounds, 1.));
        assert!(trace.is_current(1024));

        // EOF can correct an estimated duration after analysis has caught up.
        assert!(!trace.is_current(384));
        trace.frames = 384;
        assert!(trace.prepare(bounds, 2.));
        assert_eq!(
            trace.geometry,
            Some((
                bounds,
                2.,
                OverviewContent {
                    duration: 384,
                    analyzed: 384,
                    band_end: 384,
                    colored: true,
                }
            ))
        );
        assert!(trace.is_current(384));
        Ok(())
    }
}

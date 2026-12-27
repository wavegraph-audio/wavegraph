//! One desktop window for both decks and the track library.

mod deck;
mod effects;
mod envelope;
mod header;
mod headroom;
mod library_order;
mod mixer;
mod pads;
mod preferences;
mod readouts;
mod stack;

use alloc::{rc::Rc, sync::Arc};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use std::path::PathBuf;

use gpui::{
    Bounds, Context, Div, ElementId, Entity, FontWeight, IntoElement, MouseButton,
    PathPromptOptions, Pixels, Point, Render, ScrollStrategy, SharedString, Stateful,
    StyleRefinement, Subscription, Task, UniformListScrollHandle, Window, canvas, div, fill, point,
    prelude::*, px, rgb, size, uniform_list,
};
use wavegraph_controller::Control;
use wavegraph_media::key::Key;

use crate::{
    analysis::AnalysisPool,
    audio::{Audio, Pitch, Transport},
    controller,
    hot_cues::CueStore,
    media::{LibraryEntry, LibraryTrack, RowId, SongLibrary},
    preferences::{Change, KeyNotation, Preferences, Settings},
};
use deck::{COLORS, Deck, TrackUpdate};
use effects::Effects;
use header::Header;
use headroom::HeadroomLight;
use library_order::{Column, LibraryRows};
use mixer::Volume;
use wavegraph_ui::palette::rack;

const BACKGROUND: u32 = rack::INK;
const PANEL: u32 = rack::PLATE;
const LINE: u32 = rack::EDGE;
const INK: u32 = rack::TEXT;
const MUTED: u32 = rack::MUTED;
const BUTTON: u32 = rack::EDGE;
const HEADER_HEIGHT: Pixels = px(44.);
const WORDMARK_WIDTH: f32 = 200.;

/// Hand the windowed Mac header's background gestures to AppKit.
fn titlebar_drag_region(window: &Window) -> Option<Div> {
    (cfg!(target_os = "macos") && !window.is_fullscreen()).then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(HEADER_HEIGHT)
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
    })
}

fn button(id: impl Into<ElementId>, label: &'static str, bg: u32, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_3()
        .py_1()
        .bg(rgb(bg))
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if bg == BUTTON { INK } else { BACKGROUND }))
        .when(enabled, |el| el.cursor_pointer().hover(|s| s.opacity(0.82)))
        .when(!enabled, |el| el.opacity(0.5))
        .child(label)
}

fn column_cell(column: Column) -> Div {
    match column {
        Column::Title | Column::Artist | Column::Album => {
            div().flex_1().min_w_0().truncate().pr_3()
        }
        Column::Bpm => div()
            .w(px(64.))
            .flex_shrink_0()
            .text_right()
            .whitespace_nowrap(),
        Column::Key => div()
            .w(px(48.))
            .flex_shrink_0()
            .flex()
            .justify_end()
            .items_center(),
    }
}

// Relative minor/major pairs share a hue, with a lighter tint on the B ring.
const KEY_COLORS: [u32; 24] = [
    0xb29aff, 0xd5c4ff, 0xd58bf1, 0xe9c1f9, 0xf38ccf, 0xffbedf, 0xff92a2, 0xffc3ca, 0xff9c72,
    0xffcab1, 0xf8b556, 0xffda99, 0xe4cf59, 0xf6e9a5, 0xb2d66b, 0xd8ebaa, 0x78d397, 0xb8eacb,
    0x64cfbe, 0xafe6db, 0x70c8e4, 0xafe4f3, 0x89aff7, 0xbdd3ff,
];

fn key_badge(key: Option<Key>, notation: KeyNotation) -> Div {
    let badge = div()
        .w(px(31.))
        .flex_shrink_0()
        .text_center()
        .text_size(px(12.))
        .line_height(px(17.))
        .font_weight(FontWeight::BOLD);
    match key {
        Some(key) => badge
            .bg(rgb(KEY_COLORS[key.camelot_index()]))
            .text_color(rgb(BACKGROUND))
            .child(notation.label(key)),
        None => badge.text_color(rgb(MUTED)).child("—"),
    }
}

struct Performance {
    waveforms: stack::Stack,
    decks: [Entity<Deck>; 2],
    audio: Option<Rc<Audio>>,
    online: bool,
    crossfade: f32,
    fader_bounds: Rc<Cell<Bounds<Pixels>>>,
    dragging_fader: bool,
    _subscriptions: [Subscription; 2],
}

impl Performance {
    fn new(decks: [Entity<Deck>; 2], audio: Option<Rc<Audio>>, cx: &mut Context<Self>) -> Self {
        let subscriptions = decks
            .each_ref()
            .map(|deck| cx.observe(deck, |_, _, cx| cx.notify()));
        Self {
            waveforms: Default::default(),
            decks,
            online: audio.is_some(),
            audio,
            crossfade: 0.5,
            fader_bounds: Rc::default(),
            dragging_fader: false,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for Performance {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The performance area grows within measured deck and library bounds."
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let [(left, run_left), (right, run_right)] = self
            .decks
            .each_ref()
            .map(|deck| deck.update(cx, |deck, cx| deck.snapshot(self.online, cx)));
        if run_left || run_right {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let compact = viewport.width < px(960.);
        let min_height = if compact { 244. } else { 264. };
        div()
            .flex()
            .flex_shrink_0()
            .w_full()
            .h((viewport.height * 0.39).clamp(px(min_height), px(360.)))
            .gap_1()
            .child(self.decks[0].clone())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(self.waveforms.render([left, right], window, cx))
                    .child(self.mixer(compact, cx)),
            )
            .child(self.decks[1].clone())
    }
}

struct Library {
    decks: [Entity<Deck>; 2],
    settings: Entity<Settings>,
    tracks: SongLibrary,
    rows: LibraryRows,
    _analysis: [Subscription; 2],
    scroll: UniformListScrollHandle,
    scan_id: u64,
    library_status: LibraryStatus,
}

enum LibraryStatus {
    Empty,
    Reading(String),
    Ready(String),
    Failed(String),
}

impl LibraryStatus {
    fn text(&self) -> &str {
        match self {
            Self::Empty => "Choose a music folder",
            Self::Reading(text) | Self::Ready(text) | Self::Failed(text) => text,
        }
    }
}

pub(crate) struct DjApp {
    performance: Entity<Performance>,
    header: Entity<Header>,
    effects: [Entity<Effects>; 2],
    library: Entity<Library>,
    settings: Entity<Settings>,
    audio: Option<Rc<Audio>>,
    audio_error: Option<String>,
    _controller: Task<()>,
    _cue_updates: Option<Task<()>>,
}

impl DjApp {
    pub(crate) fn new(
        audio: Result<Audio, String>,
        pool: Option<AnalysisPool>,
        initial_path: Option<PathBuf>,
        preferences: Result<Preferences, confy::ConfyError>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (audio, audio_error) = match audio {
            Ok(audio) => (Some(Rc::new(audio)), None),
            Err(error) => {
                tracing::error!(%error, "could not start audio worker");
                (None, Some(format!("Audio output unavailable: {error}")))
            }
        };
        let master = cx.new(|_| Volume::new(crate::audio::Bus::Master, audio.clone()));
        let headroom = cx.new(|_| HeadroomLight::default());
        let header = cx.new(|cx| Header::new(master, headroom.clone(), cx));
        cx.observe(&header, |_, _, cx| cx.notify()).detach();
        let effects: [_; 2] =
            core::array::from_fn(|index| cx.new(|_| Effects::new(index, audio.clone())));
        let (store, updates) = match CueStore::new() {
            Ok((store, updates)) => (Some(Rc::new(store)), Some(updates)),
            Err(error) => {
                tracing::error!(%error, "hot cue storage unavailable");
                (None, None)
            }
        };
        if let Some(store) = store.clone() {
            let audio = audio.clone();
            // The last window and its DjApp can already be gone when GPUI quits.
            gpui::App::on_app_quit(cx, move |_| {
                if let Some(audio) = &audio {
                    audio.flush();
                }
                store.flush();
                core::future::ready(())
            })
            .detach();
        }
        let settings = cx.new(|cx| Settings::new(preferences, cx));
        let decks = core::array::from_fn(|index| {
            cx.new(|cx| {
                Deck::new(
                    index,
                    audio.clone(),
                    pool.clone(),
                    effects[index].clone(),
                    store.clone(),
                    settings.clone(),
                    cx,
                )
            })
        });
        let performance = cx.new(|cx| Performance::new(decks.clone(), audio.clone(), cx));
        let cue_updates = updates.map(|updates| {
            let decks = decks.clone();
            cx.spawn(async move |_, cx| {
                while updates.recv().await.is_ok() {
                    for deck in &decks {
                        deck.update(cx, |deck, cx| deck.refresh_cues(cx));
                    }
                }
            })
        });
        let initial_path = initial_path.or_else(|| {
            settings
                .read(cx)
                .values
                .library_folder()
                .map(ToOwned::to_owned)
        });
        let library = cx.new(|cx| Library::new(decks, settings.clone(), initial_path, cx));
        let positions = audio.as_ref().map(|audio| audio.positions_snapshot());
        let snapshot = move || {
            positions
                .as_ref()
                .map_or_else(Default::default, |read| read())
        };
        let reconnect = Arc::new(AtomicBool::new(false));
        let request = reconnect.clone();
        gpui::App::on_action(cx, move |_: &crate::ReconnectMidiController, _| {
            request.store(true, Ordering::Relaxed);
        });
        let controller = cx.spawn(async move |app, cx| {
            loop {
                match controller::listen(snapshot.clone(), reconnect.clone()) {
                    Ok(events) => {
                        let mut delayed = false;
                        while let Ok(first) = events.recv().await {
                            if let Err(error) = app.update(cx, |app, cx| {
                                // Coalesce UI notifications for packets already in this MIDI burst.
                                let burst = core::iter::once(first)
                                    .chain(core::iter::from_fn(|| events.try_recv().ok())).take(64);
                                for event in burst {
                                    let (control, ticks_per_turn) = event.dispatch(events.len(), &mut delayed);
                                    app.control(control, ticks_per_turn, cx);
                                }
                            }) {
                                tracing::debug!(target: controller::LOG_TARGET, %error, "MIDI UI receiver closed");
                                return;
                            }
                        }
                        tracing::error!(target: controller::LOG_TARGET, "MIDI worker exited, restarting");
                    }
                    Err(error) => {
                        tracing::error!(target: controller::LOG_TARGET, %error, "could not start MIDI worker, retrying");
                    }
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        });
        let app = Self {
            performance,
            header,
            effects,
            library,
            settings,
            audio,
            audio_error,
            _controller: controller,
            _cue_updates: cue_updates,
        };
        // The desktop audio backend follows the default device even while both decks are idle.
        // Redraw on disconnect/reconnect without continuously animating a stopped deck.
        if app.audio.is_some() {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |app, cx| {
                loop {
                    executor.timer(Duration::from_secs(1)).await;
                    if app
                        .update(cx, |app, cx| {
                            let Some(output) = &app.audio else { return };
                            headroom
                                .update(cx, |light, cx| light.sample(output.take_headroom(), cx));
                            let error = output.error();
                            if error != app.audio_error {
                                app.audio_error = error;
                                app.performance.update(cx, |performance, cx| {
                                    performance.online = app.audio_error.is_none();
                                    cx.notify();
                                });
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        app
    }

    fn control(&mut self, control: Control, ticks_per_turn: u16, cx: &mut Context<Self>) {
        let decks = &self.performance.read(cx).decks;
        match control {
            Control::PlayPause(id) => decks[id.index()]
                .clone()
                .update(cx, |deck, cx| deck.transport(Transport::TogglePlayback, cx)),
            Control::Cue(id, down) => decks[id.index()]
                .clone()
                .update(cx, |deck, cx| deck.transport(Transport::Cue(down), cx)),
            Control::HotCue {
                deck: id,
                slot,
                clear,
            } => decks[id.index()]
                .clone()
                .update(cx, |deck, cx| deck.hot_cue(slot, clear, cx)),
            Control::Rewind(id) => decks[id.index()]
                .clone()
                .update(cx, |deck, cx| deck.transport(Transport::Rewind, cx)),
            Control::Jog {
                deck: id,
                shifted,
                gesture,
            } => decks[id.index()].clone().update(cx, |deck, cx| {
                deck.transport(Transport::Jog(gesture, shifted, ticks_per_turn), cx)
            }),
            Control::Tempo(id, value) => decks[id.index()]
                .read(cx)
                .fader
                .clone()
                .update(cx, |fader, cx| fader.set(Pitch::from_midi(value), cx)),
            Control::Volume(id, value) => decks[id.index()]
                .read(cx)
                .volume
                .clone()
                .update(cx, |volume, cx| volume.set(Volume::from_midi(value), cx)),
            Control::Load(deck) => self
                .library
                .update(cx, |library, cx| library.load_selected(deck.index(), cx)),
            Control::Crossfader(value) => self.performance.update(cx, |performance, cx| {
                // The center detent must yield equal gain on both buses.
                performance.set_crossfader(
                    if value == 64 {
                        0.5
                    } else {
                        f32::from(value) / 127.
                    },
                    cx,
                );
            }),
            Control::Browse(detents) => self
                .library
                .update(cx, |library, cx| library.browse(detents, cx)),
            _ => {
                tracing::info!(target: controller::LOG_TARGET, ?control, "no DJ binding for MIDI control")
            }
        }
    }
}

impl Library {
    fn new(
        decks: [Entity<Deck>; 2],
        settings: Entity<Settings>,
        initial_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let analysis = decks.each_ref().map(|deck| {
            cx.subscribe(deck, |library, _, update: &TrackUpdate, cx| {
                let TrackUpdate(row, music) = *update;
                if row.mount == library.tracks.generation() && library.rows.update(row.index, music)
                {
                    cx.notify();
                }
            })
        });
        let mut library = Self {
            decks,
            settings,
            tracks: SongLibrary::default(),
            rows: LibraryRows::default(),
            _analysis: analysis,
            scroll: UniformListScrollHandle::new(),
            scan_id: 0,
            library_status: LibraryStatus::Empty,
        };
        if let Some(path) = initial_path {
            library.scan(path, cx);
        }
        library
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open music folder".into()),
        });
        cx.spawn(async move |app, cx| {
            let result = picker.await;
            let _ = app.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        app.scan(path, cx);
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    app.library_status =
                        LibraryStatus::Failed(format!("Couldn’t open folder picker: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn scan(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.scan_id = self.scan_id.wrapping_add(1);
        let request = self.scan_id;
        let folder = path.display().to_string();
        self.library_status = LibraryStatus::Reading(format!("Reading {folder}…"));
        let entries = cx.background_executor().spawn(async move {
            let path = std::path::absolute(path)?;
            let directory = path.is_dir();
            #[cfg(feature = "onelibrary")]
            let selection = SongLibrary::from_selection_with_key(
                &path,
                std::env::var("WAVEGRAPH_ONELIBRARY_KEY").ok().as_deref(),
            );
            #[cfg(not(feature = "onelibrary"))]
            let selection = SongLibrary::from_selection(&path);
            selection.map(|tracks| {
                let tracks = tracks.with_analysis_files();
                let music = tracks
                    .entries()
                    .iter()
                    .map(LibraryEntry::musical_metadata)
                    .collect();
                let rows =
                    LibraryRows::new(tracks.entries().iter().map(LibraryEntry::track), music);
                (tracks, rows, directory.then_some(path))
            })
        });
        cx.spawn(async move |app, cx| {
            let result = entries.await;
            let _ = app.update(cx, |app, cx| {
                if app.scan_id != request {
                    return;
                }
                match result {
                    Ok((tracks, mut rows, directory)) => {
                        rows.sort = app.rows.sort;
                        app.tracks = tracks;
                        app.rows = rows;
                        let mut status =
                            format!("{} tracks · {folder}", app.tracks.entries().len());
                        if let Some(notice) = app.tracks.notice() {
                            status.push_str(&format!(" · {notice}"));
                        }
                        app.library_status = LibraryStatus::Ready(status);
                        if let Some(directory) = directory {
                            app.settings.update(cx, |settings, cx| {
                                settings.change(Change::LibraryFolder(directory), cx)
                            });
                        }
                    }
                    Err(error) => {
                        tracing::error!(%folder, %error, "could not read music library");
                        app.library_status =
                            LibraryStatus::Failed(format!("Couldn’t read {folder}: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.rows.selected_row() {
            let track = self.track(i);
            self.decks[index].update(cx, |deck, cx| deck.load_track(&track, cx));
        } else {
            tracing::debug!(target: controller::LOG_TARGET, deck = index, "load ignored, no selected library track");
        }
    }

    fn track(&self, index: usize) -> LibraryTrack {
        LibraryTrack {
            id: RowId {
                mount: self.tracks.generation(),
                index,
            },
            entry: self.tracks.entries()[index].clone(),
        }
    }

    fn browse(&mut self, detents: i8, cx: &mut Context<Self>) {
        let Some(last) = self.tracks.entries().len().checked_sub(1) else {
            tracing::debug!(target: controller::LOG_TARGET, detents, "browse ignored, empty library");
            return;
        };
        let index = match self.rows.selected {
            Some(current) => current.saturating_add_signed(isize::from(detents)),
            // With no selection, the first clockwise detent selects the first track.
            None => usize::try_from(detents.saturating_sub(1)).unwrap_or(0),
        }
        .min(last);
        self.rows.selected = Some(index);
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }
}

impl Performance {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The fader normalizes bounded screen coordinates after checking its width."
    )]
    fn fader_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.fader_bounds.get();
        if bounds.size.width <= px(0.) {
            return;
        }
        self.set_crossfader(((x - bounds.left()) / bounds.size.width).clamp(0., 1.), cx);
    }

    fn set_crossfader(&mut self, position: f32, cx: &mut Context<Self>) {
        self.crossfade = position;
        if let Some(audio) = &self.audio {
            audio.set_crossfader(self.crossfade);
        }
        cx.notify();
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "All fader geometry is in logical screen pixels."
    )]
    fn mixer(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let bounds_cache = self.fader_bounds.clone();
        let fraction = self.crossfade;
        div()
            .relative()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap_3()
            .py_1()
            .text_xs()
            .text_color(rgb(MUTED))
            .when(!compact, |el| {
                el.child(div().absolute().left_2().child("Crossfader"))
            })
            .child(div().text_color(rgb(COLORS[0])).child("A"))
            .child(
                div()
                    .id("crossfader")
                    .w(px(176.))
                    .h(px(24.))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, ev: &gpui::MouseDownEvent, _, cx| {
                            app.dragging_fader = true;
                            app.fader_at(ev.position.x, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(|app, ev: &gpui::MouseMoveEvent, _, cx| {
                        if ev.dragging() && app.dragging_fader {
                            app.fader_at(ev.position.x, cx);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.dragging_fader = false),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.dragging_fader = false),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| bounds_cache.set(bounds),
                            move |bounds, (), window, _| {
                                let width = bounds.size.width;
                                let y = bounds.center().y;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.left(), y - px(2.)),
                                        size(width, px(4.)),
                                    ),
                                    rgb(LINE),
                                ));
                                let head = bounds.left() + (width - px(8.)) * fraction;
                                window.paint_quad(fill(
                                    Bounds::new(point(head, y - px(8.)), size(px(8.), px(16.))),
                                    rgb(INK),
                                ));
                            },
                        )
                        .size_full(),
                    ),
            )
            .child(div().text_color(rgb(COLORS[1])).child("B"))
    }
}

struct TrackDragPreview {
    title: SharedString,
    offset: Point<Pixels>,
}

impl TrackDragPreview {
    fn new(title: SharedString, offset: Point<Pixels>) -> Self {
        Self { title, offset }
    }
}

impl Render for TrackDragPreview {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "The preview is positioned in logical window coordinates."
    )]
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let width = px(176.);
        let gap = px(8.);
        // GPUI anchors the drag view at the source element's offset to the cursor.
        let x = if window.mouse_position().x + width + gap > window.viewport_size().width {
            self.offset.x - width - gap
        } else {
            self.offset.x + gap
        };
        div().child(
            div()
                .relative()
                .left(x)
                .top(self.offset.y + gap)
                .w(width)
                .px_2()
                .py_1()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(LINE))
                .text_color(rgb(INK))
                .text_sm()
                .truncate()
                .child(self.title.clone()),
        )
    }
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.rows.selected.is_some();
        let notation = self.settings.read(cx).values.key_notation;
        let rows = uniform_list(
            "tracks",
            self.tracks.entries().len(),
            cx.processor(move |app, range: core::ops::Range<usize>, _, cx| {
                range
                    .map(|position| {
                        let i = app.rows.row(position);
                        let track = app.tracks.entries()[i].track();
                        let drag = app.track(i);
                        let mount = drag.id.mount;
                        let music = app.rows.music(i);
                        let bpm = music.bpm_tenths.map_or_else(
                            || "—".to_owned(),
                            |n| format!("{}.{}", n.get() / 10, n.get() % 10),
                        );
                        let selected = app.rows.selected == Some(position);
                        div()
                            .id(("track", i))
                            .w_full()
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .px_3()
                            .text_sm()
                            .border_b_1()
                            .border_color(rgb(0x2b343c))
                            .bg(rgb(if selected { 0x334951 } else { BACKGROUND }))
                            .when(!selected, |el| el.hover(|style| style.bg(rgb(PANEL))))
                            .cursor_grab()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if app.tracks.generation() == mount {
                                    app.rows.select(i, position);
                                    cx.notify();
                                }
                            }))
                            .on_drag(drag, |track: &LibraryTrack, offset, _, cx| {
                                cx.new(|_| {
                                    TrackDragPreview::new(
                                        track.entry.track().title.clone().into(),
                                        offset,
                                    )
                                })
                            })
                            .child(column_cell(Column::Title).child(track.title.clone()))
                            .child(column_cell(Column::Artist).child(track.artist.clone()))
                            .child(column_cell(Column::Album).child(track.album.clone()))
                            .child(column_cell(Column::Bpm).child(bpm))
                            .child(column_cell(Column::Key).child(key_badge(music.key, notation)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .w_full()
        .flex_1()
        .min_h_0()
        .track_scroll(&self.scroll);
        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .child(self.toolbar(selected, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .px_3()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .children(Column::ALL.map(|column| self.column_header(column, cx))),
            )
            .child(rows)
    }
}

impl Render for DjApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drag_region = titlebar_drag_region(window);
        let has_traffic_lights = drag_region.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(INK))
            .child(
                div()
                    .flex()
                    .items_center()
                    .relative()
                    .bg(rgb(rack::BACK))
                    .border_b_1()
                    .border_color(rgb(rack::EDGE))
                    .h(HEADER_HEIGHT)
                    .flex_shrink_0()
                    .justify_center()
                    .children(drag_region)
                    .child(
                        self.header
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    )
                    .when_some(self.audio_error.clone(), |el, error| {
                        el.child(
                            div()
                                .absolute()
                                .left_2()
                                .max_w(gpui::relative(0.30))
                                .when(has_traffic_lights, |status| {
                                    status
                                        .left(px(84.))
                                        .right(gpui::relative(0.5))
                                        .mr(px(WORDMARK_WIDTH / 2. + 8.))
                                })
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(COLORS[1]))
                                .child(error),
                        )
                    }),
            )
            .map(|body| {
                if self.header.read(cx).preferences_open {
                    body.on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            app.toggle_preferences(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(self.preferences_page(window, cx))
                } else {
                    body.child(self.performance.clone())
                        .child(div().flex().flex_shrink_0().gap_1().my(px(2.)).children(
                            self.effects.iter().map(|rack| {
                                rack.clone().cached(
                                    StyleRefinement::default()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(effects::HEIGHT)),
                                )
                            }),
                        ))
                        .child(
                            self.library
                                .clone()
                                .cached(StyleRefinement::default().flex_1().min_h_0().w_full()),
                        )
                }
            })
    }
}

impl Library {
    fn column_header(&self, column: Column, cx: &Context<Self>) -> Stateful<Div> {
        let active = self.rows.sort.column == column;
        let label = column.label();
        let heading: SharedString = if active {
            format!(
                "{label} {}",
                if self.rows.sort.descending {
                    "▾"
                } else {
                    "▴"
                }
            )
            .into()
        } else {
            label.into()
        };
        column_cell(column)
            .id(("library-header", column as usize))
            .h_full()
            .flex()
            .items_center()
            .when(matches!(column, Column::Bpm | Column::Key), |el| {
                el.justify_end()
            })
            .cursor_pointer()
            .when(active, |el| {
                el.text_color(rgb(INK)).font_weight(FontWeight::SEMIBOLD)
            })
            .hover(|style| style.text_color(rgb(rack::LEVEL)))
            .on_click(cx.listener(move |library, _, _, cx| {
                library.rows.sort_by(column);
                if let Some(position) = library.rows.selected {
                    library
                        .scroll
                        .scroll_to_item(position, ScrollStrategy::Nearest);
                }
                cx.notify();
            }))
            .child(heading)
    }

    fn toolbar(&self, selected: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_2()
            .bg(rgb(PANEL))
            .px_3()
            .py_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Library"))
            .child(
                button("open-folder", "Open folder", BUTTON, true)
                    .on_click(cx.listener(|app, _, _, cx| app.choose_folder(cx))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.library_status.text().to_owned()),
            )
            .children(
                ["Load A", "Load B"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        button(("load", i), label, COLORS[i], selected).when(selected, |el| {
                            el.on_click(cx.listener(move |app, _, _, cx| app.load_selected(i, cx)))
                        })
                    }),
            )
    }
}

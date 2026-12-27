//! A two-deck WaveGraph player with a single-window music library.
#![forbid(unsafe_code)]

extern crate alloc;

mod analysis;
mod artwork;
mod audio;
mod controller;
mod fx;
mod hot_cues;
mod icon;
mod loader;
mod media;
mod preferences;
mod startup;
mod ui;

use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, WindowBounds, WindowOptions, actions, px, size,
};
use std::path::PathBuf;

actions!(
    wavegraph_dj,
    [
        /// Close the decks and quit the desktop application.
        Quit,
        /// Reopen the system MIDI clients for controller input and feedback.
        ReconnectMidiController
    ]
);

fn main() {
    let mut args = std::env::args_os().skip(1);
    let initial_path = args.next();
    if initial_path
        .as_deref()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("Usage: wavegraph-dj [MUSIC_FOLDER | AUDIO_FILE]");
        return;
    }
    if args.next().is_some() {
        eprintln!("Usage: wavegraph-dj [MUSIC_FOLDER | AUDIO_FILE]");
        std::process::exit(2);
    }
    let initial_path = initial_path.map(PathBuf::from);
    let (log_guard, dropped) = init_tracing();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        debug_assertions = cfg!(debug_assertions),
        "starting WaveGraph DJ"
    );
    gpui_platform::application().run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        icon::set_dock_icon();
        cx.on_action(|_: &Quit, cx| cx.quit());
        let quit_key = if cfg!(target_os = "macos") {
            "cmd-q"
        } else {
            "ctrl-q"
        };
        let reconnect_key = if cfg!(target_os = "macos") {
            "cmd-alt-r"
        } else {
            "ctrl-alt-r"
        };
        cx.bind_keys([
            KeyBinding::new(quit_key, Quit, None),
            KeyBinding::new(reconnect_key, ReconnectMidiController, None),
        ]);
        cx.set_menus([Menu::new("WaveGraph DJ").items([
            MenuItem::action("Reconnect MIDI Controller", ReconnectMidiController),
            MenuItem::action("Quit WaveGraph DJ", Quit),
        ])]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1100.), px(740.)), cx);
        let options = WindowOptions {
            #[cfg(target_os = "linux")]
            app_id: Some("org.wavegraph.dj".into()),
            #[cfg(target_os = "linux")]
            icon: Some(icon::window_icon()),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(680.), px(480.))),
            #[cfg(target_os = "macos")]
            titlebar: Some(gpui::TitlebarOptions {
                appears_transparent: true,
                // Center the standard window buttons in the 44-point DJ header.
                traffic_light_position: Some(gpui::point(px(14.), px(15.))),
                ..Default::default()
            }),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            ..WindowOptions::default()
        };
        startup::open(initial_path, options, cx);
    });
    // The nonblocking writer can discard lines under load. Report an incomplete
    // capture directly after draining it, even if its queue was full.
    drop(log_guard);
    let count = dropped.dropped_lines();
    if count != 0 {
        eprintln!("ERROR diagnostic capture dropped {count} log lines");
    }
}

fn init_tracing() -> (
    tracing_appender::non_blocking::WorkerGuard,
    tracing_appender::non_blocking::ErrorCounter,
) {
    use std::io::{self, IsTerminal as _};
    use tracing_subscriber::EnvFilter;

    let stderr = io::stderr();
    let ansi = stderr.is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
        .buffered_lines_limit(1024)
        .finish(stderr);
    let dropped = writer.error_counter();
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,wavegraph_dj=info,wavegraph::audio=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(ansi)
        .with_writer(writer)
        .init();
    (guard, dropped)
}

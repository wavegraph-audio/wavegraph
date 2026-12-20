//! Route AppKit's Quit action through the rack's unsaved-project prompt.

use super::{AppEvent, EventLoop, EventLoopProxy, Result};
use core::cell::OnceCell;
use objc2::{MainThreadMarker, define_class, extern_methods, rc::Retained, runtime::AnyObject};
use objc2_app_kit::NSApplication;

thread_local! {
    static QUIT: OnceCell<EventLoopProxy<AppEvent>> = const { OnceCell::new() };
}

// The application menu, Command-Q, and the Dock all use -[NSApplication terminate:].
// Winit 0.30 owns the application delegate, including its launch and shutdown callbacks.
// Preserve that delegate and override just this action on our own application class.
define_class!(
    // SAFETY: The subclass inherits NSApplication's main-thread restriction.
    #[unsafe(super(NSApplication))]
    #[name = "WG338Application"]
    struct RackApplication;

    impl RackApplication {
        // SAFETY: Match NSApplication's terminate: signature, including the nullable sender.
        #[unsafe(method(terminate:))]
        fn request_quit(&self, _sender: Option<&AnyObject>) {
            QUIT.with(|slot| {
                if let Some(proxy) = slot.get() {
                    let _ = proxy.send_event(AppEvent::CloseRequested);
                }
            });
        }
    }
);

impl RackApplication {
    extern_methods!(
        // SAFETY: Use NSApplication's signature with our subclass as the
        // receiver. An existing singleton may belong to a different class.
        #[unsafe(method(sharedApplication))]
        fn shared_application(mtm: MainThreadMarker) -> Retained<NSApplication>;
    );
}

pub(super) fn event_loop() -> Result<EventLoop<AppEvent>> {
    // Create AppKit's singleton through the subclass before winit asks for it.
    let main = MainThreadMarker::new().ok_or("AppKit requires the main thread")?;
    let application = RackApplication::shared_application(main);
    if application.downcast_ref::<RackApplication>().is_none() {
        return Err("another application class initialized AppKit first".into());
    }
    let events = EventLoop::<AppEvent>::with_user_event().build()?;
    QUIT.with(|slot| slot.set(events.create_proxy()))
        .map_err(|_| "WG-338 already has an event loop")?;
    Ok(events)
}

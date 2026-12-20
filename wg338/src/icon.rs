//! Native application identity for the splash and the rack.
use winit::window::{Window, WindowAttributes};

pub(super) fn window_attributes() -> WindowAttributes {
    let attributes = Window::default_attributes();

    #[cfg(target_os = "linux")]
    let attributes = {
        use winit::{platform::wayland::WindowAttributesExtWayland, window::Icon};

        const RGBA: &[u8; 128 * 128 * 4] = include_bytes!("../assets/icon/wg338-128.rgba");
        let icon = Icon::from_rgba(RGBA.to_vec(), 128, 128).expect("128 × 128 RGBA icon");
        // Winit shares its application name between Wayland's app_id and X11's WM_CLASS.
        attributes
            .with_name("org.wavegraph.wg338", "wg338")
            .with_window_icon(Some(icon))
    };

    #[cfg(target_os = "windows")]
    let attributes = {
        use winit::{
            platform::windows::{IconExtWindows, WindowAttributesExtWindows},
            window::Icon,
        };

        // Explorer reads this same icon group from the executable.
        let icon = |size| Icon::from_resource(1, Some((size, size).into())).ok();
        attributes
            .with_window_icon(icon(32))
            .with_taskbar_icon(icon(64))
    };

    attributes
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn cargo_links_the_executable_icon() {
    use winit::{platform::windows::IconExtWindows, window::Icon};

    Icon::from_resource(1, None).expect("WG-338 icon group in the Cargo-built binary");
}

#[cfg(target_os = "macos")]
pub(super) fn set_dock_icon() -> super::Result<()> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{NSBundle, NSData, ns_string};

    // Only defer to Launch Services for an executable in an app bundle with
    // a declared icon. A standalone Cargo executable gets the embedded PNG.
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.ends_with("Contents/MacOS")
        && NSBundle::mainBundle()
            .infoDictionary()
            .is_some_and(|info| info.objectForKey(ns_string!("CFBundleIconFile")).is_some())
    {
        return Ok(());
    }
    let main = MainThreadMarker::new().ok_or("AppKit requires the main thread")?;
    let data = NSData::with_bytes(include_bytes!("../assets/icon/wg338-1024.png"));
    let image = NSImage::initWithData(main.alloc(), &data).ok_or("invalid WG-338 icon")?;
    let app = NSApplication::sharedApplication(main);
    // SAFETY: Both objects are live on the AppKit main thread and the image is non-nil.
    #[expect(unsafe_code, reason = "objc2 marks the AppKit icon setter unsafe")]
    unsafe {
        app.setApplicationIconImage(Some(&image));
    }
    Ok(())
}

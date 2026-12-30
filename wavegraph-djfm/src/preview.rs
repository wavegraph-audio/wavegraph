//! Render sixteen bars of the hardware mixer and its LCD on the host.
//! An optional directory defaults to djfm-preview. Pass --frames to save
//! all 900 PPM images at 30 fps alongside the interleaved stereo mix.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The 30-second take has 1,323,540 stereo frames, 900 images, and 512 panel ticks. All clock products fit in u32."
)]

use crate::{
    audio::{Block, Mixer, Storage},
    controls::{Controls, PanelRouter},
    screen::Screen,
};
use fm1_controls::{Button, Encoder, PianoKey, Scan, Switch};
use std::{
    env,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::PathBuf,
};
use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, Render};
use wavegraph_ui::embedded_graphics::pixelcolor::{Rgb565, Rgb888, RgbColor};

// Round the DAC's 24 MHz / 544 clock once for integer-rate PCM players.
const RATE: usize = 44_118;
const FRAMES: usize = RATE * 30;
const FPS: usize = 30;
const STILLS: [usize; 5] = [120, 195, 285, 442, 550];

/// Sample the performance at eight panel sweeps per quarter note. Pair
/// each simulated switch snapshot with the detents from that same sweep.
fn perform(controls: &mut Controls, router: &mut PanelRouter, tick: usize) {
    use Button::{Env, Fx, Play, Rec, Sel};
    use Encoder::{Algorithm, Knob1, Knob2, Knob3, Knob4, Presets};

    let beat = tick / 8;
    let sub = tick % 8;
    let buttons: &[Button] = match (beat, sub) {
        (0 | 8 | 55, 0) => &[Play],
        (7, 0) => &[Rec],
        (12, 0) => &[Env],
        (16, 0) => &[Fx, Sel],
        (24 | 25 | 34 | 46, 0) => &[Sel],
        (28, 0) => &[Sel, Env],
        (48, 0) => &[Fx],
        _ => &[],
    };

    // Scratch the cued record forward and back over the first acid line.
    // Clear the platter with a released panel sweep before cueing B again.
    let key = match (beat, sub) {
        (5, 0..4) => Some(PianoKey::WHITE[15]),
        (6, 0..4) => Some(PianoKey::WHITE[14]),
        _ => None,
    };
    if sub == 4 && matches!(beat, 5 | 6) {
        controls.scan(router, &Scan::default());
        return;
    }
    let mut now: Vec<_> = buttons.iter().copied().map(Switch::Button).collect();
    now.extend(key.map(Switch::Piano));
    let before = if sub == 0 { &[][..] } else { now.as_slice() };
    controls.route(
        router,
        &Scan::from_switches(before, &now),
        |encoder| match (encoder, beat, sub) {
            // Lower B for the scratch, launch on bar three, and blend.
            (Presets, 4 | 25 | 35 | 56, 0) => 1,
            // Target A on the PLAY sweep itself. The controller is
            // still fading toward B and will return focus to it.
            (Presets, 16 | 34 | 46 | 55, 0) => -1,
            (Knob3, 4, 0) => -23,
            (Knob3, 8..12, 0 | 2 | 4 | 6) => 1,
            (Knob2, 8..12, 0 | 4) => -1,

            // Sweep A's high-pass through a half-beat echo. Follow with
            // an accelerating slicer fill on B.
            (Knob1, 16..20, 0 | 2 | 4 | 6) => 1,
            (Knob1, 20..24, 0 | 2 | 4 | 6) | (Knob4, 16 | 25..=27, 0) | (Algorithm, 25, 0) => -1,
            (Algorithm, 34, 0) => 2,

            // Bring up B's reverb while A's flanger is engaged.
            (Knob2, 35..40, 0 | 2 | 4 | 6) => 1,
            (Knob2, 40..45, 0 | 2 | 4 | 6) => -1,

            // A drops its kick at bar thirteen. Pull its remaining 27
            // detents out, lift B to its starting gain, then pitch up
            // and fade B from 70 to zero over the last 35 ticks.
            (Knob2, 48..55, 0 | 2 | 4 | 6) if tick < 48 * 8 + 54 => -1,
            (Knob3, 48..55, 0) | (Knob4, 56..60, _) => 1,
            (Knob3, _, _) if tick >= 64 * 8 - 35 => -1,
            _ => 0,
        },
    );
    debug_assert_eq!(
        controls.leds(&mut Default::default(), 0).is_on(Env),
        controls.bank != crate::controls::Bank::Fx
    );
}

fn image(file: File, pixels: &[Rgb565]) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    out.write_all(b"P6\n240 240\n255\n")?;
    for &pixel in pixels {
        let rgb = Rgb888::from(pixel);
        out.write_all(&[rgb.r(), rgb.g(), rgb.b()])?;
    }
    out.flush()
}

/// Inject the same packets the controller sends, with no host BLE stack.
/// Open B into the mix across bar three. At bar thirteen, slide to B as
/// A drops its kick. Simulate a packet gap before the outro and leave
/// the crossfader at B, with channel gains still under panel control.
#[cfg(feature = "browser")]
fn controller(
    session: &mut crate::session::Session,
    controls: &mut Controls,
    status: &mut crate::Status,
    tick: usize,
    first: usize,
) {
    use crate::radio::LinkState;
    let now = u32::try_from(first * 100 / RATE).expect("30 seconds");
    let peer = crate::radio::Peer::from_report(b"DJControl Mix Ultra").expect("Mix Ultra");
    session.transition(LinkState::Ready(true), peer, now);
    let position = match tick {
        64..=96 => Some((tick - 64) * 2),
        384..=447 => Some(tick - 320),
        448 => {
            session.gap(controls);
            None
        }
        _ => None,
    };
    if let Some(value) = position {
        let cc = [11, 0xb0, 0, u8::try_from(value).expect("7-bit CC")];
        session.receive(controls, *status, cc, now);
    }
    session.surface.tick(controls, now);
    session.feedback(controls, *status, now, |_| true);
    session.publish(status);
}

/// Use real FAT32 cursors on a small RAM image. The dummy files exercise
/// the first-sector read only. The music in the take still comes from DSP.
#[cfg(feature = "browser")]
fn browser_frames(directory: &std::path::Path) -> io::Result<()> {
    use crate::browser::Browser;
    use fm1_fat32::Volume;
    use sdmmc_async::testing::{FileSpec, RamCard, fat32_image};

    let data = vec![0; 32 * 1024];
    let tracks = [
        (
            "A       WAV",
            "A.WAV",
            "Pressure Drop (Dub)",
            "Relay",
            12700,
            "Fm",
        ),
        (
            "B       AIF",
            "B.AIF",
            "Tidal Lock",
            "Phase Garden",
            12850,
            "Cm",
        ),
        (
            "C       MP3",
            "C.MP3",
            "Orbital Decay",
            "Relay",
            13000,
            "Gm",
        ),
        (
            "D       FLA",
            "D.flac",
            "Pulse Width",
            "Twelve Inch",
            12600,
            "Eb",
        ),
        (
            "E       M4A",
            "E.M4A",
            "After Hours",
            "Overtone",
            12900,
            "Bb",
        ),
    ];
    let rows = tracks.map(|(_,path,title,artist,bpm,key)| {
        format!(r#"{{"path":"{path}","title":"{title}","artist":"{artist}","bpm_centi":{bpm},"key_name":"{key}"}}"#)
    });
    let index = format!(
        r#"{{"version":1,"tracks":[{}],"playlists":[]}}"#,
        rows.join(",")
    );
    let mut files = vec![
        FileSpec {
            short: "TRACKS~1JSO",
            name: "tracks.json",
            long: true,
            data: index.as_bytes(),
        },
        FileSpec {
            short: "FILES      ",
            name: "Files",
            long: true,
            data: &[0; 512],
        },
    ];
    files.extend(tracks.map(|(short, name, ..)| FileSpec {
        short,
        name,
        long: name.ends_with(".flac"),
        data: &data,
    }));
    let mut disk = fat32_image(true, &files);
    for entry in disk.as_chunks_mut::<32>().0 {
        if &entry[..11] == b"FILES      " {
            entry[11] = 0x10;
            entry[28..].fill(0);
        }
    }
    embassy_futures::block_on(async {
        let mut volume = Volume::mount(RamCard::new(disk))
            .await
            .map_err(fm1_fat32::ReadError)
            .map_err(io::Error::other)?;
        let mut catalog = crate::browser::Catalog::new();
        let mut browser = Browser::mount(&mut volume, &mut catalog)
            .await
            .map_err(fm1_fat32::ReadError)
            .map_err(io::Error::other)?;
        let mut controls = Controls::boot();
        let mut session = crate::session::Session::default();
        let mut screen = Screen::new();
        let mut pixels = [Rgb565::BLACK; 240 * 240];
        let mut status = crate::Status {
            splash: Some(0),
            ..Default::default()
        };
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("splash.ppm"))?, &pixels)?;
        controls.intro.presented();
        status.splash = None;
        let peer = crate::radio::Peer::from_report(b"DJControl Mix Ultra").expect("Mix Ultra");
        let ready = crate::radio::LinkState::Ready(true);
        session.transition(crate::radio::LinkState::Scanning, peer, 0);
        session.publish(&mut status);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("waiting.ppm"))?, &pixels)?;
        let mut page = browser.view();
        page.volume = "MYMUSIC".try_into().expect("FAT label");
        controls.startup.mount(true);
        controls.check_startup(200, status.link, false);
        screen.set_page(page);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("mounted.ppm"))?, &pixels)?;
        session.transition(ready, peer, 300);
        session.publish(&mut status);
        controls.check_startup(300, ready, false);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("connected.ppm"))?, &pixels)?;
        session.transition(ready, peer, 400);
        session.publish(&mut status);
        controls.check_startup(400, ready, false);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("empty.ppm"))?, &pixels)?;
        session.receive(&mut controls, status, [9, 0x90, 0, 127], 400);
        session.publish(&mut status);
        screen.draw(&mut pixels, &controls, status);
        let shown = controls.browser;
        controls.browser.show_pages(&shown, screen.pages());
        image(File::create(directory.join("library.ppm"))?, &pixels)?;
        for (packet, still) in [
            // Overtone, Phase Garden, Relay, Twelve Inch. Relay has
            // two tracks in title order. Load Pressure Drop into A.
            ([11, 0xb0, 1, 2], None),
            ([9, 0x90, 0, 127], Some("artist.ppm")),
            ([11, 0xb0, 1, 1], None),
            ([9, 0x91, 13, 127], None),
            // Reopen, leave the artist with SHIFT+BROWSE, then step
            // back to Phase Garden and load its only track into B.
            ([9, 0x90, 0, 127], None),
            ([9, 0x93, 0, 127], None),
            ([11, 0xb0, 1, 127], None),
            ([9, 0x90, 0, 127], None),
            ([9, 0x92, 13, 127], Some("loaded.ppm")),
            ([9, 0x90, 0, 127], None),
            ([9, 0x93, 0, 127], None),
            ([9, 0x93, 0, 127], Some("browser.ppm")),
            ([9, 0x90, 0, 127], None),
        ] {
            session.receive(&mut controls, status, packet, 400);
            session.publish(&mut status);
            if let (_, Some(cmd)) = controls.browser.take(false) {
                browser
                    .act(&mut volume, cmd, |load| load.apply(&mut controls))
                    .await
                    .map_err(fm1_fat32::ReadError)
                    .map_err(io::Error::other)?;
            }
            browser
                .analyze(&mut volume, true, &mut async |_| Ok(()))
                .await
                .map_err(fm1_fat32::ReadError)
                .map_err(io::Error::other)?;
            screen.set_page(browser.view());
            screen.draw(&mut pixels, &controls, status);
            let shown = controls.browser;
            controls.browser.show_pages(&shown, screen.pages());
            if let Some(name) = still {
                image(File::create(directory.join(name))?, &pixels)?;
            }
        }
        debug_assert!(browser.view().loaded.iter().all(Option::is_some));
        controls.apply(|b| b == Button::Home, |b| b == Button::Home.into(), |_| 0);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("decks.ppm"))?, &pixels)?;
        controls.apply(|_| false, |_| false, |_| 0);
        controls.apply(|_| false, |b| b == Button::Home.into(), |_| 0);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("midi.ppm"))?, &pixels)?;
        controls.apply(|_| false, |_| false, |_| 0);
        controls.clear_usb();
        screen.set_page(crate::browser::View::message("Waiting for USB", "FAT32"));
        session.transition(crate::radio::LinkState::Scanning, peer, 450);
        session.publish(&mut status);
        screen.draw(&mut pixels, &controls, status);
        session.transition(crate::radio::LinkState::Scanning, peer, 550);
        session.publish(&mut status);
        screen.draw(&mut pixels, &controls, status);
        image(File::create(directory.join("lost.ppm"))?, &pixels)?;
        Ok(())
    })
}

pub(crate) fn run() -> io::Result<()> {
    let mut directory = None;
    let mut frames = false;
    for arg in env::args_os().skip(1) {
        if arg == "--frames" {
            frames = true;
        } else if directory.is_none() && !arg.to_string_lossy().starts_with('-') {
            directory = Some(PathBuf::from(arg));
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: wavegraph-djfm [directory] [--frames]",
            ));
        }
    }
    let directory = directory.unwrap_or_else(|| PathBuf::from("djfm-preview"));
    fs::create_dir_all(&directory)?;
    #[cfg(feature = "browser")]
    browser_frames(&directory)?;
    let mut audio = BufWriter::new(File::create(directory.join("mix.s16le"))?);
    let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
    let mut block = Block::new();
    let mut controls = Controls::new();
    let mut router = PanelRouter::new();
    #[cfg(feature = "browser")]
    let mut session = crate::session::Session::default();
    let mut screen = Screen::new();
    let mut pixels = [Rgb565::BLACK; 240 * 240];
    let mut picture = 0;
    let mut tick = 0;
    for first in (0..FRAMES).step_by(OUTPUT_FRAMES) {
        // Compare absolute clocks to avoid accumulating rounding error.
        // 128 beats/minute at eight ticks/beat gives 1024 ticks/minute.
        // Each tick and each video frame spans more than one DAC block.
        if first * 1024 >= tick * RATE * 60 {
            perform(&mut controls, &mut router, tick);
            #[cfg(feature = "browser")]
            controller(&mut session, &mut controls, &mut block.status, tick, first);
            tick += 1;
        }
        block.settings = controls.decks;
        block.fx = controls.fx;
        block.drive_db = controls.master_drive();
        mixer.render(first as u64, &mut block);
        let mut pcm = [[0; 2]; OUTPUT_FRAMES];
        block.write(&mut pcm);

        // The output path clips at signed Q23 full scale. Dropping eight
        // low bits maps the same limits to signed 16-bit little endian.
        let count = OUTPUT_FRAMES.min(FRAMES - first);
        for &sample in pcm[..count].iter().flatten() {
            let word = (sample >> 8).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            audio.write_all(&i16::try_from(word).map_err(io::Error::other)?.to_le_bytes())?;
        }
        if first * FPS >= picture * RATE {
            screen.draw(&mut pixels, &controls, block.status);
            if frames || STILLS.contains(&picture) || (cfg!(feature = "browser") && picture == 30) {
                let path = directory.join(format!("frame-{picture:04}.ppm"));
                image(File::create(path)?, &pixels)?;
            }
            picture += 1;
        }
    }
    audio.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{Bank, Beat, Channel, Route};

    #[cfg(feature = "browser")]
    #[test]
    fn controller_fade_keeps_b_playing_through_the_outro() {
        let mut controls = Controls::new();
        let mut router = PanelRouter::new();
        let mut session = crate::session::Session::default();
        let mut status = crate::Status::default();
        for tick in 0..512 {
            perform(&mut controls, &mut router, tick);
            controller(
                &mut session,
                &mut controls,
                &mut status,
                tick,
                tick * RATE * 60 / 1024,
            );
            if tick >= 55 * 8 {
                assert_eq!(controls.running(), [false, true]);
                assert_eq!(controls.focus, 1);
            }
        }
    }

    #[test]
    fn performance_edits_one_strip_while_the_other_is_live() {
        let mut controls = Controls::new();
        let mut router = PanelRouter::new();
        for tick in 0..512 {
            perform(&mut controls, &mut router, tick);
            if tick % 8 != 0 {
                continue;
            }
            let [a, b] = controls.decks;
            match tick / 8 {
                0 => assert!(a.playing && !b.playing),
                5 => assert_eq!(b.scrub, 1),
                6 => assert_eq!(b.scrub, -1),
                8 => assert!(a.playing && b.playing && b.scrub == 0),
                20 => assert!(controls.edited_fx().enabled && a.amount > 0),
                27 => assert!(controls.edited_fx().enabled && controls.edited_fx().division == 0),
                32 => {
                    assert_eq!(controls.bank, Bank::Fx);
                    assert_eq!(controls.edited_fx().beat, Beat::Slicer);
                }
                34 => assert_eq!(controls.edited_fx().beat, Beat::Flanger),
                38 => {
                    assert!(controls.fx.unit(Route::A).enabled);
                    assert!(b.insert_amount(Channel::Reverb) > 0);
                    assert_eq!(a.insert_amount(Channel::Reverb), 0);
                }
                56 => assert!(!a.playing && b.playing),
                _ => {}
            }
        }
        assert_eq!(controls.decks.map(|deck| deck.gain), [0, 0]);
    }
}

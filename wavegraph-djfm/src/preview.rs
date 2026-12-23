//! Render sixteen bars of the hardware mixer and its LCD on the host.
//! An optional directory defaults to djfm-preview. Pass --frames to save
//! all 900 PPM images at 30 fps alongside the interleaved stereo mix.
#![allow(
    clippy::arithmetic_side_effects,
    reason = "The 30-second take has 1,323,540 stereo frames, 900 images, and 512 panel ticks. All clock products fit in u32."
)]

use crate::{
    audio::{Block, Mixer, Storage},
    controls::Controls,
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

/// Sample the performance at eight panel sweeps per quarter note. The
/// private switch matrix lives on the board. Supply its three queries to
/// the same routing code so a detent always has its real bank and step.
fn perform(controls: &mut Controls, tick: usize) {
    use Button::{Edit, Fx, Glo, Play, Rec, Sel};
    use Encoder::{Algorithm, Knob1, Knob2, Knob3, Knob4, Select};

    let beat = tick / 8;
    let sub = tick % 8;
    let buttons: &[Button] = match (beat, sub) {
        (0 | 8 | 55, 0) => &[Play],
        (7, 0) => &[Rec],
        (12, 0) => &[Glo],
        (16, 0) => &[Fx, Sel],
        (24 | 25 | 34 | 46, 0) => &[Sel],
        (28, 0) => &[Sel, Glo],
        (29 | 33, 0) => &[Edit],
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
        controls.scan(&Scan::default());
        return;
    }
    controls.apply(
        |b| buttons.contains(&b),
        |switch| key.is_some_and(|k| switch == Switch::Piano(k)),
        |encoder| match (encoder, beat, sub) {
            // Lower B for the scratch, launch on bar three, and blend.
            (Select, 4 | 25 | 56, 0) => 1,
            (Select, 16 | 34, 0) => -1,
            (Knob3, 4, 0) => -23,
            (Knob3, 8..12, 0 | 2 | 4 | 6) => 1,
            (Knob2, 8..12, 0 | 4) => -1,

            // Sweep A's high-pass through a half-beat echo. Follow with
            // an accelerating slicer fill on B before opening EDIT.
            (Knob1, 16..20, 0 | 2 | 4 | 6) => 1,
            (Knob1, 20..24, 0 | 2 | 4 | 6) | (Algorithm, 26 | 27, 0) => -1,
            (Knob2, 30, 0) | (Knob4, 31, 0) => 1,

            // Bring up B's new reverb while A's flanger is engaged.
            (Knob4, 34..40, 0 | 2 | 4 | 6) => 1,
            (Knob4, 40..46, 0 | 2 | 4 | 6) => -1,

            // A drops its kick at bar thirteen. Pull its remaining 27
            // detents out, lift B to its starting gain, then pitch up
            // and fade B from 70 to zero over the last 35 ticks.
            (Knob2, 48..55, 0 | 2 | 4 | 6) if tick < 48 * 8 + 54 => -1,
            (Knob3, 48..55, 0) | (Knob4, 56..60, _) => 1,
            (Knob3, _, _) if tick >= 64 * 8 - 35 => -1,
            _ => 0,
        },
    );
    debug_assert_eq!(controls.leds().is_on(Glo), controls.overview);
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
#[cfg(feature = "hercules")]
fn controller(
    session: &mut crate::session::Session,
    controls: &mut Controls,
    status: &mut crate::Status,
    tick: usize,
    first: usize,
) {
    use crate::radio::LinkState;
    let now = u32::try_from(first * 100 / RATE).expect("30 seconds");
    let peer = crate::radio::PeerName::from_report(b"DJControl Mix Ultra");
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
    let mut audio = BufWriter::new(File::create(directory.join("mix.s16le"))?);
    let mut mixer = Mixer::new(Box::leak(Box::new([Storage::new(), Storage::new()])));
    let mut block = Block::new();
    let mut controls = Controls::new();
    #[cfg(feature = "hercules")]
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
            perform(&mut controls, tick);
            #[cfg(feature = "hercules")]
            controller(&mut session, &mut controls, &mut block.status, tick, first);
            tick += 1;
        }
        block.settings = controls.decks;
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
            if frames || STILLS.contains(&picture) || (cfg!(feature = "hercules") && picture == 30)
            {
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
    use crate::controls::{Bank, Beat, Channel};

    #[test]
    fn performance_stages_effects_before_applying_them() {
        let mut controls = Controls::new();
        for tick in 0..512 {
            perform(&mut controls, tick);
            if tick % 8 != 0 {
                continue;
            }
            let [a, b] = controls.decks;
            match tick / 8 {
                0 => assert!(a.playing && !b.playing),
                5 => assert_eq!(b.scrub, 1),
                6 => assert_eq!(b.scrub, -1),
                8 => assert!(a.playing && b.playing && b.scrub == 0),
                20 => assert!(a.enabled && a.amount > 0),
                27 => assert!(b.enabled && b.division == 0),
                32 => {
                    assert_eq!(controls.bank, Bank::Edit);
                    assert_eq!((a.beat, b.channel), (Beat::Echo, Channel::Filter));
                }
                34 => {
                    assert_eq!(controls.bank, Bank::Fx);
                    assert_eq!((a.beat, b.channel), (Beat::Flanger, Channel::Reverb));
                }
                56 => assert!(!a.playing && b.playing),
                _ => {}
            }
        }
        assert_eq!(controls.decks.map(|deck| deck.gain), [0, 0]);
    }
}

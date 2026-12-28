//! One source for the short WaveGraph startup cue. Render on the host
//! so neither firmware needs to reserve a playing voice for the logo.
#[path = "boot_timing.rs"]
mod boot_timing;

use boot_timing::{ACCENT_A, FIRST_KNOCK, HIGH_D, SLIDE_C};
use wavegraph_303::{Message, Tb303, VoiceParams};
use wavegraph_909::{Samples, SnareDrum};

// Nearest whole Hz to the FM-1's 24 MHz / 544 audio clock.
pub(crate) const RATE: u16 = 44_118;

#[allow(
    clippy::arithmetic_side_effects,
    reason = "A u16 millisecond count at 44118 Hz fits in 32 bits before division."
)]
fn frame(ms: u16) -> usize {
    (usize::from(ms) * usize::from(RATE) + 500) / 1000
}

fn acid(mix: &mut [f32]) {
    let mut bass = Tb303::new(f32::from(RATE)).with_output_gain(0.09);
    bass.params = VoiceParams {
        cutoff_hz: 315.0,
        resonance: 0.88,
        env_oct: 3.0,
        decay_s: 0.25,
        filter_drive_db: 18.0,
        accent: 0.82,
        slide_s: 0.080,
        ..VoiceParams::default()
    };
    // End times in ms. Quote the factory bass's two low Ds and A–C slide,
    // then climb G–A–D. Hold the accented fifth into the high tonic so the
    // pitch slews under one continuous filter envelope.
    let pluck = |note| Message::NoteOn {
        note,
        accent: false,
        slide: false,
    };
    let accent = |note| Message::NoteOn {
        note,
        accent: true,
        slide: false,
    };
    let slide = |note, accent| Message::NoteOn {
        note,
        accent,
        slide: true,
    };
    let mut start = 0;
    for (end_ms, message) in [
        (75, accent(38)),
        (109, Message::NoteOff(38)),
        (168, pluck(38)),
        (ACCENT_A, Message::NoteOff(38)),
        (SLIDE_C, accent(45)),
        (329, slide(48, false)),
        (FIRST_KNOCK, Message::NoteOff(48)),
        (426, pluck(43)),
        (451, Message::NoteOff(43)),
        (HIGH_D, accent(45)),
        (680, slide(50, true)),
        (750, Message::NoteOff(50)),
    ] {
        let end = frame(end_ms);
        bass.apply(message);
        bass.render(&mut mix[start..end]);
        start = end;
    }
}

fn knocks(mix: &mut [f32]) {
    // Two quiet shell knocks lead into the resolution. The hat marks the landing.
    for (ms, speed, mut gain) in [(FIRST_KNOCK, 3, 0.25), (451, 2, 0.42)] {
        let mut snare = SnareDrum::new(u32::from(RATE), speed).expect("fixed snare clock");
        snare.trigger();
        for sample in &mut mix[frame(ms)..] {
            *sample += gain * f32::from(snare.next_frame()) / 32768.0;
            gain *= 0.9993;
        }
    }
    // Just the first 12 ms of the closed hat puts a metallic edge on the arriving tonic.
    let hat = Samples::X0XPROC1.closed_hat.as_chunks::<2>().0;
    let mut gain = 0.16;
    for (sample, &bytes) in mix[frame(HIGH_D)..].iter_mut().zip(hat).take(frame(12)) {
        *sample += gain * f32::from(i16::from_le_bytes(bytes)) / 32768.0;
        gain *= 0.99;
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "The PCM peak is scaled to a quarter of full scale."
)]
pub(crate) fn render() -> Vec<[u8; 2]> {
    let mut mix = vec![0.0; frame(750)];
    acid(&mut mix);
    knocks(&mut mix);
    // End the printed release at digital silence on the logo boundary.
    let fade = &mut mix[frame(740)..];
    let length = f32::from(u16::try_from(fade.len()).expect("ten millisecond fade"));
    for (remaining, sample) in (0_u16..).zip(fade.iter_mut().rev()) {
        *sample *= f32::from(remaining) / length;
    }
    let peak = mix.iter().copied().map(f32::abs).fold(0.0, f32::max);
    let scale = f32::from(i16::MAX) * 0.25 / peak;
    let mut pcm: Vec<_> = mix
        .iter()
        .map(|x| ((x * scale).round() as i16).to_le_bytes())
        .collect();
    // An exhausted cue mixes as silence. Omit trailing zero frames from flash.
    while pcm.last() == Some(&[0, 0]) {
        pcm.pop();
    }
    pcm
}

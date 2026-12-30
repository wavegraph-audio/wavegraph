//! Exercise the USB handoff, both stereo FIR banks, and the audible mixer
//! together. A left-only tone on A and a right-only tone on B let us
//! measure both decks independently in the same DAC block.

use super::{CAPACITY, Queue, State};
use crate::audio::{Block, Mixer, Storage};
use core::f64::consts::TAU;
use wavegraph_core::sample::I24;
use wavegraph_fm1_core::{AudioBlock, OUTPUT_FRAMES, OutputBlock, Render};

fn render(queues: &mut [Queue; 2], block: &mut Block, mixer: &mut Mixer, turn: u16) -> OutputBlock {
    block.analysis.next();
    for (i, q) in queues.iter_mut().enumerate() {
        q.pull_job(i, block.settings[i], &mut block.usb[i], &mut block.analysis);
    }
    mixer.render(u64::from(turn) * 128, block);
    assert_eq!(block.status.starvation, 0);
    assert!(!block.status.key_fault);
    let mut out = [[0; 2]; OUTPUT_FRAMES];
    block.write(&mut out);
    out
}

#[test]
fn both_key_locked_decks_stay_locked_across_resident_loops() {
    let mut queues = [Queue::new(), Queue::new()];
    let mut block = Block::new();
    let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
    for (i, q) in queues.iter_mut().enumerate() {
        let deck = &mut block.settings[i];
        deck.usb = true;
        deck.usb_audio = State::Ready;
        deck.playing = true;
        deck.key_lock = true;
        deck.pitch = [80, -80][i];
        q.trace.rate48 = i == 1;
        q.first = CAPACITY - 411;
        for n in 0..5200_i16 {
            q.append(&[[n, -n]]);
        }
        deck.toggle_loop(0, 0, q.trace.rate48);
        assert_eq!(q.plan_loop(deck.beat_loop), None);
    }
    for turn in 0..96 {
        render(&mut queues, &mut block, &mut mixer, turn);
        if turn >= 10 {
            assert_eq!(block.status.locked, [true; 2]);
        }
        for (i, q) in queues.iter().enumerate() {
            let length = [2584_u32, 2813][i];
            assert_eq!(q.producer(), 5200);
            assert!(q.consumed < length);
            if q.repeated != 0 {
                let mut margin = [[0; 2]; wavegraph_vocoder::MARGIN];
                q.copy_pcm(margin.len(), &mut margin);
                for (offset, pair) in margin.iter().rev().enumerate() {
                    let at = q.consumed + length - 1 - u32::try_from(offset).expect("margin");
                    let n = i16::try_from(at % length).expect("short loop");
                    assert_eq!(*pair, [n, -n]);
                }
            }
        }
    }
    assert!(queues.iter().all(|q| q.repeated > 10_000));
}

#[test]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Synthetic sine fits in +/-6000 PCM16."
)]
fn locked_decks_follow_separate_pitch_and_transport_clocks_and_bypass_on_reverse() {
    let mut router = crate::controls::PanelRouter::new();
    use fm1_controls::{Button, Encoder, Scan};

    let mut queues = [Queue::new(), Queue::new()];
    let mut block = Block::new();
    let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
    let mut panel = crate::controls::Controls::new();

    // Cross the ring boundary during the measurement. The same 128-frame
    // jobs carry both the ordinary FIR path and the alternating FFT inputs.
    for (i, q) in queues.iter_mut().enumerate() {
        assert!(panel.load_usb(i));
        let deck = &mut panel.decks[i];
        deck.usb_audio = State::Ready;
        deck.gain = 100;
        q.trace.rate48 = i == 1;
        q.first = CAPACITY - 4096;
        let radians = TAU * [440.0, 660.0][i] / [44_100.0, 48_000.0][i];
        for n in 0..u16::try_from(CAPACITY).expect("short ring") {
            let mut frame = [0; 2];
            frame[i] = (6000.0 * (radians * f64::from(n)).sin()).round() as i16;
            q.append(&[frame]);
        }
    }

    // Unlock B first. OCT+ should engage lock for the first step and
    // keep it on for the second. Then move both pitch faders.
    assert_eq!(panel.focus, 1);
    for button in [Button::Edit, Button::OctaveUp, Button::OctaveUp] {
        let key = [button.into()];
        panel.scan(&mut router, &Scan::from_switches(&[], &key));
        panel.scan(&mut router, &Scan::from_switches(&key, &[]));
    }
    panel.apply(
        |_| false,
        |_| false,
        |encoder| match encoder {
            Encoder::Knob1 => 80,
            Encoder::Knob4 => -80,
            _ => 0,
        },
    );
    block.settings = panel.decks;
    for deck in &mut block.settings {
        deck.playing = true;
    }

    // One octave doubles frequency. Only B moves up two of its twelve
    // semitones. Convert Hz to radians per DAC frame at 24 MHz / 544.
    let frequencies = [440.0, 660.0 * 2_f64.powf(2.0 / 12.0)];
    let mut power = [0.0; 2];
    let mut sine = [0.0; 2];
    let mut cosine = [0.0; 2];
    for turn in 0..48 {
        let out = render(&mut queues, &mut block, &mut mixer, turn);
        assert_eq!(block.status.locked, [turn >= 8, turn >= 9]);
        for (i, q) in queues.iter().enumerate() {
            // Each source has its own rounded Q16 step at the chosen
            // tempo. Pitch shifting must never spend an extra frame.
            let step = ([65510_u32, 71303][i] * [1080, 920][i] + 500) / 1000;
            let cursor = (u32::from(turn) + 1) * 128 * step;
            assert_eq!(q.consumed, cursor >> 16);
            assert_eq!(
                q.phase,
                i32::try_from(cursor & 65535).expect("Q16 fraction")
            );
            assert_eq!(block.status.positions[i], u64::from(q.consumed));
        }

        // Skip startup, then correlate 4096 frames with both quadratures
        // of each target to make the measurement independent of phase.
        if turn >= 16 {
            for (n, frame) in (turn * 128..).zip(out) {
                for i in 0..2 {
                    let x = f64::from(frame[i]);
                    let phase = TAU * frequencies[i] * f64::from(n) * 544.0 / 24_000_000.0;
                    let (s, c) = phase.sin_cos();
                    sine[i] += s * x;
                    cosine[i] += c * x;
                    power[i] += x * x;
                }
            }
        }
    }
    for i in 0..2 {
        // A sinusoid of peak A over N frames has energy N*A²/2 and
        // quadrature magnitude N*A/2, up to fractional end cycles.
        // Require audible level and most energy at the expected pitch.
        let magnitude = sine[i].hypot(cosine[i]);
        let fraction = 2.0 * magnitude * magnitude / (4096.0 * power[i]);
        assert!(2.0 * magnitude / 4096.0 > 100_000.0, "deck {i} too quiet");
        assert!(fraction > 0.7, "deck {i} target power fraction {fraction}");
    }

    // Unlock B during playback. Only the first 32 samples join the old
    // output to the dry path. The other deck can scratch independently.
    let prior = render(&mut queues, &mut block, &mut mixer, 48);
    block.settings[1].key_lock = false;
    block.settings[0].scrub = -1;
    let reversed = render(&mut queues, &mut block, &mut mixer, 49);
    assert_eq!(block.status.locked, [false; 2]);
    assert_eq!(prior[127][1], reversed[0][1]);
    let mut plain = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    block.usb[1].render(&mut plain);
    assert_eq!(
        reversed.map(|x| x[1])[32..],
        plain.map(|x| x[1].inner() >> 1)[32..]
    );

    // The backward stroke must immediately be the actual FIR samples
    // at half scale, the mixer's per-deck headroom.
    let mut dry = [[I24::SILENCE; 2]; OUTPUT_FRAMES];
    block.usb[0].render(&mut dry);
    assert!(block.usb[0].travel().is_some_and(|(delta, _)| delta < 0));
    assert_eq!(reversed.map(|x| x[0]), dry.map(|x| x[0].inner() >> 1));

    // Cue B into silence while A resumes. No overlap from B's preceding
    // tone may leak into the new cue, even on the first output block.
    block.settings[0].scrub = 0;
    block.settings[1].key_lock = true;
    for turn in 50..62 {
        render(&mut queues, &mut block, &mut mixer, turn);
    }
    assert_eq!(block.status.locked, [true; 2]);
    block.settings[1].cue += 1;
    queues[1].rewind();
    queues[1].append(&[[0; 2]; 4096]);
    let cue = render(&mut queues, &mut block, &mut mixer, 62);
    assert_eq!(block.status.locked, [true, false]);
    assert_eq!(cue.map(|x| x[1]), [0; OUTPUT_FRAMES]);
}

#[test]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Generated PCM fits within 28500 counts."
)]
fn attacks_and_sustained_bass() {
    // Place an edge in the middle of a continuous bass tone after priming.
    // Opposite polarities ensure the stereo reference survives mono cancellation.
    for (hz, at, cycles) in [(47., 5200_u16, 1877), (55., 5025, 1604)] {
        for pitch in [-80_i16, 1, 80] {
            for width in [0_u16, 1, 220] {
                let mut queues = [Queue::new(), Queue::new()];
                let mut block = Block::new();
                let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
                let deck = &mut block.settings[0];
                deck.usb = true;
                deck.usb_audio = State::Ready;
                deck.playing = true;
                deck.gain = 100;
                deck.pitch = pitch;
                deck.key_lock = true;
                for n in 0..u16::try_from(CAPACITY).expect("short ring") {
                    let phase = TAU * hz * f64::from(n) / 44100.0;
                    let attack = if (at..at + width).contains(&n) {
                        22500
                    } else {
                        0
                    };
                    let sample = (6000.0 * phase.sin()).round() as i16 + attack;
                    queues[0].append(&[[sample, -sample]]);
                }
                queues[0].eof = true;
                let mut pcm = Vec::new();
                for turn in 0..76 {
                    for [l, r] in render(&mut queues, &mut block, &mut mixer, turn) {
                        assert!((l + r).abs() < 1024);
                        pcm.push(f64::from(l));
                    }
                }
                // Project two unobstructed cycles on both quadratures.
                // A phase reversal across the pulse changes the fitted angle
                // by half a turn even if the frequency itself stays correct.
                let phase_at = |start: u16| {
                    let (mut a, mut b) = (0., 0.);
                    for i in start..start + cycles {
                        let (s, c) = (TAU * hz * f64::from(i) * 544. / 24_000_000.).sin_cos();
                        a += s * pcm[usize::from(i)];
                        b += c * pcm[usize::from(i)];
                    }
                    b.atan2(a)
                };
                let delta = phase_at(7050) - phase_at(1800);
                let shift = delta.sin().atan2(delta.cos()).to_degrees();
                assert!(
                    shift.abs() < 2.,
                    "{hz} Hz, {pitch} per mille, {width} frames: {shift} degrees"
                );

                // The strip outputs PCM16 x 128 at half scale. A threshold
                // just over 10000 counts rejects the 6000-count tone. Divide
                // the source offset by the rounded Q16 motor velocity.
                let edge = pcm.iter().position(|&x| x.abs() > 1_300_000.);
                let speed = u32::try_from(1000 + pitch).expect("positive speed");
                let step = (65510 * speed + 500) / 1000;
                let expected = ((u32::from(at) << 16) + step / 2) / step;
                let expected = usize::try_from(expected).expect("within ring");
                assert_eq!(edge, (width != 0).then_some(expected));
            }
        }
    }
}

#[test]
fn short_lookahead_keeps_dry_audio_and_recovers_without_moving_the_needle() {
    let mut queues = [Queue::new(), Queue::new()];
    let mut block = Block::new();
    let mut mixer = Mixer::new(Box::leak(Box::new(Storage::new())));
    let deck = &mut block.settings[0];
    deck.usb = true;
    deck.usb_audio = State::Ready;
    deck.playing = true;
    deck.gain = 100;
    deck.key_lock = true;
    deck.pitch = 80;
    deck.semitones = -2;

    // An incomplete analysis window is not a DAC underrun. At +8%
    // transport, 16 blocks consume about 2211 of the 3456 frames.
    queues[0].append(&[[2048, -2048]; super::PREROLL]);
    for turn in 0..16 {
        render(&mut queues, &mut block, &mut mixer, turn);
    }
    assert!(block.status.locked[0]);
    for turn in 16..18 {
        let out = render(&mut queues, &mut block, &mut mixer, turn);
        assert!(!block.status.locked[0]);
        assert!(out.iter().all(|pair| pair[0] > 0 && pair[1] < 0));
    }

    // Resume using the existing cursor once there is a complete window.
    // Vary the pitch independently to exercise both FIR guard extremes.
    queues[0].append(&[[2048, -2048]; 4096]);
    block.settings[0].semitones = 2;
    for turn in 18..30 {
        render(&mut queues, &mut block, &mut mixer, turn);
    }
    assert!(block.status.locked[0]);
    let step = (65510 * 1080 + 500) / 1000;
    assert_eq!(queues[0].consumed, (30 * 128 * step) >> 16);
}

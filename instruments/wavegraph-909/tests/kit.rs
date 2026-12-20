//! Exercise the kit and its dry outlets through the patch interpreter.

use wavegraph_909::{BassDrum, HandClap, Parameter, Samples, Setting, Tr909, Voice, Voice::*};
use wavegraph_core::sample::{FromSample, I24, Sample};
use wavegraph_dsp::{Event, Process, ProcessContext, bytecode::Program, dsp::Software};

const SAMPLES: Samples<'_> = Samples {
    closed_hat: &[1, 0, 2, 0, 3, 0],
    open_hat: &[4, 0, 5, 0, 6, 0, 7, 0],
    ride: &[16, 0, 17, 0, 18, 0, 19, 0],
};

fn hit(frame: usize, message: Voice) -> Event<Voice> {
    Event {
        frame,
        port: 0,
        message,
    }
}

fn render<const N: usize>(kit: &mut Tr909<'_>, hits: &[Event<Voice>]) -> [[i16; N]; 7] {
    let program = Program::<1, 7>::decode(&[1, 1, 0, 0, 7]).expect("one seven-output call");
    let mut objects: [&mut dyn Process<Voice, I24>; 1] = [kit];
    let mut patch = program.bind(&mut objects).expect("kit ports");
    let mut buses = [[I24::from_sample(77_i16); N]; 7];
    patch
        .render(&mut Software, &mut buses, &[hits], |_, e| Err(e))
        .expect("valid events");
    buses.map(|bus| bus.map(Sample::to_sample))
}

#[test]
fn hats_choke_on_the_strike_frame_while_the_ride_rings_across_blocks() {
    let mut kit = Tr909::new(SAMPLES).expect("whole frames");
    let a = render::<3>(&mut kit, &[hit(1, OpenHat), hit(2, Ride)]);
    assert_eq!(a[0], [0, 4, 21]);
    assert_eq!(a[OpenHat.outlet()], [0, 4, 5]);
    assert_eq!(a[Ride.outlet()], [0, 0, 16]);
    let b = render::<3>(
        &mut kit,
        &[hit(0, ClosedHat), hit(1, ClosedHat), hit(2, OpenHat)],
    );
    assert_eq!(b[0], [18, 19, 23]);
    assert_eq!(b[ClosedHat.outlet()], [1, 1, 0]);
    assert_eq!(b[OpenHat.outlet()], [0, 0, 4]);
    assert_eq!(b[Ride.outlet()], [17, 18, 19]);
}

#[test]
fn simultaneous_hats_select_open_in_either_order_even_across_a_zero_frame_call() {
    for (first, second) in [(OpenHat, ClosedHat), (ClosedHat, OpenHat)] {
        let mut kit = Tr909::new(SAMPLES).expect("whole frames");
        let mut split = kit;
        let expected = render::<2>(&mut kit, &[hit(0, first), hit(0, second)]);
        assert_eq!(expected[OpenHat.outlet()], [4, 5]);
        assert_eq!(expected[ClosedHat.outlet()], [0, 0]);
        render::<0>(&mut split, &[hit(0, first)]);
        assert_eq!(render::<2>(&mut split, &[hit(0, second)]), expected);
    }
}

#[test]
fn mix_saturates_after_summing_and_preserves_the_dry_outputs() {
    let peaks = &[0xff, 0x7f, 0, 0x80, 0xff, 0x7f];
    let mut kit = Tr909::new(Samples {
        closed_hat: peaks,
        open_hat: &[],
        ride: &[0xff, 0x7f, 0, 0x80, 0, 0x80],
    })
    .expect("whole frames");
    let buses = render::<3>(&mut kit, &[hit(0, ClosedHat), hit(0, Ride)]);
    assert_eq!(buses[0], [i16::MAX, i16::MIN, -1]);
    assert_eq!(buses[ClosedHat.outlet()], [i16::MAX, i16::MIN, i16::MAX]);
    assert_eq!(buses[Ride.outlet()], [i16::MAX, i16::MIN, i16::MIN]);
}

#[test]
fn incomplete_pcm_is_rejected_at_construction() {
    assert!(
        Tr909::new(Samples {
            ride: &[1],
            ..SAMPLES
        })
        .is_none()
    );
}

#[test]
fn clap_process_matches_the_kit_stem_across_blocks_and_retriggers() {
    let mut clap = HandClap::new(44_100, 1).expect("audio clock");
    let mut dry = [0_i16; 1024];
    clap.process(&mut ProcessContext {
        frames: dry.len(),
        inputs: &[],
        outputs: &mut [&mut dry],
        events: &[16, 700].map(|frame| Event {
            frame,
            port: 0,
            message: (),
        }),
        emit: &mut Err,
    });
    assert_eq!(&dry[..16], &[0; 16]);
    assert!(dry[16..100].iter().any(|&s| s != 0));
    assert_ne!(&dry[16..80], &dry[700..764]);

    let mut kit = Tr909::new(SAMPLES).expect("whole frames");
    let first = render::<512>(&mut kit, &[hit(16, Clap), hit(300, Ride)]);
    let second = render::<512>(&mut kit, &[hit(188, Clap)]);
    assert_eq!(first[Clap.outlet()], dry[..512]);
    assert_eq!(second[Clap.outlet()], dry[512..]);
    assert_eq!(first[0][300], dry[300] + 16);
    assert_eq!(second[0], second[Clap.outlet()]);
}

#[test]
fn clap_bursts_keep_their_timing_at_different_graph_rates() {
    assert!(HandClap::new(0, 1).is_none());
    assert!(Tr909::with_sample_rate(SAMPLES, 1, 0).is_none());
    for rate in [32_000_u32, 44_100, 48_000, 96_000] {
        let mut clap = HandClap::new(rate, 1).expect("audio clock");
        clap.trigger();
        let hit: Vec<_> = (0..rate).map(|_| i64::from(clap.next_frame())).collect();
        let window = (rate / 400) as usize;
        let energy = |start| {
            hit[start..start + window]
                .iter()
                .map(|s| s * s)
                .sum::<i64>()
        };
        for burst in 0..3 {
            let start = ((rate * 107 * burst + 5_000) / 10_000) as usize;
            assert!(energy(start) > 3 * energy(start + 3 * window));
        }
        assert!(energy((rate / 30) as usize) > energy((rate / 10) as usize));
        assert!(energy((rate / 10) as usize) > 0);
        assert!(hit[(rate * 99 / 100) as usize..].iter().all(|&s| s == 0));
    }
}

#[test]
fn all_six_voices_reach_their_own_stem_and_mono_render() {
    for voice in Voice::ALL {
        let mut kit = Tr909::new(Samples::X0XPROC1).expect("bundled kit");
        let mut mono = kit;
        let buses = render::<1024>(&mut kit, &[hit(0, voice)]);
        assert!(buses[voice.outlet()].iter().any(|&s| s != 0), "{voice:?}");
        assert_eq!(buses[0], buses[voice.outlet()]);
        for other in Voice::ALL.into_iter().filter(|&v| v != voice) {
            assert_eq!(buses[other.outlet()], [0; 1024]);
        }
        mono.trigger(voice);
        assert_eq!(
            buses[0],
            core::array::from_fn(|_| mono.next_mix_frame::<i16>())
        );
        mono.stop();
        assert_eq!(mono.next_mix_frame::<i16>(), 0);
    }
}

#[test]
fn short_decay_reduces_modeled_tails_and_preserves_the_cymbal_recordings() {
    for voice in Voice::ALL {
        let mut stock = Tr909::new(Samples::X0XPROC1).expect("44.1 kHz kit");
        let mut short = Tr909::with_decay(Samples::X0XPROC1, 44_100, 1, 55).expect("short kit");
        stock.trigger(voice);
        short.trigger(voice);
        let mut tail = [0_i64; 2];
        for frame in 0..9000 {
            let pair = [
                stock.next_voices()[voice as usize],
                short.next_voices()[voice as usize],
            ];
            if matches!(voice, ClosedHat | OpenHat | Ride) || frame == 0 {
                assert_eq!(pair[0], pair[1]);
            }
            if frame >= 4410 {
                for (energy, sample) in tail.iter_mut().zip(pair) {
                    *energy += i64::from(sample).pow(2);
                }
            }
        }
        if matches!(voice, Kick | Snare | Clap) {
            assert!(tail[1] < tail[0] / 2);
        }
    }
}

#[test]
fn kick_settles_to_a_low_fundamental_and_decays() {
    let mut kick = BassDrum::new(48_000, 1).expect("clock");
    assert_eq!(kick.next_frame(), 0);
    kick.trigger();
    let samples: Vec<_> = (0..24_000).map(|_| kick.next_frame()).collect();
    let crossings: Vec<_> = samples
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] < 0 && pair[1] >= 0)
        .map(|(n, _)| n)
        .collect();
    // Between 60 and 180 ms the oscillator should be within 2 Hz of 50 Hz.
    let settled: Vec<_> = crossings
        .into_iter()
        .filter(|n| (2880..8640).contains(n))
        .collect();
    assert!(settled.len() >= 5);
    for cycle in settled.windows(2) {
        assert!((923..=1000).contains(&(cycle[1] - cycle[0])));
    }
    assert!(samples[14_400..].iter().all(|&sample| sample == 0));
}

#[test]
fn rack_drive_lifts_the_kick_body_and_reserves_room_for_the_backbeat() {
    let mut kit = Tr909::with_decay(SAMPLES, 44_100, 1, 55).expect("factory decay");
    kit.trigger(Kick);
    let mut dry_energy = 0_i64;
    let mut mix_energy = 0_i64;
    let mut peak = 0;
    // The first 120 ms include the pitch sweep, the held body and its decay.
    for _ in 0..5292 {
        let dry = kit.next_voices()[0];
        let mix = BassDrum::parallel_drive(dry);
        peak = peak.max(mix.abs());
        dry_energy += i64::from(dry).pow(2);
        mix_energy += i64::from(mix).pow(2);
    }
    assert!(mix_energy > 4 * dry_energy, "at least 6 dB more kick RMS");
    assert!(
        peak < 22_000,
        "leave room for coincident voices, peak {peak}"
    );
}

#[test]
fn the_demo_has_a_kick_on_every_quarter_and_uses_the_whole_kit() {
    let pattern = wavegraph_909::DEMO_PATTERN;
    for (index, step) in pattern.iter().enumerate() {
        assert_eq!(step.contains(&Kick), index % 4 == 0);
        assert_eq!(step.contains(&Snare), index % 8 == 4);
        assert_eq!(step.contains(&Clap), index % 8 == 4);
    }
    for voice in Voice::ALL {
        assert!(pattern.iter().any(|step| step.contains(&voice)));
    }
}

#[test]
fn editing_a_live_decay_changes_only_its_modeled_voice() {
    for (index, voice) in [Kick, Snare, Clap].into_iter().enumerate() {
        let mut stock = Tr909::with_decay(SAMPLES, 44_100, 1, 55).expect("kit clock");
        for v in [Kick, Snare, Clap] {
            stock.trigger(v);
        }
        for _ in 0..2400 {
            stock.next_voices();
        }
        stock.trigger(OpenHat);
        stock.trigger(Ride);
        let mut short = stock;
        let mut decay = [55; 3];
        decay[index] = 5;
        short.set_decay(decay);
        let mut from_cc = stock;
        let parameter = [
            Parameter::KickDecay,
            Parameter::SnareDecay,
            Parameter::ClapDecay,
        ][index];
        from_cc.control_change(parameter.cc(), 7); // Five percent of stock decay.
        let mut native = stock;
        let edit = [
            Setting::KickDecay(5),
            Setting::SnareDecay(5),
            Setting::ClapDecay(5),
        ][index];
        assert!(native.apply_setting(edit));
        let mut changed = false;
        for _ in 0..2048 {
            let a = short.next_voices();
            let b = stock.next_voices();
            assert_eq!(from_cc.next_voices(), a);
            assert_eq!(native.next_voices(), a);
            for v in Voice::ALL {
                if v == voice {
                    changed |= a[v as usize] != b[v as usize];
                } else {
                    assert_eq!(a[v as usize], b[v as usize]);
                }
            }
        }
        assert!(changed, "{voice:?} decay affects its ringing tail");
    }
}

#[test]
fn native_readback_preserves_fractional_hz_and_rejects_invalid_edits() {
    let mut kit = Tr909::new(SAMPLES).expect("kit");
    for hz in [33.5, 49.53, 65.25] {
        let setting = Setting::KickTuneHz(hz);
        assert!(kit.apply_setting(setting));
        assert_eq!(kit.controls().setting(Parameter::KickTune), setting);
    }
    let stock = kit.controls();
    for invalid in [
        Setting::KickTuneHz(f32::NAN),
        Setting::KickTuneHz(f32::INFINITY),
        Setting::KickTuneHz(33.49),
        Setting::KickTuneHz(65.26),
        Setting::KickDecay(101),
        Setting::SnareDecay(101),
        Setting::ClapDecay(101),
    ] {
        assert!(!kit.apply_setting(invalid));
        assert_eq!(kit.controls(), stock);
    }
    for value in 0..=127 {
        for p in Parameter::ALL {
            kit.control_change(p.cc(), value);
            assert_eq!(kit.controls().setting(p), p.from_midi(value));
            assert_eq!(
                p.from_midi(kit.controls().midi_value(p)),
                p.from_midi(value)
            );
        }
    }
}

#[test]
fn kick_tuning_preserves_the_stock_sound_and_reaches_both_pitches() {
    let mut stock = Tr909::new(SAMPLES).expect("test kit");
    stock.trigger(Kick);
    let mut centered = stock;
    centered.control_change(Parameter::KickTune.cc(), 64);
    for _ in 0..4096 {
        assert_eq!(centered.next_voices(), stock.next_voices());
    }

    // Retune a ringing kick after its pitch envelope settles. Measure successive
    // rising zero crossings in the dry stem at 44.1 kHz.
    for (value, period) in [(0, 1316_u16), (64, 891), (127, 676)] {
        let mut kit = stock;
        kit.set_parameter(Parameter::KickTune, value);
        let mut last: Option<u16> = None;
        let mut previous = 0;
        let mut periods = 0;
        for frame in 0_u16..8192 {
            let sample = kit.next_voices()[Kick as usize];
            if frame > 1024 && previous <= 0 && sample > 0 {
                if let Some(start) = last {
                    assert!((frame - start).abs_diff(period) <= 2);
                    periods += 1;
                }
                last = Some(frame);
            }
            previous = sample;
        }
        // At the lowest setting the remaining tail contains three full periods.
        assert!(periods >= 3, "measured {periods} periods at MIDI {value}");
    }
}

#[test]
fn active_stems_match_samplewise_strikes_chokes_and_releases() {
    let mut block = Tr909::new(SAMPLES).expect("test kit");
    let mut reference = block;
    for (voices, len) in [
        (&[OpenHat, Ride][..], 0),
        (&[ClosedHat, Kick][..], 1),
        (&[Snare, Clap][..], 3),
        (&[ClosedHat, Ride][..], 63),
        (&[][..], 127),
        (&[OpenHat, ClosedHat][..], 128),
    ] {
        for &v in voices {
            reference.trigger(v);
            block.trigger(v);
        }
        let mut stems = [[0; 6]; 128];
        block.render_active_stems(&mut [0; 128][..len], |voice, samples| {
            for (frame, sample) in stems.iter_mut().zip(samples) {
                frame[voice as usize] = *sample;
            }
        });
        for frame in &stems[..len] {
            assert_eq!(*frame, reference.next_voices());
        }
        for voice in Voice::ALL {
            assert_eq!(block.voice_active(voice), reference.voice_active(voice));
        }
    }
}

#[test]
fn midi_wiring_selects_one_voice_and_round_trips_the_primary_keys() {
    use wavegraph_dsp::midi::{MidiMessage, Note};

    for (voice, keys) in [
        (Kick, &[36, 35][..]),
        (Snare, &[38, 40]),
        (Clap, &[39]),
        (ClosedHat, &[42, 44]),
        (OpenHat, &[46]),
        (Ride, &[51]),
    ] {
        assert_eq!(voice.midi_note(), keys[0]);
        for &key in keys {
            assert_eq!(Voice::from_midi_note(key), Some(voice));
            let mut kit = Tr909::new(SAMPLES).expect("kit");
            let mut direct = kit;
            let note = Note {
                number: key,
                velocity: 103,
            };
            assert_eq!(
                MidiMessage::decode([0x99, key, 103]),
                Some(MidiMessage::On(note))
            );
            kit.note_on(note);
            direct.trigger(voice);
            for _ in 0..64 {
                assert_eq!(kit.next_voices(), direct.next_voices());
            }
        }
    }
    for number in 0..=255 {
        let mapped = matches!(number, 35 | 36 | 38 | 39 | 40 | 42 | 44 | 46 | 51);
        assert_eq!(Voice::from_midi_note(number).is_some(), mapped);
        let mut kit = Tr909::new(SAMPLES).expect("kit");
        for velocity in [0, 128, 255] {
            kit.note_on(Note { number, velocity });
        }
        if !mapped {
            kit.note_on(Note {
                number,
                velocity: 127,
            });
        }
        assert_eq!(kit.next_voices(), [0; 6]);
    }
}

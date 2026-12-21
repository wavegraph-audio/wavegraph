//! Read-only factory assets. The FM-1 maps these bytes directly from upper flash.

use wavegraph_909::Samples;
use wavegraph_wavetable::{Bank, COMPACT_BANKS as BANKS};

pub(crate) use fm1_assets::flash_asset;

pub(super) const HOUSE_M7: u8 = 4;
// PitchedSampler reserves the last entry for replace_recording().
pub(super) const CLIPBOARD_SLOT: u8 = 11;
pub(super) const SAMPLE_NAMES: [[u8; 9]; CLIPBOARD_SLOT as usize + 1] = [
    *b"AMEN BRK ",
    *b"SPEED GAR",
    *b"TWO STEP ",
    *b"LOOSE BRK",
    *b"MIN7 STAB",
    *b"RAVE RISE",
    *b"AIRHORN  ",
    *b"LASER ZAP",
    *b"RAVE STAB",
    *b"OH HO    ",
    *b"OOH      ",
    *b"CLIPBOARD",
];

macro_rules! rave_clip {
    ($file:literal, $rate:literal, $root:literal, $compact:meta) => {{
        #[cfg(any(feature = "packed-samples", $compact))]
        let clip = wavegraph_sampler::Clip::from_delta_pcm1(
            flash_asset!(
                u8,
                include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".pcm1"))
            ),
            $rate,
            $root,
        );
        #[cfg(not(any(feature = "packed-samples", $compact)))]
        let clip = wavegraph_sampler::Clip::from_pcm16le(
            flash_asset!(
                u8,
                include_bytes!(concat!("../samples/rave/", $file, ".s16le"))
            ),
            $rate,
            $root,
        );
        clip.expect("valid factory sampler clip")
    }};
}

// The lower-rate hits share the Amen's block decoder. Only the selected
// recording is linked, and the frame count excludes the final block's padding.
macro_rules! rave_hit {
    ($file:literal, $root:literal, $master_hz:literal, $hz:literal, $frames:literal) => {{
        #[cfg(feature = "lofi-samples")]
        let clip = wavegraph_sampler::Clip::from_ima_adpcm(
            flash_asset!(
                u8,
                include_bytes!(concat!("../samples/rave/", $file, "-lofi.ima"))
            )
            .as_slice(),
            $frames,
            $hz,
            $root,
        )
        .expect("valid low-rate factory hit");
        #[cfg(not(feature = "lofi-samples"))]
        let clip = rave_clip!(
            $file,
            $master_hz,
            $root,
            all(target_os = "none", not(feature = "packed-cymbals"))
        );
        clip
    }};
}

// Source-frame boundaries close to zero crossings ahead of the chosen attacks.
// The compact render has its own rate and rounding at those crossings.
pub(super) const PAD_NOTES: [u8; 8] = [53, 55, 57, 59, 62, 64, 65, 67];
#[cfg(all(
    feature = "packed-samples",
    feature = "packed-cymbals",
    not(feature = "lofi-samples")
))]
const BOUNDS: [(u32, u32); 8] = [
    (0, 5_981),
    (11_981, 18_000),
    (18_000, 20_978),
    (20_978, 23_980),
    (29_985, 35_981),
    (53_915, 59_916),
    (71_915, 77_978),
    (83_904, 96_000),
];
#[cfg(not(all(
    feature = "packed-samples",
    feature = "packed-cymbals",
    not(feature = "lofi-samples")
)))]
const BOUNDS: [(u32, u32); 8] = [
    (0, 3_066),
    (6_138, 9_218),
    (9_218, 10_748),
    (10_748, 12_291),
    (15_370, 18_438),
    (27_632, 30_704),
    (36_866, 39_971),
    (43_001, 49_200),
];
pub(super) const AMEN_PADS: [wavegraph_sampler::Slice; 8] = {
    let mut pads = [wavegraph_sampler::Slice {
        note: 0,
        start: 0,
        end: 0,
    }; 8];
    let mut i = 0;
    while i < pads.len() {
        pads[i] = wavegraph_sampler::Slice {
            note: PAD_NOTES[i],
            start: BOUNDS[i].0,
            end: BOUNDS[i].1,
        };
        i += 1;
    }
    pads
};

/// At C4, a four-beat bar lasts 240 / bpm seconds. All factory clocks
/// give an integral frame count so the loop skips the final IMA padding.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "Evaluated at compile time for at most two bars at 24,400 Hz and a nonzero tempo."
)]
const fn drum_loop(bytes: &'static [u8], hz: u32, bars: u32) -> wavegraph_sampler::Clip<'static> {
    const BPM: u16 = 122;
    let scaled = hz * 240 * bars;
    assert!(scaled.is_multiple_of(BPM as u32));
    wavegraph_sampler::Clip::from_ima_adpcm(bytes, scaled / BPM as u32, hz, 60)
        .expect("valid factory break")
        .with_native_tempo(BPM)
}

// Keep the small clip directory in app.bin. Each recording streams from assets.bin.
pub(super) static RAVE_BANK: [wavegraph_sampler::Clip<'static>; SAMPLE_NAMES.len()] = [
    {
        // Both encodings stop before the displaced backbeat in bar three.
        #[cfg(all(
            feature = "packed-samples",
            feature = "packed-cymbals",
            not(feature = "lofi-samples")
        ))]
        let (bytes, hz) = (
            flash_asset!(u8, include_bytes!("../samples/rave/amen.ima")).as_slice(),
            24_400,
        );
        #[cfg(not(all(
            feature = "packed-samples",
            feature = "packed-cymbals",
            not(feature = "lofi-samples")
        )))]
        let (bytes, hz) = (
            flash_asset!(u8, include_bytes!("../samples/rave/amen-compact.ima")).as_slice(),
            12_505,
        );
        drum_loop(bytes, hz, 2).with_slices(&AMEN_PADS)
    },
    drum_loop(
        flash_asset!(u8, include_bytes!("../samples/rave/speed.ima")),
        10_980,
        1,
    ),
    drum_loop(
        flash_asset!(u8, include_bytes!("../samples/rave/two-step.ima")),
        10_980,
        1,
    ),
    drum_loop(
        flash_asset!(u8, include_bytes!("../samples/rave/loose.ima")),
        10_980,
        1,
    ),
    rave_hit!("house-m7", 62, 16_000, 8_000, 4_000),
    wavegraph_sampler::Clip::from_ima_adpcm(
        flash_asset!(u8, include_bytes!("../samples/rave/rise.ima")),
        19_404,
        14_700,
        60,
    )
    .expect("validated rave rise"),
    rave_clip!("horn", 22_059, 60, any()),
    rave_hit!("zap", 60, 22_059, 14_706, 11_765),
    rave_hit!("stab", 43, 14_706, 7_353, 6_471),
    // Keep both syllables and the natural contour of the complete OH HO cue.
    // The source clock tunes its first settled vowel to B-flat4.
    wavegraph_sampler::Clip::from_ima_adpcm(
        flash_asset!(u8, include_bytes!("../samples/rave/oh-ho.ima")),
        27_011,
        21_393,
        70,
    )
    .expect("validated B-flat4 OH HO phrase"),
    // OOH retains its printed circular crossfade for a sustained vowel texture.
    wavegraph_sampler::Clip::from_ima_adpcm(
        flash_asset!(u8, include_bytes!("../samples/rave/diva-ooh.ima")),
        11_096,
        21_859,
        73,
    )
    .expect("validated C-sharp5 vowel"),
    wavegraph_sampler::Clip::from_pcm16le(&[], 44_118, 60).expect("empty session slot"),
];

#[cfg(target_os = "none")]
#[used]
// SAFETY: the linker keeps this immutable text in read-only upper flash.
#[unsafe(link_section = ".fm1_assets.keep")]
static RAVE_NOTICE: [u8; include_bytes!("../samples/rave/NOTICE.txt").len()] =
    *include_bytes!("../samples/rave/NOTICE.txt");

// Keep the upstream notice with standalone firmware and emulator images.
#[cfg(target_os = "none")]
#[used]
// SAFETY: the linker keeps this immutable text in read-only upper flash.
#[unsafe(link_section = ".fm1_assets.keep")]
static PATTERN_NOTICE: [u8; wavegraph_patterns::NOTICE.len()] = *wavegraph_patterns::NOTICE
    .as_bytes()
    .first_chunk()
    .expect("complete pattern notice");

#[cfg(any(target_os = "none", test))]
pub(crate) mod fonts;

#[cfg(not(feature = "packed-cymbals"))]
const CYMBALS: Samples<'static> = Samples {
    closed_hat: flash_asset!(u8, Samples::X0XPROC1.closed_hat),
    open_hat: flash_asset!(u8, Samples::X0XPROC1.open_hat),
    ride: flash_asset!(u8, Samples::X0XPROC1.ride),
};

#[cfg(not(feature = "packed-cymbals"))]
pub(super) fn tr909(rate: (u32, u32), decay: u8) -> Option<wavegraph_909::Tr909<'static>> {
    wavegraph_909::Tr909::with_decay(CYMBALS, rate.0, rate.1, decay)
}

#[cfg(feature = "packed-cymbals")]
pub(super) fn tr909(rate: (u32, u32), decay: u8) -> Option<wavegraph_909::Tr909<'static>> {
    use wavegraph_sampler::Sampler;
    macro_rules! cymbal {
        ($file:literal) => {
            Sampler::from_rice(flash_asset!(
                u8,
                include_bytes!(concat!(env!("OUT_DIR"), "/", $file))
            ))
            .expect("built-in cymbal")
        };
    }
    const CLIPS: [Sampler<'static>; 3] = [
        // The factory groove plays this short hit on each offbeat. Read
        // its original PCM directly from flash to avoid decoding it on CPU1.
        Sampler::from_pcm16le(flash_asset!(u8, Samples::X0XPROC1.closed_hat))
            .expect("built-in closed hat"),
        cymbal!("open-hat.rice"),
        cymbal!("ride.rice"),
    ];
    wavegraph_909::Tr909::with_cymbals(CLIPS, rate.0, rate.1, decay)
}

// Keep only the directory in the application. Both organs and both
// WaveEdit banks fit in upper flash before the SEQ slots.
pub(crate) static WAVETABLES: [Bank<'static, u32>; BANKS.len()] = [
    Bank::from_delta12(flash_asset!(u32, BANKS[0]))
        .expect("house frames")
        .with_organ_response(),
    Bank::from_delta12(flash_asset!(u32, BANKS[1]))
        .expect("analog frames")
        .with_organ_response(),
    Bank::from_delta12(flash_asset!(u32, BANKS[2])).expect("resonant frames"),
    Bank::from_delta12(flash_asset!(u32, BANKS[3])).expect("vocal frames"),
];

// Carry the font copyright and license with the raster assets in standalone images.
#[cfg(target_os = "none")]
#[used]
// SAFETY: the linker keeps this immutable notice in read-only upper flash.
#[unsafe(link_section = ".fm1_assets.keep")]
static FONT_NOTICE: [u8; wavegraph_ui::lettering::FONT_LICENSE.len()] =
    *wavegraph_ui::lettering::FONT_LICENSE
        .as_bytes()
        .first_chunk()
        .expect("font license length");

#[cfg(all(test, feature = "packed-cymbals"))]
mod tests {
    use wavegraph_909::{Samples, Tr909, Voice};

    #[test]
    fn packed_cymbals_play_every_original_pcm_sample() {
        let clips = Samples::X0XPROC1;
        for (voice, pcm) in [
            (Voice::ClosedHat, clips.closed_hat),
            (Voice::OpenHat, clips.open_hat),
            (Voice::Ride, clips.ride),
        ] {
            let mut kit = super::tr909((44_100, 1), 80).expect("valid packed kit");
            let stem = Voice::ALL
                .iter()
                .position(|&v| v == voice)
                .expect("voice stem");
            let (samples, tail) = pcm.as_chunks::<2>();
            assert!(tail.is_empty());
            kit.trigger(voice);
            for (frame, &bytes) in samples.iter().enumerate() {
                assert_eq!(
                    kit.next_voices()[stem],
                    i16::from_le_bytes(bytes),
                    "{voice:?}, frame {frame}"
                );
            }
            assert!(!kit.voice_active(voice));
            assert_eq!(kit.next_voices()[stem], 0);
        }
    }

    #[test]
    fn packed_cymbals_match_the_raw_kit_through_chokes_and_retriggers() {
        let mut packed = super::tr909((44_100, 1), 80).expect("valid packed kit");
        let mut raw = Tr909::with_decay(Samples::X0XPROC1, 44_100, 1, 80).expect("valid raw kit");
        for frame in 0..43_000 {
            let events: &[Voice] = match frame {
                0 => &[Voice::Ride, Voice::OpenHat],
                31 | 255 => &[Voice::ClosedHat],
                32 => &[Voice::OpenHat, Voice::ClosedHat],
                128 => &[Voice::Ride],
                _ => &[],
            };
            for &voice in events {
                raw.trigger(voice);
                packed.trigger(voice);
            }
            assert_eq!(raw.next_voices(), packed.next_voices(), "frame {frame}");
        }
        assert!(!packed.voice_active(Voice::Ride));
    }
}

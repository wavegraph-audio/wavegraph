//! Native 480 by 320 title and a one-shot, rate-correct boot cue.
//! The UI and audio flows share only a dismissal flag. Neither waits
//! for the other or advances a sequencer clock to time the intro.
use crate::panel::PIXELS;
use wavegraph_ui::{embedded::rgb565, embedded_graphics::pixelcolor::IntoStorage, splash::Artwork};

const ART: Artwork<'_> = Artwork::baked(include_bytes!(concat!(env!("OUT_DIR"), "/vibefm.rle")));
const PCM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cue.s16le"));

pub(crate) fn paint(pixels: &mut [u16; PIXELS]) {
    let mut remaining = pixels.as_mut_slice();
    for (len, [r, g, b]) in ART.runs() {
        let color = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        let Some((run, rest)) = remaining.split_at_mut_checked(len) else {
            return;
        };
        run.fill(rgb565(color).into_storage());
        remaining = rest;
    }
}

pub(crate) struct Cue {
    hz: u32,
    source: u32,
    phase: u64,
    lead: usize,
    fade: u32,
    done: bool,
}

impl Cue {
    pub(crate) fn new(hz: u32) -> Self {
        Self {
            hz,
            source: env!("VIBEFM_CUE_RATE").parse().expect("cue clock"),
            phase: 0,
            // Leave time for the first paint and immediate host automation.
            lead: usize::try_from(hz / 8).expect("bounded clock"),
            fade: 64,
            done: false,
        }
    }

    /// Return true after the last frame. Advance by source Hz each
    /// sample, using host Hz as the denominator. This keeps the original
    /// duration at 44.1, 48, and 96 kHz independent of block boundaries.
    #[allow(
        clippy::arithmetic_side_effects,
        clippy::cast_precision_loss,
        reason = "The rate is at most 384 kHz, phase is bounded by one cue, and all fractional numerators fit f32 exactly"
    )]
    pub(crate) fn mix(&mut self, l: &mut [f32], r: &mut [f32], skip: bool) -> bool {
        if self.done {
            return true;
        }
        assert_eq!(l.len(), r.len());
        let samples = PCM.as_chunks::<2>().0;
        let hz = u64::from(self.hz);
        for (left, right) in l.iter_mut().zip(r) {
            if skip && (self.phase == 0 || self.fade == 0) {
                self.done = true;
                break;
            }
            if self.lead > 0 {
                self.lead -= 1;
                continue;
            }
            let i = usize::try_from(self.phase / hz).expect("short cue");
            let Some(&current) = samples.get(i) else {
                self.done = true;
                break;
            };
            let next = samples.get(i + 1).copied().unwrap_or_default();
            let a = f32::from(i16::from_le_bytes(current));
            let b = f32::from(i16::from_le_bytes(next));
            let fraction = (self.phase % hz) as f32 / self.hz as f32;
            if skip {
                self.fade -= 1;
            }
            let value = (a + (b - a) * fraction) * (self.fade as f32 / (64. * 32768.));
            *left = (*left + value).clamp(-1., 1.);
            *right = (*right + value).clamp(-1., 1.);
            self.phase += u64::from(self.source);
        }
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_covers_the_native_frame_and_the_first_key_can_skip_the_cue() {
        assert_eq!(ART.dimensions(), (480, 320));
        assert_eq!(ART.runs().map(|(n, _)| n).sum::<usize>(), PIXELS);
        let mut pixels = [0; PIXELS];
        paint(&mut pixels);
        assert_ne!(pixels[0], pixels[PIXELS - 1]);
        for rate in [44_100, 48_000, 96_000] {
            let mut cue = Cue::new(rate);
            let mut l = [0.25; 128];
            let mut r = [-0.25; 128];
            assert!(cue.mix(&mut l, &mut r, true));
            assert_eq!(l, [0.25; 128]);
            assert_eq!(r, [-0.25; 128]);
            let mut cue = Cue::new(rate);
            let mut peak = 0.0_f32;
            let mut done = false;
            for _ in 0..rate.div_ceil(128) {
                l.fill(0.);
                r.fill(0.);
                done = cue.mix(&mut l, &mut r, false);
                assert_eq!(l, r);
                for x in l {
                    peak = peak.max(x.abs());
                }
            }
            assert!(done && peak > 0.1 && peak <= 0.251);
        }
    }
}

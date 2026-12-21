//! Allocation-free per-track level controls and post-fader global-effect sends.
//!
//! Outlet zero carries the dry sum. Each further outlet carries an independent
//! post-fader send. Control messages take effect at their sample offsets.

use super::pcm;
use wavegraph_core::sample::I24;
use wavegraph_core::{Port, Process, ProcessContext};

/// Changes applied at the start of the specified audio frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MixerMessage {
    /// Track level in units of 1/128 (128 is unity).
    Level {
        /// Zero-based track index; out-of-range indices are ignored.
        track: u8,
        /// Defaults to a limit of 128. With [boost](ChannelMixer::with_boost),
        /// the full `u8` range is available.
        level: u8,
    },
    /// Post-fader level for the first send, 0..=128.
    Send {
        /// Zero-based track index; out-of-range indices are ignored.
        track: u8,
        /// Post-fader send gain in units of 1/128; values above 128 are clamped.
        level: u8,
    },
    /// Open selected tracks on one send without overwriting their fader settings.
    SendGate {
        /// Zero-based send index.
        send: u8,
        /// Bit zero gates track zero. A set bit passes the stored send level.
        tracks: u8,
    },
    /// Set the level on a specific post-fader send.
    SendTo {
        /// Zero-based send index. Send 0 is outlet 1. Unavailable sends are ignored.
        send: u8,
        /// Zero-based track index. Unavailable tracks are ignored.
        track: u8,
        /// Gain in units of 1/128. Values above 128 are clamped.
        level: u8,
    },
}

/// Fixed-size mixer with one dry output and `OUTPUTS - 1` post-fader sends.
/// The default layout has one send.
///
/// Keep the instruments upstream of this node so their persistent DSP state
/// is independent of mixer page changes and graph replacements.
#[derive(Clone, Copy, Debug)]
pub struct ChannelMixer<const TRACKS: usize, const OUTPUTS: usize = 2> {
    gains: [[u8; TRACKS]; OUTPUTS],
    gates: [u8; OUTPUTS],
    level_limit: u8,
    dry_shift: u8,
}

impl<const TRACKS: usize, const OUTPUTS: usize> ChannelMixer<TRACKS, OUTPUTS> {
    /// Start with unity track levels and zero effect sends.
    ///
    /// # Panics
    /// A compile-time assertion requires 1–4 tracks and at least two outputs.
    #[must_use]
    pub const fn new() -> Self {
        const { assert!(TRACKS > 0 && TRACKS <= 4, "mixer supports 1..=4 tracks") };
        const { assert!(OUTPUTS >= 2, "mixer needs a dry output and a send") };
        let mut gains = [[0; TRACKS]; OUTPUTS];
        gains[0] = [128; TRACKS];
        Self {
            gains,
            gates: [u8::MAX; OUTPUTS],
            level_limit: 128,
            dry_shift: 0,
        }
    }

    /// Allow track faders up to 255 (about +6 dB). Effect sends remain capped at unity.
    #[must_use]
    pub const fn with_boost(mut self) -> Self {
        self.level_limit = u8::MAX;
        self
    }

    /// Reserve up to three bits of headroom on the dry outlet before Q23 conversion.
    /// Three bits accommodate four fully boosted tracks. Restore this gain at
    /// the master insert. Both sends retain their original levels.
    #[must_use]
    pub const fn with_dry_headroom(mut self, bits: u8) -> Self {
        self.dry_shift = if bits > 3 { 3 } else { bits };
        self
    }

    /// Current dry fader levels in track order, including any enabled boost.
    #[must_use]
    pub const fn levels(&self) -> &[u8; TRACKS] {
        &self.gains[0]
    }

    /// Apply a mixer message immediately before the next sample.
    pub fn control(&mut self, message: MixerMessage) {
        let (outlet, track, level) = match message {
            MixerMessage::SendGate { send, tracks } => {
                if let Some(gate) = self.gates.get_mut(usize::from(send).saturating_add(1)) {
                    *gate = tracks;
                }
                return;
            }
            MixerMessage::Level { track, level } => (0, track, level),
            MixerMessage::Send { track, level } => (1, track, level),
            MixerMessage::SendTo { send, track, level } => {
                (usize::from(send).saturating_add(1), track, level)
            }
        };
        if let Some(gain) = self
            .gains
            .get_mut(outlet)
            .and_then(|g| g.get_mut(usize::from(track)))
        {
            *gain = level.min(if outlet == 0 { self.level_limit } else { 128 });
        }
    }
}

impl<const TRACKS: usize, const OUTPUTS: usize> Default for ChannelMixer<TRACKS, OUTPUTS> {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Q23 times 255 fits i32; post-fader sends are at most unity and four tracks fit i32"
)]
impl<const TRACKS: usize, const OUTPUTS: usize> Process<MixerMessage, I24>
    for ChannelMixer<TRACKS, OUTPUTS>
{
    fn inlets(&self) -> &[Port] {
        &[Port::Signal; TRACKS]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal; OUTPUTS]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_, MixerMessage, I24>) {
        let mut start = 0;
        for event in cx.events {
            self.render(cx.inputs, cx.outputs, start..event.frame);
            self.control(event.message);
            start = event.frame;
        }
        self.render(cx.inputs, cx.outputs, start..cx.frames);
    }
}

#[allow(
    clippy::arithmetic_side_effects,
    reason = "Q23 samples, byte gains and sums of up to four tracks fit i32"
)]
impl<const TRACKS: usize, const OUTPUTS: usize> ChannelMixer<TRACKS, OUTPUTS> {
    // SAFETY: the FM-1 linker and startup place this DSP loop in executable SRAM.
    #[cfg_attr(
        all(target_os = "none", feature = "fm1-ram-code"),
        allow(unsafe_code),
        unsafe(link_section = ".data.wavegraph_audio"),
        inline(never)
    )]
    fn render(
        &self,
        inputs: &[&[I24]],
        outputs: &mut [&mut [I24]],
        frames: core::ops::Range<usize>,
    ) {
        if frames.is_empty() {
            return;
        }
        let mut gains = self.gains.map(|row| row.map(i32::from));
        for (send, &gate) in gains[1..].iter_mut().zip(&self.gates[1..]) {
            if gate != u8::MAX {
                for (track, level) in send.iter_mut().enumerate() {
                    if gate & (1 << track) == 0 {
                        *level = 0;
                    }
                }
            }
        }
        if let (Some(inputs), Some(outputs)) = (
            inputs.first_chunk::<TRACKS>(),
            outputs.first_chunk_mut::<OUTPUTS>(),
        ) {
            let signals = inputs.each_ref().map(|signal| &signal[frames.clone()]);
            let mut buses = outputs.each_mut().map(|out| &mut out[frames.clone()]);
            // A strip with its own stereo return can close both global sends.
            // When each remaining send has at most one source, render it directly.
            let mut single = [None; OUTPUTS];
            let sparse = gains[1..].iter().zip(&mut single[1..]).all(|(row, route)| {
                let mut tracks = row
                    .iter()
                    .enumerate()
                    .filter(|(i, g)| **g != 0 && gains[0][*i] != 0);
                *route = tracks.next().map(|(i, &gain)| (i, gain));
                tracks.next().is_none()
            });
            if sparse {
                for (frame, out) in buses[0].iter_mut().enumerate() {
                    let sum = signals
                        .iter()
                        .zip(&gains[0])
                        .map(|(signal, gain)| (signal[frame].inner() * gain) >> 7)
                        .sum::<i32>();
                    *out = pcm(sum >> self.dry_shift);
                }
                for (bus, route) in buses[1..].iter_mut().zip(&single[1..]) {
                    if let Some((i, send)) = *route {
                        let level = gains[0][i];
                        for (out, sample) in bus.iter_mut().zip(signals[i]) {
                            let post = (sample.inner() * level) >> 7;
                            *out = pcm((post * send) >> 7);
                        }
                    } else {
                        bus.fill(I24::default());
                    }
                }
                return;
            }
            // Four strips feeding a dry bus and two sends are common on small
            // hosts. Keep their post-fader samples in registers across all
            // three sums. A loop over a temporary array spills them on pi32v2.
            if TRACKS == 4 && OUTPUTS == 3 {
                for frame in 0..frames.len() {
                    let a = (signals[0][frame].inner() * gains[0][0]) >> 7;
                    let b = (signals[1][frame].inner() * gains[0][1]) >> 7;
                    let c = (signals[2][frame].inner() * gains[0][2]) >> 7;
                    let d = (signals[3][frame].inner() * gains[0][3]) >> 7;
                    buses[0][frame] = pcm((a + b + c + d) >> self.dry_shift);

                    // Send gains are in units of 1/128. Round each contribution
                    // before summing, including negative fractions, just as on
                    // the general path. Dry headroom applies only to bus zero.
                    #[inline(always)]
                    fn send(g: &[i32], a: i32, b: i32, c: i32, d: i32) -> I24 {
                        pcm(((a * g[0]) >> 7)
                            + ((b * g[1]) >> 7)
                            + ((c * g[2]) >> 7)
                            + ((d * g[3]) >> 7))
                    }
                    buses[1][frame] = send(&gains[1], a, b, c, d);
                    buses[2][frame] = send(&gains[2], a, b, c, d);
                }
                return;
            }
            for frame in 0..frames.len() {
                let post: [i32; TRACKS] = core::array::from_fn(|track| {
                    (signals[track][frame].inner() * gains[0][track]) >> 7
                });
                buses[0][frame] = pcm(post.iter().sum::<i32>() >> self.dry_shift);
                for (bus, send) in buses[1..].iter_mut().zip(&gains[1..]) {
                    let sum = post
                        .iter()
                        .zip(send)
                        .map(|(sample, gain)| (sample * gain) >> 7)
                        .sum();
                    bus[frame] = pcm(sum);
                }
            }
            return;
        }
        for frame in frames {
            let mut sums = [0_i32; OUTPUTS];
            for (track, input) in inputs.iter().enumerate().take(TRACKS) {
                let post_fader = (input[frame].inner() * gains[0][track]) >> 7;
                sums[0] += post_fader;
                for (sum, gains) in sums[1..].iter_mut().zip(&gains[1..]) {
                    *sum += (post_fader * gains[track]) >> 7;
                }
            }
            sums[0] >>= self.dry_shift;
            for (out, sum) in outputs.iter_mut().zip(sums) {
                out[frame] = pcm(sum);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_core::Event;

    fn event(frame: usize, message: MixerMessage) -> Event<MixerMessage> {
        Event {
            frame,
            port: 0,
            message,
        }
    }

    #[test]
    #[allow(clippy::arithmetic_side_effects)]
    fn sparse_and_dense_sends_match_the_general_mixer() {
        let samples = [-8_388_608, 8_388_607, -131, 33, -1, 0, 127, 1001];
        let inputs: [[I24; 8]; 4] = core::array::from_fn(|track| {
            core::array::from_fn(|i| I24::new_unchecked(samples[(i + track) % samples.len()]))
        });
        let inputs = inputs.each_ref().map(|strip| &strip[..]);
        let mut mixer = ChannelMixer::<4, 3>::new()
            .with_boost()
            .with_dry_headroom(3);
        mixer.gains = [[255, 0, 101, 127], [112, 45, 0, 61], [63, 0, 93, 128]];
        // Supplying only three of four outlets exercises the general per-frame path.
        let mut reference = ChannelMixer::<4, 4>::new()
            .with_boost()
            .with_dry_headroom(3);
        reference.gains[..3].copy_from_slice(&mixer.gains);
        for reverb in 0..16 {
            for delay in 0..16 {
                mixer.gates[1..].copy_from_slice(&[reverb, delay]);
                reference.gates[..3].copy_from_slice(&mixer.gates);
                let mut actual = [[I24::new_unchecked(42); 8]; 3];
                let mut expected = actual;
                mixer.render(
                    &inputs,
                    &mut actual.each_mut().map(|out| &mut out[..]),
                    1..7,
                );
                reference.render(
                    &inputs,
                    &mut expected.each_mut().map(|out| &mut out[..]),
                    1..7,
                );
                assert_eq!(actual, expected, "reverb={reverb}, delay={delay}");
            }
        }
    }

    #[test]
    fn levels_and_post_fader_sends_are_independent() {
        let mut mixer = ChannelMixer::<2>::new();
        let one = [I24::new_unchecked(1024); 4];
        let two = [I24::new_unchecked(2048); 4];
        let mut dry = [I24::default(); 4];
        let mut send = [I24::default(); 4];
        let events = [
            event(
                0,
                MixerMessage::Level {
                    track: 0,
                    level: 64,
                },
            ),
            event(
                0,
                MixerMessage::Send {
                    track: 0,
                    level: 128,
                },
            ),
            event(
                0,
                MixerMessage::Send {
                    track: 1,
                    level: 64,
                },
            ),
            event(2, MixerMessage::Level { track: 0, level: 0 }),
        ];
        mixer.process(&mut ProcessContext {
            frames: 4,
            inputs: &[&one, &two],
            outputs: &mut [&mut dry, &mut send],
            events: &events,
            emit: &mut |event| Err(event),
        });
        assert_eq!(dry.map(I24::inner), [2560, 2560, 2048, 2048]);
        assert_eq!(send.map(I24::inner), [1536, 1536, 1024, 1024]);
    }

    #[test]
    fn four_tracks_and_gain_limits() {
        let mut mixer = ChannelMixer::<4>::new();
        let signal = [I24::new_unchecked(1 << 22); 1];
        let mut dry = [I24::default(); 1];
        let mut send = [I24::default(); 1];
        let events = [
            event(0, MixerMessage::Level { track: 0, level: 0 }),
            event(0, MixerMessage::Level { track: 1, level: 0 }),
            event(0, MixerMessage::Level { track: 2, level: 0 }),
            event(
                0,
                MixerMessage::Level {
                    track: 3,
                    level: 255,
                },
            ),
            event(
                0,
                MixerMessage::Send {
                    track: 3,
                    level: 255,
                },
            ),
        ];
        mixer.process(&mut ProcessContext {
            frames: 1,
            inputs: &[&signal, &signal, &signal, &signal],
            outputs: &mut [&mut dry, &mut send],
            events: &events,
            emit: &mut |event| Err(event),
        });
        assert_eq!(dry[0].inner(), 1 << 22);
        assert_eq!(send[0].inner(), 1 << 22);
    }

    #[test]
    fn boosted_fader_keeps_headroom_before_post_fader_summing() {
        let mut mixer = ChannelMixer::<2, 3>::new().with_boost();
        let inputs = [
            [I24::new_unchecked(-(1 << 23))],
            [I24::new_unchecked(1 << 22)],
        ];
        let events = [
            event(
                0,
                MixerMessage::Level {
                    track: 0,
                    level: 255,
                },
            ),
            event(
                0,
                MixerMessage::Level {
                    track: 1,
                    level: 255,
                },
            ),
            event(
                0,
                MixerMessage::Send {
                    track: 0,
                    level: 255,
                },
            ),
            event(
                0,
                MixerMessage::SendTo {
                    send: 1,
                    track: 1,
                    level: 64,
                },
            ),
        ];
        let mut dry = [I24::default()];
        let mut reverb = dry;
        let mut delay = dry;
        mixer.process(&mut ProcessContext {
            frames: 1,
            inputs: &[&inputs[0], &inputs[1]],
            outputs: &mut [&mut dry, &mut reverb, &mut delay],
            events: &events,
            emit: &mut Err,
        });
        // A track can exceed Q23 internally. Only the summed outputs saturate.
        assert_eq!(dry[0].inner(), -(255 << 15));
        assert_eq!(reverb[0].inner(), -(1 << 23));
        assert_eq!(delay[0].inner(), 255 << 14);
    }

    #[test]
    fn four_tracks_can_feed_both_sends_at_different_levels() {
        let mut mixer = ChannelMixer::<4, 3>::new();
        let inputs = [1024, -2048, 4096, -8192].map(|n| [I24::new_unchecked(n); 4]);
        let mut dry = [I24::default(); 4];
        let mut reverb = dry;
        let mut delay = dry;
        for track in 0..4 {
            let events = [
                event(0, MixerMessage::Level { track, level: 64 }),
                event(0, MixerMessage::Send { track, level: 32 }),
                event(
                    0,
                    MixerMessage::SendTo {
                        send: 1,
                        track,
                        level: 128,
                    },
                ),
                event(
                    1,
                    MixerMessage::SendTo {
                        send: 1,
                        track,
                        level: 64,
                    },
                ),
                event(2, MixerMessage::Level { track, level: 0 }),
            ];
            let i = usize::from(track);
            mixer.process(&mut ProcessContext {
                frames: 4,
                inputs: &inputs.each_ref().map(|s| &s[..]),
                outputs: &mut [&mut dry, &mut reverb, &mut delay],
                events: &events,
                emit: &mut |e| Err(e),
            });
            let post = inputs[i][0].inner() >> 1;
            assert_eq!(delay.map(I24::inner), [post, post >> 1, 0, 0]);
            assert_eq!(reverb.map(I24::inner), [post >> 2, post >> 2, 0, 0]);
            assert_eq!(dry[0].inner() - dry[2].inner(), post);
        }
    }
}

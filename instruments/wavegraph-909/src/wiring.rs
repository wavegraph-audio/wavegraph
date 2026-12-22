//! Turn the named outlets of `Tr909` into typed, per-kit voice state.
//! The compiler's bus numbers stay in the build script. Both renderers
//! address the same fields in the public order defined by [`Voice`].

use crate::Voice;
use wavegraph_voices::{pcm::OneShot, percussion::Clock};

macro_rules! wire_kit {
    (
        drums { $( $modeled:ident => $drum:ident: $kind:ident, )+ }
        cymbals { $( $sampled:ident => $player:ident: $clip:literal, )+ }
        drive $source:ident
    ) => {
        pub(super) const DRIVE: Voice = Voice::$source;

        #[derive(Clone, Copy, Debug)]
        pub(super) struct Voices<'a> {
            $( pub(super) $drum: crate::$kind, )+
            $( pub(super) $player: OneShot<'a>, )+
        }

        impl<'a> Voices<'a> {
            pub(super) fn new(clock: Clock, decay: f32, clips: [OneShot<'a>; 3]) -> Self {
                Self {
                    $( $drum: crate::$kind::from_clock(clock, decay), )+
                    $( $player: clips[$clip], )+
                }
            }

            #[inline]
            pub(super) fn trigger(&mut self, voice: Voice) {
                match voice {
                    $( Voice::$modeled => self.$drum.trigger(), )+
                    $( Voice::$sampled => self.$player.trigger(), )+
                }
            }

            pub(super) fn stop(&mut self) {
                $( self.$drum.stop(); )+
                $( self.$player.stop(); )+
            }

            pub(super) fn active(&self, voice: Voice) -> bool {
                match voice {
                    $( Voice::$modeled => self.$drum.is_active(), )+
                    $( Voice::$sampled => self.$player.is_active(), )+
                }
            }

            #[inline]
            pub(super) fn stems(&mut self) -> [i16; 6] {
                let mut pcm = [0; 6];
                $( pcm[Voice::$modeled as usize] = self.$drum.next_frame(); )+
                $( pcm[Voice::$sampled as usize] = self.$player.next_frame(); )+
                pcm
            }

            // One dispatch per span lets each PCM player select its raw,
            // packed, or resampling loop once for all the requested frames.
            #[inline]
            pub(super) fn mix<I: ExactSizeIterator>(
                &mut self,
                voice: Voice,
                output: I,
                mut mix: impl FnMut(I::Item, i16),
            ) {
                match voice {
                    $( Voice::$modeled => output.for_each(|out| mix(out, self.$drum.next_frame())), )+
                    $( Voice::$sampled => self.$player.mix_into(output, mix), )+
                }
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/signals.rs"));

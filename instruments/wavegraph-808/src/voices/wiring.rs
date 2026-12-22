//! Bind the compiled dry outlets to typed fields. The generated invocation
//! lists independent voices first, followed by consumers of the Metal taps.
//! Both renderers call the same per-frame methods as the standalone processes.

use super::{BassDrum, Cowbell, HandClap, HiHat, Metal, SnareDrum};
use crate::Voice;
use wavegraph_voices::percussion::Clock;

macro_rules! wire_kit {
    (
        direct { $( $dry:ident => $drum:ident: $kind:ident, )+ }
        metal($hats:ident, $pair:ident) {
            $( $stem:ident => $child:ident: $filter:ident $(($open:literal))? <- $tap:ident, )+
        }
    ) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) struct Voices {
            $( pub(crate) $drum: $kind, )+
            $( pub(crate) $child: $filter, )+
        }

        impl Voices {
            pub(crate) fn new(clock: Clock) -> Self {
                Self {
                    $( $drum: $kind::from_clock(clock), )+
                    $( $child: $filter::from_clock(clock $(, $open)?), )+
                }
            }

            pub(crate) fn stop(&mut self) {
                $( self.$drum.stop(); )+
                $( self.$child.stop(); )+
            }

            pub(crate) fn active(&self, voice: Voice) -> bool {
                match voice {
                    $( Voice::$dry => self.$drum.is_active(), )+
                    $( Voice::$stem => self.$child.is_active(), )+
                }
            }

            pub(crate) fn set_amplitude(&mut self, voice: Voice, value: f32) {
                match voice {
                    $( Voice::$dry => self.$drum.level = value, )+
                    $( Voice::$stem => self.$child.level = value, )+
                }
            }

            #[inline]
            pub(crate) fn metal_active(&self) -> bool {
                $( self.$child.is_active() )||+
            }

            // Advance the bank once. Fan-out reuses these two scalar values,
            // including when multiple consumers select the same tap.
            #[inline]
            pub(crate) fn metal_frame(&mut self, bank: &mut Metal) -> [i16; 3] {
                let $hats = bank.next_frame();
                let $pair = bank.cowbell_tap();
                [$( self.$child.next_frame($tap) ),+]
            }

            // Bus indices are private to the compiler. Preserve the public
            // stem order even when a producer moves earlier in the schedule.
            #[inline]
            pub(crate) fn stems(&mut self, metal: [i16; 3]) -> [i16; 6] {
                let [$($child),+] = metal;
                let mut stems = [0; 6];
                $( stems[Voice::$dry as usize] = self.$drum.next_frame(); )+
                $( stems[Voice::$stem as usize] = $child; )+
                stems
            }

            // The kick already initialized the sum and the sidechain. Run
            // each remaining independent voice across the span while hot.
            #[inline]
            #[allow(clippy::arithmetic_side_effects, reason = "Six PCM16 stems fit in i32.")]
            pub(crate) fn add_direct(&mut self, sums: &mut [i32]) {
                $(
                    if !matches!(Voice::$dry, Voice::Kick) && self.$drum.is_active() {
                        for sum in &mut *sums {
                            *sum += i32::from(self.$drum.next_frame());
                        }
                    }
                )+
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/signals.rs"));

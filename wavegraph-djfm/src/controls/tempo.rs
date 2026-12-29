//! Try the requested follower first. With both decks stopped, try the other
//! direction next, then split the pitch change equally between the decks.
//! Neither needle moves. Temporary nudges and scratches stay out of the target.

use super::{Controls, Settings, SyncUnavailable};

/// A snapshot lasts until either side disengages. Keep the original
/// fader setting even when a controller moves while both tempos are held.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Match {
    manual: i16,
    #[cfg(feature = "browser")]
    source: u32,
    #[cfg(feature = "browser")]
    target: u32,
    /// Q16 step correction for 44.1 and 48 kHz, respectively.
    fine: [i8; 2],
}

// The DAC consumes 24_000_000 / 544 frames per second. Convert a source
// rate to Q16 frames per DAC frame by rounding rate * 544 * 65536 / 24e6.
#[cfg(feature = "browser")]
const UNITY: [i32; 2] = [65_510, 71_303];

impl Settings {
    #[cfg(feature = "browser")]
    pub(crate) fn bpm_tenths(&self, source: u32) -> u32 {
        if let Some(link) = self.sync {
            return tenths(link.target);
        }
        if !(1..100_000).contains(&source) {
            return 0;
        }
        tenths(source.saturating_mul(self.tempo_rate().unsigned_abs().into()))
    }

    /// Return recording tempo in hundredths of a BPM for platter travel
    /// and motor tempo in hundred-thousandths of a BPM for Beat FX.
    #[cfg(feature = "browser")]
    pub(crate) fn fx_tempo(&self) -> (u32, i64) {
        // A linked pair shares a precise target. Each rim bend still
        // adds a fraction of that deck's original playback rate. Freeze
        // the original BPM too, so a revised estimate cannot move a link.
        let rate = i64::from(self.motor_rate());
        if let Some(link) = self.sync {
            let bend = rate.saturating_sub(i64::from(self.tempo_rate()));
            let offset = i64::from(link.source).saturating_mul(bend);
            return (link.source, i64::from(link.target).saturating_add(offset));
        }

        // Until the first estimate arrives, use the demo clock. Source
        // BPM has two decimal places and the rate has three.
        let source = match self.recording_bpm {
            0 => 12_800,
            bpm => bpm,
        };
        (source, i64::from(source).saturating_mul(rate))
    }

    /// Nominal source frames per DAC frame in Q16, shared by the
    /// transport, platter, and musical pitch clocks.
    #[cfg(all(
        feature = "browser",
        any(target_os = "none", test, feature = "key-lock")
    ))]
    pub(crate) fn unity_step(rate48: bool) -> i32 {
        UNITY[usize::from(rate48)]
    }

    /// Both the transport and the vocoder need the same source advance.
    /// Apply the small residual after the ordinary pitch and rim bend so
    /// a nudge still changes the speed by the usual number of steps.
    #[cfg(all(
        feature = "browser",
        any(target_os = "none", test, feature = "key-lock")
    ))]
    pub(crate) fn source_step(&self, rate48: bool) -> i32 {
        let i = usize::from(rate48);
        let step = rounded_step(Self::unity_step(rate48), self.motor_rate());
        step.saturating_add(self.sync.map_or(0, |link| i32::from(link.fine[i])))
    }
}

// Source BPM is in hundredths and the speed is in thousandths. Divide
// their product by 10 * 1000 to get tenths, rounding once for the LCD.
#[cfg(feature = "browser")]
fn tenths(target: u32) -> u32 {
    (target.saturating_add(5000) / 10_000).clamp(10, 9999)
}

#[cfg(feature = "browser")]
fn rounded_step(unity: i32, rate: i16) -> i32 {
    unity.saturating_mul(i32::from(rate)).saturating_add(500) / 1000
}

impl Controls {
    pub(crate) fn sync_active(&self) -> bool {
        self.decks[0].sync.is_some()
    }

    #[cfg(feature = "browser")]
    pub(crate) fn set_bpm(&mut self, index: usize, bpm: u32) {
        // A failed decoder, replacement, or eject invalidates the pair.
        if !(1..100_000).contains(&bpm) {
            self.unlink();
            self.decks[index].recording_bpm = 0;
            self.supplied[index] = false;
        } else {
            self.decks[index].recording_bpm = bpm;
            self.supplied[index] = true;
        }
    }

    /// Catalog and ANLZ metadata take precedence, even when the export
    /// arrives after the decoder started estimating a raw file.
    #[cfg(all(feature = "browser", any(target_os = "none", test)))]
    pub(crate) fn estimate_bpm(&mut self, index: usize, bpm: u32) {
        if !self.supplied[index] && (1..100_000).contains(&bpm) {
            self.decks[index].recording_bpm = bpm;
        }
    }

    fn recording(&self, i: usize) -> u32 {
        #[cfg(feature = "browser")]
        if self.decks[i].usb {
            return self.decks[i].recording_bpm;
        }
        // The two records in the non-USB preview run at 128 BPM.
        #[cfg(not(feature = "browser"))]
        let _ = i;
        12_800
    }

    /// Once the first track is assigned, either surface can request a
    /// match and get feedback even while the second track is loading.
    pub(crate) fn can_request_sync(&self) -> bool {
        #[cfg(feature = "browser")]
        {
            self.decks
                .iter()
                .any(|d| !d.usb || d.usb_audio != crate::stream::State::Empty)
        }
        #[cfg(not(feature = "browser"))]
        {
            true
        }
    }

    /// Choose a shared tempo in hundred-thousandths of a BPM and the two
    /// display rates in thousandths of normal speed, in deck order.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "Both BPMs are in 1..100000 after validation. Rate products fit u32 and the harmonic mean numerator is below 2e13."
    )]
    fn match_target(&self, follower: usize) -> Result<(u32, [i16; 2]), SyncUnavailable> {
        if !self.decks.iter().all(Settings::loaded) {
            return Err(SyncUnavailable::Tracks);
        }
        let sources = [self.recording(0), self.recording(1)];
        if sources.contains(&0) {
            return Err(SyncUnavailable::Analysis);
        }

        // Keep the leader's fader. For a recording at s hundredths of a
        // BPM, one detent changes its tempo by s target units. Check the
        // required change before rounding, leaving the bend range free.
        let limit = u32::from(Settings::PITCH_LIMIT.unsigned_abs());
        let follow = |i: usize| {
            let leader = i ^ 1;
            let rate = self.decks[leader].tempo_rate();
            let target = sources[leader] * u32::from(rate.unsigned_abs());
            let s = sources[i];
            if target.abs_diff(1000 * s) > limit * s {
                return None;
            }
            let mut rates = [rate; 2];
            rates[i] = i16::try_from((target + s / 2) / s).ok()?;
            Some((target, rates))
        };
        if let Some(pair) = follow(follower) {
            return Ok(pair);
        }
        if self.decks.iter().any(|d| d.playing) {
            return Err(SyncUnavailable::Range);
        }
        if let Some(pair) = follow(follower ^ 1) {
            return Ok(pair);
        }

        // For recordings a and b in hundredths of a BPM, changing the two
        // rates by opposite amounts p gives a(1000+p) = b(1000-p).
        // Thus |p| = 1000 |b-a| / (a+b). Compare before dividing so a
        // change just beyond the last detent cannot round into range.
        let [a, b] = sources;
        let sum = a + b;
        let change = 1000 * a.abs_diff(b);
        if change > limit * sum {
            return Err(SyncUnavailable::Range);
        }

        // Round the magnitude once so even a half-detent tie gives
        // opposite readings. The slower deck gets the positive change.
        let p = i16::try_from((change + sum / 2) / sum).map_err(|_| SyncUnavailable::Range)?;
        let p = if a <= b { p } else { -p };

        // Substitute the exact p into a(1000+p) to get 2000ab/(a+b),
        // the harmonic mean in target units. Round only the shared clock.
        let sum = u64::from(sum);
        let target = (2000 * u64::from(a) * u64::from(b) + sum / 2) / sum;
        Ok((
            u32::try_from(target).map_err(|_| SyncUnavailable::Range)?,
            [1000 + p, 1000 - p],
        ))
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "match_target requires both sources in 1..100000. The largest numerator is below 71303 * 108000000 + 50000000."
    )]
    pub(crate) fn toggle_sync(&mut self, follower: usize) {
        if self.sync_active() {
            self.unlink();
            return;
        }
        // Choose the target before publishing a notice or touching a fader.
        let target = self.match_target(follower);
        #[cfg(feature = "browser")]
        {
            self.sync_notice = (self.sync_notice.0.wrapping_add(1), target.err());
        }
        let Ok((target, rates)) = target else {
            return;
        };
        #[cfg(not(feature = "browser"))]
        let _ = target;

        // Derive both snapshots from the same precise tempo. Subsequent
        // estimates can inform the next press without moving a live mix.
        let mut decks = self.decks;
        for (index, deck) in decks.iter_mut().enumerate() {
            #[cfg(feature = "browser")]
            let source = self.recording(index);
            let rate = rates[index];
            // An ordinary detent changes speed by 0.001. Rounding only
            // to detents can drift by 30 ms per minute. Compute the Q16
            // step once at engagement. Half a detent costs at most 36
            // units. Rounding the shared clock adds at most another half
            // detent even at the minimum source of 0.01 BPM.
            #[cfg(feature = "browser")]
            let fine = UNITY.map(|unity| {
                let den = i64::from(source) * 1000;
                let step = (i64::from(unity) * i64::from(target) + den / 2) / den;
                i8::try_from(step - i64::from(rounded_step(unity, rate)))
                    .expect("within one detent")
            });
            #[cfg(not(feature = "browser"))]
            let fine = [0; 2];
            deck.sync = Some(Match {
                manual: deck.pitch,
                #[cfg(feature = "browser")]
                source,
                #[cfg(feature = "browser")]
                target,
                fine,
            });
            deck.pitch = rate.saturating_sub(1000);
        }
        self.decks = decks;
    }

    pub(super) fn unlink(&mut self) {
        for deck in &mut self.decks {
            if let Some(link) = deck.sync.take() {
                deck.pitch = link.manual;
            }
        }
    }
}

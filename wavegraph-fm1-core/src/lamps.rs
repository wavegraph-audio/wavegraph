//! Panel brightness shared by WaveGraph FM-1 and DJFM.
//!
//! The pulse floors are requests per 128 sweeps. A disabled lamp still
//! requests no light. Steady dim labels have a separate, faster clock.

/// Minimum for a fading label. Eight requests per 128 sweeps give
/// roughly 57 pulses per second at the bottom of a 1.1 ms sweep clock.
pub const PULSE_FLOOR: u8 = 8;

/// PLAY on the synth needs at least three requests in four because
/// pressure sensing can blank two slots in its column.
pub const PLAY_FLOOR: u8 = 100;

/// One light request every five physical sweeps, shared by all dim lamps.
/// The pinned BSP fixes dim labels at one in six independently of the
/// pulse floor. This shorter period raises their rate from 152 to 182 Hz.
/// Five is coprime to the four-sweep touch scan, so a key held in the
/// same column cannot blank every request.
#[derive(Clone, Copy, Debug, Default)]
pub struct DimPwm(u8);

impl DimPwm {
    /// Advance once per sweep, even when the display repeats an image.
    #[inline]
    #[must_use]
    pub fn sample(&mut self) -> bool {
        let lit = self.0 == 0;
        self.0 = if self.0 == 4 {
            0
        } else {
            self.0.wrapping_add(1)
        };
        lit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dim_requests_cover_every_touch_phase() {
        let mut dim = DimPwm::default();
        for _ in 0..2 {
            let mut phases = [0; 4];
            for sweep in 0..20 {
                let lit = dim.sample();
                assert_eq!(lit, sweep % 5 == 0);
                phases[sweep % 4] += u8::from(lit);
            }
            assert_eq!(phases, [1; 4]);
        }
    }
}

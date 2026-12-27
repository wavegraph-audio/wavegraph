//! A silent reference phrase for comparing the filter, accent sweep and VCA.

use crate::{
    Program, VoiceParams,
    envelopes::{EnvelopeLevels, Envelopes},
};

/// Number of four-millisecond columns in the preview.
pub const WIDTH: usize = 192;
/// Height of one lane in pixels.
pub const HEIGHT: u8 = 40;
/// A plain attack followed by three accents spaced 96 ms apart.
pub const STRIKES: [usize; 4] = [12, 84, 108, 132];
/// Columns at which the four gates close.
pub const GATE_ENDS: [usize; 4] = [54, 98, 122, 146];

/// Simulate the voice's envelope circuit without advancing a playing note.
/// Return filter cutoff, accent sweep, and amplifier rows, top to bottom.
#[must_use]
pub fn traces(program: Program) -> [[u8; WIDTH]; 3] {
    let mut params = VoiceParams::default();
    program.apply_to_voice(&mut params);
    // Sixteen envelope samples per column resolve the 12 ms charging transient.
    let mut envelopes = Envelopes::new(4000.0);
    let mut levels = envelopes.advance(&params, 0);
    let mut traces = [[0; WIDTH]; 3];
    for x in 0..WIDTH {
        if STRIKES.contains(&x) {
            envelopes.note_on(x != STRIKES[0], false);
            levels = envelopes.advance(&params, 0);
        } else if GATE_ENDS.contains(&x) {
            envelopes.note_off();
        }
        for (trace, row) in traces.iter_mut().zip(rows(levels)) {
            trace[x] = row;
        }
        levels = envelopes.advance(&params, 16);
    }
    traces
}

#[allow(
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Each normalized control signal maps into the 40-pixel lane with a one-pixel margin."
)]
/// Map a snapshot of the envelope circuit to the same three screen rows.
#[must_use]
pub fn rows(levels: EnvelopeLevels) -> [u8; 3] {
    let signals = [
        // Eight octaves from 62.5 Hz to the voice's 16 kHz ladder limit.
        micromath::F32Ext::log2(levels.cutoff_hz / 62.5) / 8.0,
        levels.accent_octaves / 3.0,
        levels.vca_gain / 1.9,
    ];
    signals.map(|v| (1.5 + (1.0 - v.clamp(0.0, 1.0)) * f32::from(HEIGHT - 3)) as u8)
}

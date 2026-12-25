//! The WaveGraph block interpreter, re-exported from [`wavegraph_vm`].
//!
//! # Rerouting a held note
//!
//! Slow the sample clock to 1,760 Hz so one cycle of A4 (440 Hz) takes
//! exactly four frames. A rising saw visits phases 0, 1/4, 1/2, and
//! 3/4. Render three frames, then insert a gain stage. The next sample
//! tells us whether the edit preserved the oscillator's phase.
//!
//! The voice takes the top 16 bits of phase and centers the ramp
//! on zero. At these quarter turns, phase `p` gives `65536 * p - 32768`.
//! With the default open filter and gate, velocity 8 cancels the voice's
//! scaling (`256 * 8 / 2048 = 1`), so we can read the ramp directly in
//! PCM counts.
//!
//! ```rust
//! use wavegraph_dsp::{Event, Process, bytecode::Program, dsp::Software};
//! use wavegraph_voices::{SubtractiveMessage as Message, SubtractiveVoice, Tuning, Waveform};
//! use wavegraph_core::sample::I24;
//!
//! // Both schedules call voice 0. Only the second writes bus 1.
//! let dry = Program::<1>::decode(&[1, 1, 0, 0, 1])?;
//! let half = Program::<2>::decode(&[1, 1, 0, 0, 1, 2, 0, 64])?;
//! let tuning = Tuning::new(1760, 1).unwrap();
//! let mut synth = SubtractiveVoice::new(&tuning);
//! let mut objects: [&mut dyn Process<Message, I24>; 1] = [&mut synth];
//! let mut patch = dry.bind(&mut objects)?;
//! let mut buses = [[I24::SILENCE; 3]; 2];
//!
//! // The first three samples land at phases 0, 1/4, and 1/2.
//! let notes = [
//!     Message::Waveform(Waveform::Sawtooth),
//!     Message::NoteOn { note: 69, velocity: 8 },
//! ].map(|message| Event { frame: 0, port: 0, message });
//! patch.render(&mut Software, &mut buses, &[&notes], |_, e| Err(e))?;
//! assert_eq!(buses[0].map(I24::inner), [-32768, -16384, 0]);
//!
//! // At phase 3/4 the ramp reaches +16384 counts before wrapping.
//! // Bus 1 starts at half that value. No second note was sent.
//! patch.replace(&half, buses.len())?;
//! patch.render(&mut Software, &mut buses, &[], |_, e| Err(e))?;
//! assert_eq!(buses[0].map(I24::inner), [16384, -32768, -16384]);
//! assert_eq!(buses[1].map(I24::inner), [8192, -16384, -8192]);
//! # Ok::<(), wavegraph_dsp::bytecode::Error>(())
//! ```

pub use wavegraph_vm::bytecode::*;

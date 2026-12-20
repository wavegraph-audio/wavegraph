//! Render two dry kicks followed by two with the rack's parallel drive.
//! The output is mono signed 16-bit little-endian PCM at 44.1 kHz.

use std::io::{self, Write};
use wavegraph_909::{Samples, Tr909, Voice};
use wavegraph_core::sample::{I24, Sample};

fn main() -> io::Result<()> {
    let mut kit = Tr909::new(Samples::X0XPROC1).expect("valid factory kit");
    let mut driven = vec![I24::default(); 22_050];
    let mut dry = vec![I24::default(); driven.len()];

    // Render one beat at 120 BPM. The rack gives us both the audible mix
    // and its dry sidechain key from the same oscillator and noise samples.
    kit.trigger(Voice::Kick);
    kit.render_driven_mix(&mut driven, &mut dry, [0; 5]);

    // Repeat each tap at its rendered level so the change on beat three
    // comes entirely from the parallel drive.
    let mut out = io::BufWriter::new(io::stdout().lock());
    for beat in [&dry, &dry, &driven, &driven] {
        for sample in beat {
            out.write_all(&sample.to_sample::<i16>().to_le_bytes())?;
        }
    }
    out.flush()
}

// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Generate the magnitude lookup shared by MPEG Layer III and AAC.
fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(feature = "mpeg")]
    {
        use std::{
            env,
            fs::File,
            io::{BufWriter, Write},
            path::PathBuf,
        };
        let dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
        let mut out = BufWriter::new(File::create(dir.join("pow43.rs"))?);

        // Both formats reconstruct a quantized magnitude q as q^(4/3).
        // An MP3 escape adds at most 13 bits to 15, so 15 + 8191 = 8206
        // is the final index. Match Symphonia's single-precision rounding.
        writeln!(out, "[")?;
        for q in 0_u16..=8206 {
            writeln!(out, "{:?},", libm::powf(f32::from(q), 4.0 / 3.0))?;
        }
        writeln!(out, "]")?;
        out.flush()?;
    }
    Ok(())
}

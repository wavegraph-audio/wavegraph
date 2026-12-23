//! Bind shared inputs once per event span and fuse the rest of the
//! graph into one sample loop over the sounding keys.

extern crate alloc;

use alloc::string::String;
use wavegraph_compiler::{
    CompileError,
    build::{
        Kernel::{Pure, Tick},
        compile_region,
    },
};

pub(super) fn compile(source: &str) -> Result<String, CompileError> {
    let span = compile_region(
        source,
        "WavetableVoice",
        "audio",
        &[
            ("Bank", &[], Pure("bank")),
            ("Scan", &[], Pure("scan")),
            ("MotionTiming", &["scan"], Pure("motion_timing")),
            ("AmpTiming", &[], Pure("amp_timing")),
            ("Cursor", &["scan"], Tick("key.cursor")),
            ("Adsr.2", &["timing"], Tick("key.motion")),
            (
                "FramePosition",
                &["scan", "cursor", "level"],
                Pure("Travel::position"),
            ),
            ("Phase", &[], Tick("key.phase")),
            // The harmonic limit and velocity gain belong to the key.
            // Neither operation can move outside the voice loop.
            ("Lookup", &["bank", "phase", "position"], Tick("key.lookup")),
            ("Adsr.1", &["timing"], Tick("key.volume")),
            ("Vca", &["sample", "level"], Tick("key.amplify")),
        ],
    )?;
    Ok(format!(
        "{{\n{}    mix(output, voices, |key| {})\n}}",
        span.setup,
        span.body.replace('\n', "\n    ")
    ))
}

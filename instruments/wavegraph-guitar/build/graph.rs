//! Bind stable instance IDs to the four strings and their gain curves.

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
    // A single tick covers one sample of one sounding key. Even a muted
    // band must keep vibrating so a slide can bring it back into range.
    let span = compile_region(
        source,
        "GuitarVoice",
        "audio",
        &[
            ("Articulation", &[], Tick("frame")),
            ("Pitch", &["frame"], Pure("pitch")),
            ("String.1", &["cycles"], Tick("self.root.sample")),
            ("String.2", &["cycles"], Tick("self.body.sample")),
            ("String.3", &["cycles"], Tick("self.edge.sample")),
            ("String.4", &["cycles"], Tick("self.air.sample")),
            ("Gain.1", &["audio", "frame"], Pure("root_gain")),
            ("Gain.2", &["audio", "frame"], Pure("body_gain")),
            ("Gain.3", &["audio", "frame"], Pure("edge_gain")),
            ("Gain.4", &["audio", "frame"], Pure("air_gain")),
            ("Sum", &["root", "body", "edge", "air"], Pure("sum")),
            ("Velocity", &["audio"], Pure("velocity")),
        ],
    )?;
    Ok(format!("{{\n{}{}\n}}", span.setup, span.body))
}

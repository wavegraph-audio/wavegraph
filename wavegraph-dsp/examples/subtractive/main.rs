//! Run this example to print the Rust bindings for lead.wg. The tests compile
//! the checked-in output and compare it with a fresh expansion and a hand
//! implementation. A host build script can instead write it to OUT_DIR.

mod voice;

#[cfg(test)]
mod tests;

use voice::{Hz, Millis};
use wavegraph_compiler::{
    CompileError, NodeSpec, bind_message,
    build::messages::{self, Instrument, Native},
};
use wavegraph_core::midi::Note;
use wavegraph_voices::SubtractiveVoice;

const SOURCE: &str = include_str!("lead.wg");
const MONO: NodeSpec = NodeSpec {
    inputs: &[],
    outputs: &["out"],
};

fn bindings(source: &str) -> Result<(Instrument, String), CompileError> {
    let controls = [
        bind_message!(control on: Note),
        bind_message!(control off: u8),
        bind_message!(control cutoff: Hz),
        bind_message!(control decay: Millis),
    ];
    let catalog = [
        ("pluck", bind_message!(map voice::pluck)),
        (
            "Subtractive",
            Native::processor(
                MONO,
                [
                    bind_message!(receiver "strike" => SubtractiveVoice::strike),
                    bind_message!(receiver "release" => SubtractiveVoice::release),
                    bind_message!(receiver "cutoff" => voice::cutoff),
                    bind_message!(receiver "amp" => SubtractiveVoice::set_amp_envelope),
                    bind_message!(receiver "filter" => SubtractiveVoice::set_filter_envelope),
                ],
            ),
        ),
    ];
    messages::rust_bindings(
        source,
        "Lead",
        &controls,
        &catalog,
        "SubtractiveVoice<'_>",
        &["synth"],
    )
}

fn main() -> Result<(), CompileError> {
    let (_, rust) = bindings(SOURCE)?;
    print!("{rust}");
    Ok(())
}

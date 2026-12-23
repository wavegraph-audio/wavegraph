//! Cargo build helpers for instruments that share the subtractive patch.
//! Only the host enables this feature. Cargo tracks the embedded WGL file
//! as an input to this crate, even when the instrument lives in another package.

extern crate alloc;

#[cfg(test)]
mod signal;

use crate::{Adsr, FilterEnvelopeSource, PwmRate, SubtractiveVoice, Waveform};
use alloc::{format, string::String};
use std::{env, fs, io, path::PathBuf};
use wavegraph_compiler::{
    NodeSpec, bind_message,
    build::messages::{Native, rust_bindings},
};
use wavegraph_core::{bytecode::Op, midi::Note};

const SOURCE: &str = include_str!("../subtractive.wg");

/// Emit the per-slot event handler in `OUT_DIR/subtractive.rs`.
/// Include it inside a private module. The generated code references
/// `wavegraph_core` and `wavegraph_voices` by name. Call `apply` once per voice.
///
/// # Errors
/// Returns an error for invalid wiring, an unsupported signal schedule,
/// or a missing or unwritable Cargo output directory.
pub fn subtractive_bindings() -> io::Result<()> {
    let out =
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Cargo did not set OUT_DIR"))?;
    let rust = bind(SOURCE).map_err(|e| io::Error::other(format!("subtractive.wg: {e}")))?;
    fs::write(PathBuf::from(out).join("subtractive.rs"), rust)
}

fn bind(source: &str) -> io::Result<String> {
    // Each sender carries its public Rust payload. Receivers derive their
    // payloads independently from the methods that process the event.
    let controls = [
        bind_message!(control on: Note),
        bind_message!(control off: u8),
        bind_message!(control waveform: Waveform),
        bind_message!(control shape: u8),
        bind_message!(control pwm: PwmRate),
        bind_message!(control cutoff: u16),
        bind_message!(control amp: Adsr),
        bind_message!(control filter: Adsr),
        bind_message!(control source: FilterEnvelopeSource),
        bind_message!(control depth: u8),
    ];
    let voice = Native::processor(
        NodeSpec {
            inputs: &[],
            outputs: &["out"],
        },
        [
            bind_message!(receiver "strike" => SubtractiveVoice::strike),
            bind_message!(receiver "release" => SubtractiveVoice::release),
            bind_message!(receiver "osc.waveform" => SubtractiveVoice::set_waveform),
            bind_message!(receiver "osc.shape" => SubtractiveVoice::set_shape),
            bind_message!(receiver "osc.pwm" => SubtractiveVoice::set_pwm_rate),
            bind_message!(receiver "filter.cutoff" => SubtractiveVoice::set_cutoff_hz),
            bind_message!(receiver "amp.envelope" => SubtractiveVoice::set_amp_envelope),
            bind_message!(receiver "filter.envelope" => SubtractiveVoice::set_filter_envelope),
            bind_message!(receiver "filter.source" => SubtractiveVoice::set_filter_source),
            bind_message!(receiver "filter.depth" => SubtractiveVoice::set_filter_depth),
        ],
    );
    let (patch, mut rust) = rust_bindings(
        source,
        "Subtractive",
        &controls,
        &[("SubtractiveVoice", voice)],
        "SubtractiveVoice<'_>",
        &["synth"],
    )
    .map_err(io::Error::other)?;

    // The existing renderer writes the sole call's first bus straight to
    // the caller. Reject a gain, mix, or extra tap we would otherwise skip.
    let graph = patch.signals;
    if !graph.nodes[0].options.is_empty()
        || !matches!(graph.outputs.as_slice(), [(name, 0)] if name == "audio")
        || !matches!(
            Op::decode(&graph.bytecode[1..]),
            Ok((
                Op::Call {
                    object: 0,
                    inputs: [],
                    outputs: 1
                },
                []
            ))
        )
    {
        return Err(io::Error::other("expected one dry voice feeding audio"));
    }

    rust.push('\n');
    rust.push_str(include_str!("subtractive/dispatch.rs"));
    Ok(rust)
}

#[cfg(test)]
mod tests {
    use super::alloc::string::ToString;
    use super::{SOURCE, bind};

    #[test]
    fn the_patch_selects_the_actual_receiver() {
        // Both envelopes accept Adsr. Swapping their cables must swap the
        // calls without touching either the public protocol or the DSP.
        let swapped = SOURCE
            .replace("voice.amp.envelope", "temporary")
            .replace("voice.filter.envelope", "voice.amp.envelope")
            .replace("temporary", "voice.filter.envelope");
        let rust = bind(&swapped).expect("compatible contours");
        let amp = rust.split("fn route_amp(").nth(1).expect("amp route");
        let body = amp.split('}').next().expect("function body");
        assert!(body.contains("SubtractiveVoice::set_filter_envelope(synth, v0)"));
    }

    #[test]
    fn the_dry_renderer_must_not_skip_a_gain() {
        let source = SOURCE.replace(
            "outlet audio voice.out",
            "gain trim voice.out 64\noutlet audio trim.out",
        );
        let error = bind(&source).expect_err("requires a different renderer");
        assert!(error.to_string().contains("dry voice"));
    }
}

//! Bind each scalar kernel to exactly one part of the voice state.

extern crate alloc;

use alloc::string::String;
use std::io;
use wavegraph_compiler::build::{Kernel::Tick, compile_region};

pub(super) fn bind(source: &str) -> io::Result<String> {
    // All six operations run at sample rate. The same region binder also
    // supports splitting out calculations that stay fixed over a span.
    let span = compile_region(
        source,
        "SubtractiveSignal",
        "audio",
        &[
            ("Oscillator", &[], Tick("frame.oscillator")),
            ("AmpAdsr", &[], Tick("frame.amp_envelope")),
            ("FilterAdsr", &[], Tick("frame.filter_envelope")),
            (
                "EnvelopeSource",
                &["amp", "independent"],
                Tick("frame.select"),
            ),
            ("LowPass", &["in", "modulation"], Tick("frame.low_pass")),
            ("Vca", &["in", "gain"], Tick("frame.amplify")),
        ],
    )
    .map_err(io::Error::other)?;
    Ok(span.into_expression())
}

#[cfg(test)]
mod tests {
    use super::alloc::string::ToString;
    use super::bind;

    const SOURCE: &str = include_str!("../../subtractive.wg");

    #[test]
    fn changing_the_gain_cable_changes_only_the_vca_argument() {
        let original = bind(SOURCE).expect("original voice");
        let rewired = SOURCE.replace("amp_env.out vca.gain", "filter_env.out vca.gain");
        let changed = bind(&rewired).expect("compatible levels");
        assert!(original.contains("frame.amplify(s4, s1)"));
        assert_eq!(
            changed,
            original.replace("frame.amplify(s4, s1)", "frame.amplify(s4, s2)")
        );
    }

    #[test]
    fn the_state_follows_the_role_across_declarations() {
        let source = SOURCE.replace(
            "node amp_env AmpAdsr\n    node filter_env FilterAdsr",
            "node filter_env FilterAdsr\n    node amp_env AmpAdsr",
        );
        let rust = bind(&source).expect("reordered contours");
        assert!(rust.contains("let s1 = frame.filter_envelope()"));
        assert!(rust.contains("let s2 = frame.amp_envelope()"));
        assert!(rust.contains("frame.select(s2, s1)"));
        assert!(rust.contains("frame.amplify(s4, s2)"));
    }

    #[test]
    fn two_nodes_cannot_advance_one_contour() {
        let error = bind(&SOURCE.replace("FilterAdsr", "AmpAdsr")).expect_err("shared state");
        assert!(error.to_string().contains("no scalar binding for AmpAdsr"));
    }
}

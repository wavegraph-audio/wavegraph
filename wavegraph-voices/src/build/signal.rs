//! Bind each scalar kernel to exactly one part of the voice state.

extern crate alloc;

use alloc::string::String;
use std::io;
use wavegraph_compiler::{NodeSpec, build::fuse, compile_source};

pub(super) fn bind(source: &str) -> io::Result<String> {
    // Port order determines argument order. Only this catalog supplies
    // Rust names. WGL aliases and declaration order are free to change.
    let signal = |inputs| NodeSpec {
        inputs,
        outputs: &["out"],
    };
    let mut kernels = [
        ("Oscillator", signal(&[]), Some("frame.oscillator")),
        ("AmpAdsr", signal(&[]), Some("frame.amp_envelope")),
        ("FilterAdsr", signal(&[]), Some("frame.filter_envelope")),
        (
            "EnvelopeSource",
            signal(&["amp", "independent"]),
            Some("frame.select"),
        ),
        (
            "LowPass",
            signal(&["in", "modulation"]),
            Some("frame.low_pass"),
        ),
        ("Vca", signal(&["in", "gain"]), Some("frame.amplify")),
    ];
    let graph = compile_source(source, "SubtractiveSignal", |kind| {
        kernels.iter().find(|k| k.0 == kind).map(|k| k.1)
    })
    .map_err(io::Error::other)?;
    if graph.nodes.len() != kernels.len()
        || !matches!(graph.outputs.as_slice(), [(name, _)] if name == "audio")
    {
        return Err(io::Error::other(
            "expected one of each voice kernel and one audio outlet",
        ));
    }

    // Two declarations of the same role would advance one clock twice.
    // Consume the binding on first use, independently of its object ID.
    fuse(&graph, |node| {
        let (_, _, call) = kernels
            .iter_mut()
            .find(|k| k.0 == node.kind && node.options.is_empty())?;
        call.take()
    })
    .map_err(io::Error::other)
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

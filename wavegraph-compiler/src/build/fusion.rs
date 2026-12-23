//! Fuse a single-rate source schedule into one Rust expression per frame.

use crate::{CompileError, CompiledSource, Node};
use alloc::{format, string::String, vec, vec::Vec};
use core::fmt::Write;
use wavegraph_core::bytecode::{Op, VERSION};

/// Emit a Rust block computing one sample of a mono source patch.
///
/// Bind each native object to a trusted method or function name such as
/// `frame.oscillator`. Each call consumes one value per input in port order
/// and returns one copyable value. The caller owns the loop and the state.
/// Rust checks the generated calls, including the types of intermediate
/// values. Never splice unchecked WGL names into the binding.
///
/// A frame is the smallest repeating schedule when every edge produces
/// and consumes one value per tick. Each call runs once, even when several
/// consumers use its result. Kernels must depend only on their own state
/// and current inputs, with no lookahead or shared mutable state.
///
/// # Errors
/// Rejects unsupported bytecode, missing bindings, repeated or missing
/// objects, unavailable inputs, and graphs without one common sink.
/// Built-in block operations need their own scalar implementations.
pub fn fuse(
    graph: &CompiledSource,
    mut kernel: impl FnMut(&Node) -> Option<&'static str>,
) -> Result<String, CompileError> {
    let [(_, output)] = graph.outputs.as_slice() else {
        return Err(CompileError::new(0, "fusion requires one signal outlet"));
    };
    let Some(mut code) = graph.bytecode.strip_prefix(&[VERSION]) else {
        return Err(CompileError::new(0, "invalid signal bytecode version"));
    };

    // Object IDs index declarations. Bus IDs instead count values in
    // execution order, so a later declaration can produce an earlier bus.
    let mut called = vec![false; graph.nodes.len()];
    let mut rust = String::from("{\n");
    let format_error = |_| CompileError::new(0, "cannot format Rust signal");
    let mut used = Vec::new();
    while !code.is_empty() {
        let (op, rest) =
            Op::decode(code).map_err(|_| CompileError::new(0, "invalid signal instruction"))?;
        code = rest;
        let Op::Call {
            object,
            inputs,
            outputs: 1,
        } = op
        else {
            return Err(CompileError::new(
                0,
                "fusion requires single-output native calls",
            ));
        };
        let index = usize::from(object);
        let Some(node) = graph.nodes.get(index) else {
            return Err(CompileError::new(0, "unknown signal object"));
        };
        if core::mem::replace(&mut called[index], true) {
            return Err(CompileError::new(node.line, "repeated signal object"));
        }
        let call = kernel(node).ok_or_else(|| {
            CompileError::new(node.line, format!("no scalar binding for {}", node.kind))
        })?;

        // A local preserves fan-out without duplicating state transitions.
        // Only previously emitted locals are available to this call.
        let next = used.len();
        let last = code.is_empty();
        rust.push_str("    ");
        if !last {
            write!(rust, "let s{next} = ").map_err(format_error)?;
        }
        write!(rust, "{call}(").map_err(format_error)?;
        for (port, &bus) in inputs.iter().enumerate() {
            let read = used
                .get_mut(usize::from(bus))
                .ok_or_else(|| CompileError::new(node.line, "signal input has no producer"))?;
            *read = true;
            if port != 0 {
                rust.push_str(", ");
            }
            write!(rust, "s{bus}").map_err(format_error)?;
        }
        rust.push_str(if last { ")\n" } else { ");\n" });
        used.push(last && next == usize::from(*output));
    }
    if used.is_empty() || used.len() != graph.nodes.len() {
        return Err(CompileError::new(0, "incomplete signal schedule"));
    }
    // Every edge points forward. If every nonterminal value is read,
    // following any path must therefore reach the exported final call.
    if used.contains(&false) {
        return Err(CompileError::new(0, "every signal must reach the outlet"));
    }
    rust.push('}');
    Ok(rust)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeSpec, compile_source};

    fn graph() -> CompiledSource {
        compile_source(
            "patch Test
             node sink Pair
             node src Counter
             connect src.out sink.b
             connect src.out sink.a
             outlet audio sink.out
             end",
            "Test",
            |kind| {
                Some(NodeSpec {
                    inputs: if kind == "Pair" { &["a", "b"] } else { &[] },
                    outputs: &["out"],
                })
            },
        )
        .expect("valid source")
    }

    #[test]
    fn fan_out_reads_a_local_in_execution_order() {
        let body = fuse(&graph(), |node| match node.kind.as_str() {
            "Pair" => Some("combine"),
            "Counter" => Some("state.advance"),
            _ => None,
        })
        .expect("scalar graph");
        assert_eq!(
            body,
            "{\n    let s0 = state.advance();\n    combine(s0, s0)\n}"
        );
    }

    #[test]
    fn reject_unsupported_or_out_of_order_calls() {
        let mut graph = graph();
        let bind = |_: &Node| Some("tick");
        for (op, reason) in [
            (
                Op::Call {
                    object: 0,
                    inputs: &[1, 1],
                    outputs: 1,
                },
                "no producer",
            ),
            (
                Op::Call {
                    object: 2,
                    inputs: &[],
                    outputs: 1,
                },
                "unknown signal object",
            ),
            (
                Op::Call {
                    object: 1,
                    inputs: &[],
                    outputs: 2,
                },
                "single-output",
            ),
            (Op::Mix { left: 0, right: 1 }, "single-output"),
        ] {
            op.encode(&mut graph.bytecode[1..])
                .expect("fits in the original program");
            let error = fuse(&graph, bind).expect_err("invalid first instruction");
            assert!(error.message.contains(reason), "{error}");
        }
    }

    #[test]
    fn never_emit_a_partial_schedule() {
        let mut graph = graph();
        assert!(fuse(&graph, |_| None).is_err());
        let bind = |_: &Node| Some("tick");
        let original = graph.bytecode.clone();
        for n in 0..original.len() {
            graph.bytecode.truncate(n);
            assert!(fuse(&graph, bind).is_err());
            graph.bytecode.clone_from(&original);
        }
        graph.bytecode.extend_from_slice(&original[1..]);
        assert!(fuse(&graph, bind).is_err());
        graph.bytecode = original;
        graph.outputs[0].1 = 0;
        assert!(fuse(&graph, bind).is_err());
        graph.outputs[0].1 = 2;
        assert!(fuse(&graph, bind).is_err());
        graph.outputs.clear();
        assert!(fuse(&graph, bind).is_err());
    }
}

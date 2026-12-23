//! Fuse a source schedule at the granularity chosen by its host.

use crate::{CompileError, CompiledSource, Node, NodeSpec, compile_source};
use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use core::fmt::Write;
use wavegraph_core::InstrumentId;
use wavegraph_core::bytecode::{Op, VERSION};

/// Emit a Rust block computing one tick of a single-output source patch.
///
/// Bind each native object to a trusted method or function name such as
/// `frame.oscillator`. Each call consumes one value per input in port order
/// and returns one copyable value. The caller owns the loop and the state.
/// Rust checks the generated calls, including the types of intermediate
/// values. Never splice unchecked WGL names into the binding.
///
/// One tick can cover a sample or a whole block. A block kernel can pass
/// borrowed slices to the next stage and run a separate fused loop inside
/// it. Each call runs once per tick, even when several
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
    Ok(fuse_span(graph, |node| kernel(node).map(Kernel::Tick))?.body)
}

/// A trusted Rust callable and its dependence on time within a span.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kernel {
    /// Run once per tick, even for constant inputs. Use this for stateful
    /// operations, frame inputs, and any operation whose purity is unknown.
    Tick(&'static str),
    /// A deterministic, side-effect-free function of its inputs and fixed
    /// span parameters. A source with no inputs promises a constant value.
    Pure(&'static str),
}

/// The two pieces of a loop specialized for a span of unchanged controls.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FusedSpan {
    /// Rust statements to insert once immediately before the loop.
    pub setup: String,
    /// A Rust block expression producing one output inside the loop.
    pub body: String,
}

/// Bind a named region of a patch to a fixed set of native operations.
///
/// Each entry gives a kind or canonical instance ID, input names in Rust
/// argument order, and a binding. For repeated kinds, use explicit IDs
/// such as `Adsr.1` and `Adsr.2` in the table and matching `instance=`
/// declarations in WGL. Each kind has one input signature and one output
/// named `out`. Each ID selects its own Rust state, independent of local
/// aliases and declaration order. Use [`fuse_span`] for custom options.
///
/// # Errors
/// Returns [`compile_source`] or [`fuse_span`] errors. Rejects missing or
/// repeated roles, conflicting signatures, options other than `instance`,
/// and any outlet other than the single named one.
pub fn compile_region(
    source: &str,
    name: &str,
    outlet: &str,
    bindings: &[(&str, &'static [&'static str], Kernel)],
) -> Result<FusedSpan, CompileError> {
    let end = source.lines().count();
    // WGL resolves ports by kind before scheduling calls. A repeated kind
    // must therefore agree on argument order even if the Rust methods differ.
    let mut ports = BTreeMap::new();
    let mut roles = BTreeMap::new();
    for &(role, inputs, kernel) in bindings {
        // Unaddressed native kinds can be arbitrary WGL words, e.g.
        // `low-pass`. Only a canonical ID names an instance here.
        let kind = InstrumentId::parse(role).map_or(role, |id| id.kind);
        if roles.insert(role, kernel).is_some() {
            return Err(CompileError::new(
                end,
                format!("duplicate binding for {role}"),
            ));
        }
        if let Some(previous) = ports.insert(kind, inputs) {
            if roles.contains_key(kind) {
                return Err(CompileError::new(
                    end,
                    format!("use explicit instances for {kind}"),
                ));
            }
            if previous != inputs {
                return Err(CompileError::new(
                    end,
                    format!("conflicting inputs for {kind}"),
                ));
            }
        }
    }
    let graph = compile_source(source, name, |kind| {
        Some(NodeSpec {
            inputs: ports.get(kind)?,
            outputs: &["out"],
        })
    })?;
    if !matches!(graph.outputs.as_slice(), [(port, _)] if port == outlet) {
        return Err(CompileError::new(
            end,
            format!("expected a single '{outlet}' outlet"),
        ));
    }

    // Consume each role once. An explicit ID can never fall back to a
    // bare kind or bind by declaration order.
    let span = fuse_span(&graph, |node| {
        let role = match node.options.as_slice() {
            [] => node.kind.as_str(),
            [_] => node.instance()?,
            _ => return None,
        };
        roles.remove(role)
    })?;
    if let Some(kind) = roles.keys().next() {
        return Err(CompileError::new(end, format!("missing {kind} in {name}")));
    }
    Ok(span)
}

/// Fuse a tick and move invariant calculations outside the loop.
///
/// The host defines the span boundaries and supplies the same trusted Rust
/// names as [`fuse`]. Insert [`FusedSpan::setup`] and [`FusedSpan::body`]
/// in the same enclosing scope. Both use bindings named `s0`, `s1`, etc.
/// The compiler can check data dependencies, but only the host knows
/// whether a kernel observes time or mutates state. In particular, a
/// filter with a constant coefficient still has memory and must tick.
///
/// # Errors
/// Rejects the same invalid or unsupported schedules as [`fuse`].
pub fn fuse_span(
    graph: &CompiledSource,
    mut kernel: impl FnMut(&Node) -> Option<Kernel>,
) -> Result<FusedSpan, CompileError> {
    let [(_, output)] = graph.outputs.as_slice() else {
        return Err(CompileError::new(0, "fusion requires one signal outlet"));
    };
    let Some(mut code) = graph.bytecode.strip_prefix(&[VERSION]) else {
        return Err(CompileError::new(0, "invalid signal bytecode version"));
    };

    // Object IDs index declarations. Bus IDs instead count values in
    // execution order, so a later declaration can produce an earlier bus.
    let mut called = vec![false; graph.nodes.len()];
    let mut setup = String::new();
    let mut body = String::from("{\n");
    let format_error = |_| CompileError::new(0, "cannot format Rust signal");
    let mut buses: Vec<Bus> = Vec::new();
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
        let binding = kernel(node).ok_or_else(|| {
            let role = node.instance().unwrap_or(&node.kind);
            CompileError::new(node.line, format!("no scalar binding for {role}"))
        })?;

        // In topological order every input already has a rate. Even a
        // pure operation must stay in the loop if any argument changes.
        let mut invariant = matches!(binding, Kernel::Pure(_));
        for &input in inputs {
            let bus = buses
                .get_mut(usize::from(input))
                .ok_or_else(|| CompileError::new(node.line, "signal input has no producer"))?;
            bus.used = true;
            invariant &= bus.invariant;
        }

        // Keep the bus ID when lifting a value into the enclosing scope.
        // A per-tick consumer can then use it like any other local.
        let next = buses.len();
        let last = code.is_empty();
        let rust = if invariant { &mut setup } else { &mut body };
        let (Kernel::Tick(call) | Kernel::Pure(call)) = binding;
        let tail = last && !invariant;
        rust.push_str("    ");
        if !tail {
            write!(rust, "let s{next} = ").map_err(format_error)?;
        }
        write!(rust, "{call}(").map_err(format_error)?;
        for (port, &bus) in inputs.iter().enumerate() {
            if port != 0 {
                rust.push_str(", ");
            }
            write!(rust, "s{bus}").map_err(format_error)?;
        }
        rust.push_str(if tail { ")\n" } else { ");\n" });
        if last && invariant {
            writeln!(body, "    s{next}").map_err(format_error)?;
        }
        buses.push(Bus {
            invariant,
            used: last && next == usize::from(*output),
        });
    }
    if buses.is_empty() || buses.len() != graph.nodes.len() {
        return Err(CompileError::new(0, "incomplete signal schedule"));
    }
    // Every edge points forward. If every nonterminal value is read,
    // following any path must therefore reach the exported final call.
    if buses.iter().any(|bus| !bus.used) {
        return Err(CompileError::new(0, "every signal must reach the outlet"));
    }
    body.push('}');
    Ok(FusedSpan { setup, body })
}

struct Bus {
    invariant: bool,
    used: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_fixed_region_requires_the_exact_declared_roles() {
        let source = "patch Lead\nnode a Source\noutlet audio a.out\nend";
        let inputs: &[&str] = &[];
        let binding = ("Source", inputs, Kernel::Tick("tick"));
        let extra = ("Other", inputs, Kernel::Tick("unused"));
        assert!(compile_region(source, "Lead", "audio", &[binding]).is_ok());
        assert!(compile_region(source, "Lead", "left", &[binding]).is_err());
        assert!(compile_region(source, "Lead", "audio", &[binding, extra]).is_err());
        assert!(compile_region(source, "Lead", "audio", &[binding, binding]).is_err());
        let options = source.replace("node a Source", "node a Source instance=fixed");
        assert!(compile_region(&options, "Lead", "audio", &[binding]).is_err());
    }

    #[test]
    fn instances_bind_by_id_instead_of_alias_or_call_order() {
        let source = "patch Pair
            node right Lfo instance=Lfo.2
            node left Lfo instance=Lfo.1
            node mix stereo-mix
            connect Lfo.1.out mix.left
            connect right.out mix.right
            outlet audio mix.out
            end";
        let inputs: &[&str] = &[];
        let bindings = [
            ("Lfo.1", inputs, Kernel::Tick("first")),
            ("Lfo.2", &[], Kernel::Tick("second")),
            ("stereo-mix", &["left", "right"], Kernel::Pure("mix")),
        ];
        let compile = |patch: &str| compile_region(patch, "Pair", "audio", &bindings);
        let pair = compile(source).expect("two clocks");
        assert_eq!(
            pair.body,
            "{\n    let s0 = second();\n    let s1 = first();\n    mix(s1, s0)\n}"
        );
        let renamed = source
            .replace("node left", "node renamed")
            .replace("Lfo.1.out", "renamed.out");
        assert_eq!(compile(&renamed).expect("local alias"), pair);
        let unknown = compile(&source.replace("Lfo.2", "Lfo.3")).expect_err("unbound state");
        assert!(unknown.message.contains("Lfo.3"));
        assert_eq!(unknown.line, 2);
        for option in ["", "instance=Lfo.1", "instance=Lfo.2 extra=1"] {
            assert!(compile(&source.replace("instance=Lfo.2", option)).is_err());
        }
    }

    #[test]
    fn repeated_roles_require_consistent_ports_and_explicit_ids() {
        let source = "patch Lead\nnode a Env instance=Env.1\noutlet audio a.out\nend";
        let inputs: &[&str] = &[];
        let first = ("Env.1", inputs, Kernel::Tick("one"));
        let bare = ("Env", inputs, Kernel::Tick("two"));
        let extra = ("Env.2", inputs, Kernel::Tick("two"));
        let gate: &[&str] = &["gate"];
        let other = ("Env.2", gate, Kernel::Tick("two"));
        for (bindings, reason) in [
            ([first, bare], "explicit instances"),
            ([bare, first], "explicit instances"),
            ([first, other], "conflicting inputs"),
            ([first, extra], "missing Env.2"),
        ] {
            let error = compile_region(source, "Lead", "audio", &bindings).expect_err(reason);
            assert!(error.message.contains(reason), "{error}");
        }
        assert!(compile_region(source, "Lead", "audio", &[bare]).is_err());
    }

    #[test]
    fn only_pure_calls_with_invariant_inputs_can_move() {
        for source in [Kernel::Tick("counter"), Kernel::Pure("held")] {
            for sink in [Kernel::Tick("filter"), Kernel::Pure("sum")] {
                let span = fuse_span(&graph(), |node| {
                    Some(if node.kind == "Counter" { source } else { sink })
                })
                .expect("valid schedule");
                let held = matches!(source, Kernel::Pure(_));
                assert_eq!(span.setup.contains("held()"), held);
                assert_eq!(span.body.contains("counter()"), !held);
                assert_eq!(
                    span.setup.contains("sum(s0, s0)"),
                    held && matches!(sink, Kernel::Pure(_))
                );
                assert_eq!(
                    span.body.contains("filter(s0, s0)"),
                    matches!(sink, Kernel::Tick(_))
                );
                if held && matches!(sink, Kernel::Pure(_)) {
                    assert_eq!(span.body, "{\n    s1\n}");
                }
            }
        }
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

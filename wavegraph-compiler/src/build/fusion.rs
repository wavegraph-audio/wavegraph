//! Fuse a source schedule at the granularity chosen by its host.

use crate::{
    CompileError, CompiledSource, Node, NodeSpec,
    ir::{self, Kind, Source},
};
use alloc::{borrow::Cow, collections::BTreeMap, format, string::String, vec, vec::Vec};
use core::fmt::Write;
use wavegraph_core::InstrumentId;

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
    Ok(fuse_span(graph, |node| kernel(node).map(Kernel::Tick))?.into_expression())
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

impl FusedSpan {
    /// Emit one evaluation with any required setup in the same scope.
    /// Use this for a single tick. For a loop, place `setup` before the
    /// loop and `body` inside it so the setup cost is paid only once.
    #[must_use]
    pub fn into_expression(self) -> String {
        if self.setup.is_empty() {
            self.body
        } else {
            format!("{{\n{}{}\n}}", self.setup, self.body)
        }
    }
}

/// Bind a named region with [`plan_region`] and emit its Rust loop fragments.
///
/// # Errors
/// Returns [`plan_region`] or [`FusionPlan::emit`] errors.
pub fn compile_region(
    source: &str,
    name: &str,
    outlet: &str,
    bindings: &[(&str, &'static [&'static str], Kernel)],
) -> Result<FusedSpan, CompileError> {
    plan_region(source, name, outlet, bindings)?.emit()
}

/// Bind a named region of a patch to a fixed set of native operations.
///
/// Each entry gives a kind or canonical instance ID, input names in Rust
/// argument order, and a binding. For repeated kinds, use explicit IDs
/// such as `Adsr.1` and `Adsr.2` in the table and matching `instance=`
/// declarations in WGL. Each kind has one input signature and one output
/// named `out`. Each ID selects its own Rust state, independent of local
/// aliases and declaration order. Use [`FusionPlan::analyze`] for custom
/// options or to specialize one existing schedule several times.
///
/// A fixed gain can move outside the loop. The multiply still consumes a
/// new oscillator sample on each tick, even though the multiply is pure.
///
/// ```
/// use wavegraph_compiler::build::{Kernel::{Pure, Tick}, Placement, plan_region};
/// let plan = plan_region(
///     "patch Tone
///      node osc Oscillator
///      node volume Level
///      node amp Multiply
///      connect osc.out amp.audio
///      connect volume.out amp.gain
///      outlet audio amp.out
///      end",
///     "Tone", "audio",
///     &[
///         ("Oscillator", &[], Tick("osc.sample")),
///         ("Level", &[], Pure("level")),
///         ("Multiply", &["audio", "gain"], Pure("multiply")),
///     ],
/// )?;
/// assert!(plan.steps().map(|(_, _, place)| place)
///     .eq([Placement::Tick, Placement::Setup, Placement::Tick]));
/// # Ok::<(), wavegraph_compiler::CompileError>(())
/// ```
///
/// # Errors
/// Returns [`ir::source`] or [`FusionPlan::analyze`] errors. Rejects missing or
/// repeated roles, conflicting signatures, options other than `instance`,
/// and any outlet other than the single named one.
pub fn plan_region(
    source: &str,
    name: &str,
    outlet: &str,
    bindings: &[(&str, &'static [&'static str], Kernel)],
) -> Result<FusionPlan<'static>, CompileError> {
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
    let graph = ir::source(source, name, |kind| {
        Some(NodeSpec {
            inputs: ports.get(kind)?,
            outputs: &["out"],
        })
    })?;
    if !matches!(graph.outputs().as_slice(), [(port, _)] if port == outlet) {
        return Err(CompileError::new(
            end,
            format!("expected a single '{outlet}' outlet"),
        ));
    }

    // Consume each role once. An explicit ID can never fall back to a
    // bare kind or bind by declaration order.
    let plan = FusionPlan::bind(Cow::Owned(graph), |node| {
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
    Ok(plan)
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
    kernel: impl FnMut(&Node) -> Option<Kernel>,
) -> Result<FusedSpan, CompileError> {
    // A caller can edit the bytes or exports of a CompiledSource. Check
    // that boundary before trusting the same invariants as a fresh schedule.
    let source = Source::from_compiled(graph)?;
    FusionPlan::analyze(&source, kernel)?.emit()
}

/// How frequently a kernel must run for this particular span.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    /// Evaluate once before the loop and share the result across ticks.
    Setup,
    /// Evaluate once per loop iteration and share the result within that tick.
    Tick,
}

/// A specialization of a single-output signal schedule for one span.
///
/// The original operations retain their value IDs. For each operation,
/// a trusted binding and its placement determine how to compute its value.
/// A host can inspect the decisions with [`Self::steps`] before formatting
/// any Rust. The host chooses the span boundaries and the unit of a tick.
#[derive(Clone, Debug)]
pub struct FusionPlan<'a> {
    source: Cow<'a, Source>,
    bindings: Vec<(Kernel, Placement)>,
}

impl<'a> FusionPlan<'a> {
    /// Specialize an existing schedule without re-parsing or encoding it.
    ///
    /// A held contour can supply a pure constant during sustain and tick
    /// during attack. In both cases the oscillator it drives must keep
    /// advancing its phase. Bind stateful calls with [`Kernel::Tick`].
    ///
    /// # Errors
    /// Requires a binding for each native call, one value per call, and a
    /// single exported result reached by all calls. Built-in block gain
    /// and mix operations have no scalar binding.
    pub fn analyze(
        source: &'a Source,
        kernel: impl FnMut(&Node) -> Option<Kernel>,
    ) -> Result<Self, CompileError> {
        Self::bind(Cow::Borrowed(source), kernel)
    }

    fn bind(
        source: Cow<'a, Source>,
        mut kernel: impl FnMut(&Node) -> Option<Kernel>,
    ) -> Result<Self, CompileError> {
        let [(_, output)] = source.outputs().as_slice() else {
            return Err(CompileError::new(0, "fusion requires one signal outlet"));
        };
        let mut bindings: Vec<(Kernel, Placement)> = Vec::with_capacity(source.operations().len());
        let mut used = vec![false; source.operations().len()];

        for op in source.operations() {
            // One output per operation makes the index of each binding
            // equal to the value ID it produces. Look up the native state
            // separately, since declarations can precede their inputs.
            let (Kind::Call(id), 1) = (op.kind, op.outputs.len()) else {
                return Err(CompileError::new(
                    op.line,
                    "fusion requires single-output native calls",
                ));
            };
            let node = &source.nodes()[id.index()];
            let binding = kernel(node).ok_or_else(|| {
                let role = node.instance().unwrap_or(&node.kind);
                CompileError::new(node.line, format!("no scalar binding for {role}"))
            })?;

            // Every input comes from an earlier call. A pure call can
            // move to setup exactly when all of those calls moved too.
            // Mark every input used even if one already forced a tick.
            let mut placement = match binding {
                Kernel::Pure(_) => Placement::Setup,
                Kernel::Tick(_) => Placement::Tick,
            };
            for input in &op.inputs {
                used[input.index()] = true;
                if bindings[input.index()].1 == Placement::Tick {
                    placement = Placement::Tick;
                }
            }
            bindings.push((binding, placement));
        }

        // Edges point forward, so every path eventually reaches a value
        // with no consumer. If only the export can end a path, every call
        // contributes to the result and the final call produces it.
        used[output.index()] = true;
        if let Some((op, _)) = source.operations().iter().zip(used).find(|(_, read)| !read) {
            return Err(CompileError::new(
                op.line,
                "every signal must reach the outlet",
            ));
        }
        Ok(Self { source, bindings })
    }

    /// Resolve the original declarations and outlet names for this plan.
    #[must_use]
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Inspect operations in schedule order with the host's binding and the
    /// inferred placement. Within each placement the order stays unchanged.
    pub fn steps(&self) -> impl ExactSizeIterator<Item = (&ir::Operation, Kernel, Placement)> {
        self.source
            .operations()
            .iter()
            .zip(&self.bindings)
            .map(|(op, &(kernel, placement))| (op, kernel, placement))
    }

    /// Emit setup statements and a Rust expression for each tick.
    ///
    /// # Errors
    /// Fails if the Rust source cannot be formatted.
    pub fn emit(&self) -> Result<FusedSpan, CompileError> {
        let mut setup = String::new();
        let mut body = String::from("{\n");
        let format_error = |_| CompileError::new(0, "cannot format Rust signal");

        for (op, binding, placement) in self.steps() {
            // Keep the value ID when lifting a local into the enclosing
            // scope. Each consumer can refer to the same name from either
            // fragment, even when the producer has multiple consumers.
            let next = op.outputs.start;
            let last = op.outputs.end == self.bindings.len();
            let rust = match placement {
                Placement::Setup => &mut setup,
                Placement::Tick => &mut body,
            };
            let (Kernel::Tick(call) | Kernel::Pure(call)) = binding;
            let tail = last && placement == Placement::Tick;
            rust.push_str("    ");
            if !tail {
                write!(rust, "let s{next} = ").map_err(format_error)?;
            }
            write!(rust, "{call}(").map_err(format_error)?;
            for (port, input) in op.inputs.iter().enumerate() {
                if port != 0 {
                    rust.push_str(", ");
                }
                write!(rust, "s{}", input.index()).map_err(format_error)?;
            }

            // The body returns the final call directly when it ticks.
            // If setup computed the result, each tick reads its local.
            rust.push_str(if tail { ")\n" } else { ");\n" });
            if last && placement == Placement::Setup {
                writeln!(body, "    s{next}").map_err(format_error)?;
            }
        }
        body.push('}');
        Ok(FusedSpan { setup, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wavegraph_core::bytecode::Op;

    fn schedule() -> Source {
        ir::source(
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

    fn graph() -> CompiledSource {
        schedule().into_compiled()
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
        let schedule = schedule();
        for source in [Kernel::Tick("counter"), Kernel::Pure("held")] {
            for sink in [Kernel::Tick("filter"), Kernel::Pure("sum")] {
                let bind = |node: &Node| Some(if node.kind == "Counter" { source } else { sink });
                let plan = FusionPlan::analyze(&schedule, bind).expect("valid schedule");
                let mut steps = plan.steps();
                let (_, first, start) = steps.next().expect("source");
                let (pair, second, end) = steps.next().expect("sink");
                assert_eq!((first, second), (source, sink));
                assert_eq!(pair.inputs[0], pair.inputs[1]);
                assert!(steps.next().is_none());

                // A constant source moves. Its consumer moves only when
                // that consumer also promises to have no state.
                assert_eq!(start == Placement::Setup, matches!(source, Kernel::Pure(_)));
                assert_eq!(
                    end == Placement::Setup,
                    start == Placement::Setup && matches!(sink, Kernel::Pure(_))
                );
                let span = plan.emit().expect("valid span");
                assert_eq!(span, fuse_span(&graph(), bind).expect("bytecode path"));
                if end == Placement::Setup {
                    assert_eq!(span.body, "{\n    s1\n}");
                }
            }
        }
    }

    #[test]
    fn one_tick_keeps_the_setup_in_scope() {
        let plan = plan_region(
            "patch Lead
             node speed Constant
             node osc Phase
             connect speed.out osc.step
             outlet audio osc.out
             end",
            "Lead",
            "audio",
            &[
                ("Constant", &[], Kernel::Pure("rate")),
                ("Phase", &["step"], Kernel::Tick("advance")),
            ],
        )
        .expect("constant pitch");
        assert!(
            plan.steps()
                .map(|(_, _, place)| place)
                .eq([Placement::Setup, Placement::Tick])
        );
        assert_eq!(
            plan.emit().expect("single evaluation").into_expression(),
            "{\n    let s0 = rate();\n{\n    advance(s0)\n}\n}"
        );
    }

    #[test]
    fn unsupported_schedules_report_the_wgl_line() {
        // Each example is valid for the block interpreter. The scalar
        // renderer must reject it before writing even a partial loop.
        for (body, line, reason) in [
            ("mix b a.out a.out", 3, "single-output"),
            ("gain b a.out 64", 3, "single-output"),
            ("node b Pair", 3, "single-output"),
            ("node b Voice", 2, "reach the outlet"),
        ] {
            let source = format!("patch Test\nnode a Voice\n{body}\noutlet audio b.out\nend");
            let schedule = ir::source(&source, "Test", |kind| {
                Some(NodeSpec {
                    inputs: &[],
                    outputs: if kind == "Pair" {
                        &["out", "aux"]
                    } else {
                        &["out"]
                    },
                })
            })
            .expect("valid block graph");
            let error = FusionPlan::analyze(&schedule, |_| Some(Kernel::Tick("tick")))
                .expect_err("unsupported fusion");
            assert_eq!(error.line, line);
            assert!(error.message.contains(reason), "{error}");
        }
    }

    #[test]
    fn reject_unsupported_or_out_of_order_calls() {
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
            (Op::Mix { left: 0, right: 1 }, "no producer"),
        ] {
            // Instructions have different lengths. Corrupting one fixture
            // must not overwrite the following call in another case.
            let mut graph = graph();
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

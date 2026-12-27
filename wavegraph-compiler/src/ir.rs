//! The checked signal schedule between WGL and its backends.
//!
//! A native object has a [declaration index](NodeId) for its state and
//! produces zero or more [values](ValueId) when it runs. Consider a filter
//! declared before its oscillator. The filter still owns object zero, but
//! the oscillator must run first to produce value zero.
//!
//! ```
//! use wavegraph_compiler::{NodeSpec, ir::{self, Kind}};
//!
//! let patch = ir::source(
//!     "patch Lead
//!      node tone Filter
//!      node osc Saw
//!      connect osc.out tone.audio
//!      outlet dry osc.out
//!      outlet wet tone.out
//!      end",
//!     "Lead",
//!     |kind| Some(NodeSpec {
//!         inputs: if kind == "Filter" { &["audio"] } else { &[] },
//!         outputs: &["out"],
//!     }),
//! )?;
//! let first = &patch.operations()[0];
//! let Kind::Call(id) = first.kind else { unreachable!() };
//! assert_eq!(patch.nodes()[id.index()].alias, "osc");
//! assert_eq!(id.index(), 1);
//! assert_eq!(first.outputs, 0..1);
//! assert_eq!(patch.operations()[1].inputs[0], patch.outputs()[0].1);
//! # Ok::<(), wavegraph_compiler::CompileError>(())
//! ```
//!
//! A value describes a connection. The block interpreter uses a buffer for
//! each value. A Rust generator can keep a shared sample in a local or
//! pass a borrowed slice between kernels. Neither representation requires
//! re-running a producer for each consumer.

mod bytecode;

use crate::{CompileError, Module, Node, NodeSpec, Resources, Signals, subpatch::Domain};
use alloc::{format, string::String, vec::Vec};
use core::ops::Range;

/// Index in the native object table, fixed before scheduling.
/// A WGL `instance=` binding on the corresponding [Node] can persist
/// across changes to declaration order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeId(pub(super) u8);

impl NodeId {
    /// Look up the declared state in [Schedule::nodes].
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Index of one result in execution order. Multiple cables can read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValueId(pub(super) u8);

impl ValueId {
    /// Look up this result in a backend's value table.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A signal operation before choosing how to store its results.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// Invoke the native object with its signal inputs in catalog order.
    Call(NodeId),
    /// Scale the input by the given level in units of 1/128.
    Gain(u8),
    /// Add two inputs in the backend's internal signal format.
    Mix,
}

/// A scheduled invocation. The compiler retains declaration lines for
/// built-ins too, so a backend can point to an unsupported gain or mix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Operation {
    /// Native call or built-in arithmetic.
    pub kind: Kind,
    /// Previously produced results in argument order, including repeats.
    pub inputs: Vec<ValueId>,
    /// Consecutive value indices, in outlet order. A sink has an empty range.
    pub outputs: Range<usize>,
    /// One-based WGL declaration line, or zero if absent from imported code.
    pub line: usize,
}

impl Operation {
    // If n values precede the operation and it produces k results, inputs
    // must lie in 0..n, outputs in n..n+k. A byte names values 0 through
    // 255, so the exclusive end can be 256, even for a sink at 256..256.
    pub(super) fn new(
        kind: Kind,
        inputs: Vec<ValueId>,
        start: usize,
        count: usize,
        line: usize,
    ) -> Result<Self, CompileError> {
        if inputs.iter().any(|input| input.index() >= start) {
            return Err(CompileError::new(line, "signal input has no producer"));
        }
        let end = start.saturating_add(count);
        if end > 256 {
            return Err(CompileError::new(line, "patch exceeds 256 signal buses"));
        }
        Ok(Self {
            kind,
            inputs,
            outputs: start..end,
            line,
        })
    }
}

/// A topologically ordered signal program with its native bindings and
/// selected output values. Inspect it by reference or consume it to emit
/// the existing [rack](crate::CompiledPatch) or [source](crate::CompiledSource).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Schedule<Outputs = [ValueId; 2]> {
    pub(super) nodes: Vec<Node>,
    pub(super) operations: Vec<Operation>,
    pub(super) outputs: Outputs,
}

/// Each named outlet selects an existing value in WGL outlet order.
/// Two outlets can export the same value.
pub type Source = Schedule<Vec<(String, ValueId)>>;

impl<Outputs> Schedule<Outputs> {
    /// Native declarations in binding order. Built-ins take no state slots.
    #[must_use]
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// One step per expanded operation, with producers before consumers.
    #[must_use]
    pub fn operations(&self) -> &[Operation] {
        &self.operations
    }

    /// Stereo pair for a rack or named exports for a [Source].
    #[must_use]
    pub fn outputs(&self) -> &Outputs {
        &self.outputs
    }

    /// Count of logical results before any storage reuse.
    #[must_use]
    pub fn value_count(&self) -> usize {
        self.operations.last().map_or(0, |op| op.outputs.end)
    }

    // Each WGL declaration has one call and occupies one dense state slot.
    // Built-ins occupy instruction and signal space but pass no slices to
    // a native processor. Count directly from the IR before encoding.
    fn measure(&self, taps: usize) -> Resources {
        let mut report = Resources {
            objects: self.nodes.len(),
            calls: self.nodes.len(),
            operations: self.operations.len(),
            values: self.value_count(),
            taps,
            ..Resources::default()
        };
        for operation in &self.operations {
            if let Kind::Call(_) = operation.kind {
                report.max_inputs = report.max_inputs.max(operation.inputs.len());
                report.max_outputs = report.max_outputs.max(operation.outputs.len());
            }
        }
        report
    }
}

impl Schedule {
    /// Block VM requirements for the stereo rack, including both taps
    /// even when the left and right channels share a bus.
    #[must_use]
    pub fn resources(&self) -> Resources {
        self.measure(self.outputs.len())
    }
}

impl Source {
    /// Block VM requirements for the source and its named taps. A fused
    /// Rust loop can use scalar locals in place of these logical buses.
    #[must_use]
    pub fn resources(&self) -> Resources {
        self.measure(self.outputs.len())
    }
}

/// Resolve a rack and select its left and right outputs before encoding.
///
/// # Errors
/// Rejects the same invalid graphs as [crate::compile].
pub fn rack(
    source: &str,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> Result<Schedule, CompileError> {
    Module::parse(source)?.rack(catalog)
}

impl Module<'_> {
    /// Schedule the top-level stereo wiring against a native catalog.
    ///
    /// # Errors
    /// Returns the graph and resource errors described by [rack].
    pub fn rack(
        &self,
        catalog: impl Fn(&str) -> Option<NodeSpec>,
    ) -> Result<Schedule, CompileError> {
        let mut graph = self.expand(Domain::Signal)?;
        Signals::bind(&mut graph, catalog)?.schedule(&graph, |bus| {
            let output = |index: usize, side: &str| {
                let binding = graph.stereo[index].as_ref().ok_or_else(|| {
                    CompileError::new(graph.last_line, format!("missing {side} output"))
                })?;
                bus(binding)
            };
            Ok([output(0, "left")?, output(1, "right")?])
        })
    }
    /// Schedule one source definition, preserving its named exports.
    /// The returned schedule owns its bindings and can outlive the module.
    ///
    /// # Errors
    /// Returns the graph and resource errors described by [source].
    pub fn source(
        &self,
        name: &str,
        catalog: impl Fn(&str) -> Option<NodeSpec>,
    ) -> Result<Source, CompileError> {
        let mut graph = self.expand(Domain::Source {
            name,
            messages: false,
        })?;
        Signals::bind(&mut graph, catalog)?.source(&graph)
    }
}

/// Resolve a named source patch for a build script or a bytecode host.
///
/// # Errors
/// Rejects the same invalid graphs as [crate::compile_source].
pub fn source(
    source: &str,
    name: &str,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> Result<Source, CompileError> {
    Module::parse(source)?.source(name, catalog)
}

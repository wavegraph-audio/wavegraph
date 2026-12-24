#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;
#[cfg(feature = "build")]
extern crate std;

#[cfg(feature = "build")]
pub mod build;
pub mod ir;
mod notes;
mod subpatch;
mod syntax;

pub use notes::{NoteOutlet, compile_note_patch};
pub use syntax::Endpoint;

use alloc::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::fmt;
use ir::{Kind, NodeId, Operation, Schedule, ValueId};
use subpatch::{Graph, Leaf, Pin, Wire};
use wavegraph_core::InstrumentId;

/// Signal inlet and outlet names in the order declared by a native processor.
/// Names must be distinct within each direction. Each dot-separated component
/// starts with an ASCII letter and can contain letters, digits, and underscores.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeSpec {
    /// Signal inlet names, excluding message ports.
    pub inputs: &'static [&'static str],
    /// Signal outlet names, excluding message ports.
    pub outputs: &'static [&'static str],
}

impl NodeSpec {
    fn validate(self, kind: &str, line: usize) -> Result<(), CompileError> {
        for (direction, ports) in [("inlet", self.inputs), ("outlet", self.outputs)] {
            if ports.len() > usize::from(u8::MAX) {
                return Err(CompileError::new(
                    line,
                    format!("'{kind}' exceeds 255 signal {direction}s"),
                ));
            }
            for (index, name) in ports.iter().enumerate() {
                if !syntax::valid_port(name) {
                    return Err(CompileError::new(
                        line,
                        format!(
                            "invalid {direction} name '{name}' on '{kind}'. Start each component with a letter, as in 'voice1.out'"
                        ),
                    ));
                }
                if ports[..index].contains(name) {
                    return Err(CompileError::new(
                        line,
                        format!("duplicate {direction} '{name}' on '{kind}'"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One native instance in the compiled program's object table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    /// Name used in connections.
    pub alias: String,
    /// Processor type in the host's catalog.
    pub kind: String,
    /// Type-specific constructor options, in source order.
    pub options: Vec<(String, String)>,
    /// One-based source line for errors instantiating this processor.
    pub line: usize,
}

impl Node {
    /// Canonical ID declared by `instance=`, independent of the local alias.
    #[must_use]
    pub fn instance(&self) -> Option<&str> {
        self.options
            .iter()
            .find(|(key, _)| key == "instance")
            .map(|(_, id)| id.as_str())
    }

    /// Enclosing patch path and local name of this expanded node.
    #[must_use]
    pub fn scoped_alias(&self) -> (&str, &str) {
        self.alias.rsplit_once('.').unwrap_or(("", &self.alias))
    }
}

/// A signal schedule and the host bindings needed to run it.
///
/// [Racks](compile) select left and right buses. A [source patch](compile_source)
/// exposes the same buses by name, in outlet declaration order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompiledPatch<Outputs = [u8; 2]> {
    /// Object table in declaration order. Bytecode calls index this table.
    pub nodes: Vec<Node>,
    /// Signal bytecode, including its version byte.
    pub bytecode: Vec<u8>,
    /// The selected signal buses. Two outlets can tap the same bus.
    pub outputs: Outputs,
}

/// A source instrument with one bus ID per named signal outlet.
pub type CompiledSource = CompiledPatch<Vec<(String, u8)>>;

/// An error in a patch source file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompileError {
    /// One-based source line, or the end of the file for a missing declaration.
    pub line: usize,
    /// Description of what could not be compiled.
    pub message: String,
}

impl CompileError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl core::error::Error for CompileError {}

#[derive(Clone, Copy)]
struct PortRef {
    object: usize,
    port: usize,
}

struct Object<'a> {
    alias: &'a str,
    line: usize,
    spec: NodeSpec,
    kind: Kind,
    sources: Vec<Option<PortRef>>,
}

const GAIN: NodeSpec = NodeSpec {
    inputs: &["in"],
    outputs: &["out"],
};
const MIX: NodeSpec = NodeSpec {
    inputs: &["left", "right"],
    outputs: &["out"],
};

/// Compile source text against a catalog of available processor types.
///
/// The host supplies named signal ports and interprets the type-specific
/// options on each returned node. Patch compilation runs outside the audio loop.
///
/// # Errors
/// Rejects malformed declarations, missing or ambiguous bindings, cycles, and
/// graphs exceeding the bytecode format limits.
pub fn compile(
    source: &str,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> Result<CompiledPatch, CompileError> {
    Ok(ir::rack(source, catalog)?.into_compiled())
}

/// Compile a named WGL `patch` as a source with independent signal outlets.
///
/// Select the definition directly, leaving any top-level rack or note wiring
/// to its own compiler. The source can contain subpatches and forward cables.
/// A host can bind the program to native processes or specialize the schedule
/// at build time. An outlet names an existing bus and adds no instruction.
///
/// # Errors
/// Rejects missing definitions, external signal inlets, empty interfaces,
/// MIDI filters on signals, and the same invalid connections as [`compile`].
pub fn compile_source(
    source: &str,
    name: &str,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> Result<CompiledSource, CompileError> {
    Ok(ir::source(source, name, catalog)?.into_compiled())
}

fn source_signals(
    graph: &Graph<'_>,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
) -> Result<ir::Source, CompileError> {
    if graph.outlets.is_empty() {
        return Err(CompileError::new(
            graph.last_line,
            "a source patch requires a signal outlet",
        ));
    }
    compile_signals(graph, catalog, |bus| {
        graph
            .outlets
            .iter()
            .map(|(name, binding)| Ok(((*name).into(), bus(binding)?)))
            .collect()
    })
}

// Both interfaces select from the same scheduled buses. Keep stereo routing
// a fixed pair so existing callers never allocate a table of outlet names.
type Bus<'a> = dyn Fn(&subpatch::Binding<'_>) -> Result<ValueId, CompileError> + 'a;

fn compile_signals<Outputs>(
    graph: &Graph<'_>,
    catalog: impl Fn(&str) -> Option<NodeSpec>,
    select: impl FnOnce(&Bus<'_>) -> Result<Outputs, CompileError>,
) -> Result<Schedule<Outputs>, CompileError> {
    let mut nodes = Vec::new();
    let mut objects = Vec::new();
    for (line, alias, leaf) in &graph.leaves {
        let line = *line;
        let (spec, kind) = match leaf {
            Leaf::Native(kind, options) => {
                let id = u8::try_from(nodes.len())
                    .map_err(|_| CompileError::new(line, "patch exceeds 256 native nodes"))?;
                let spec = catalog(kind).ok_or_else(|| {
                    CompileError::new(line, format!("unknown node type '{kind}'"))
                })?;
                spec.validate(kind, line)?;
                nodes.push(bind_node(line, alias, kind, options)?);
                (spec, Kind::Call(NodeId(id)))
            }
            Leaf::Gain(level) => (GAIN, Kind::Gain(*level)),
            Leaf::Mix => (MIX, Kind::Mix),
        };
        objects.push(Object {
            alias,
            line,
            spec,
            kind,
            sources: vec![None; spec.inputs.len()],
        });
    }

    // Both spellings address the same object. IDs are unique across the
    // project, but cables can only reach nodes in their own patch.
    let mut ids = BTreeMap::new();
    let mut instances = BTreeSet::new();
    for (index, object) in objects.iter().enumerate() {
        ids.insert(Cow::Borrowed(object.alias), index);
        if let Kind::Call(id) = object.kind {
            let node = &nodes[id.index()];
            if let Some(instance) = node.instance() {
                if !instances.insert(instance) {
                    return Err(CompileError::new(
                        node.line,
                        format!("duplicate instance ID '{instance}'"),
                    ));
                }
                let (scope, _) = node.scoped_alias();
                ids.insert(Cow::Owned(subpatch::qualify(scope, instance)), index);
            }
        }
    }

    // Check exported ports even if this parent instance leaves one unused.
    for binding in graph.links.values() {
        let pin = graph.source(&binding.from, binding.line, |_| {})?;
        resolve_port(&objects, &ids, binding.line, pin, false)?;
    }
    for Wire { line, from, to } in &graph.wires {
        let line = *line;
        let source = resolve_port(
            &objects,
            &ids,
            line,
            graph.source(from, line, |_| {})?,
            false,
        )?;
        let inlet = resolve_port(&objects, &ids, line, to, true)?;
        if objects[inlet.object].sources[inlet.port]
            .replace(source)
            .is_some()
        {
            return Err(CompileError::new(
                line,
                format!("inlet '{}.{}' already connected", to.alias, to.port),
            ));
        }
    }
    let (operations, bases) = schedule(&objects)?;
    let outputs = select(&|binding| {
        let pin = graph.source(&binding.from, binding.line, |_| {})?;
        let port = resolve_port(&objects, &ids, binding.line, pin, false)?;
        port.value(&bases, binding.line)
    })?;
    Ok(Schedule {
        nodes,
        operations,
        outputs,
    })
}

fn bind_node(
    line: usize,
    alias: &str,
    kind: &str,
    options: &[(&str, &str)],
) -> Result<Node, CompileError> {
    let mut node = Node {
        alias: alias.into(),
        kind: kind.into(),
        options: Vec::with_capacity(options.len()),
        line,
    };
    for &(key, value) in options {
        if node.options.iter().any(|(name, _)| name == key) {
            return Err(CompileError::new(line, format!("duplicate '{key}' option")));
        }
        let value = if key == "instance" {
            InstrumentId::parse_saved(value)
                .filter(|id| id.kind == kind)
                .ok_or_else(|| {
                    CompileError::new(
                        line,
                        format!("expected a '{kind}' instance ID, found '{value}'"),
                    )
                })?
                .to_string()
        } else {
            value.into()
        };
        node.options.push((key.into(), value));
    }
    Ok(node)
}

fn resolve_port(
    objects: &[Object<'_>],
    ids: &BTreeMap<Cow<'_, str>, usize>,
    line: usize,
    pin: &Pin<'_>,
    inlet: bool,
) -> Result<PortRef, CompileError> {
    let (alias, name) = (pin.alias.as_str(), pin.port);
    let &object = ids
        .get(alias)
        .ok_or_else(|| CompileError::new(line, format!("unknown object '{alias}'")))?;
    let spec = objects[object].spec;
    let (label, names) = if inlet {
        ("inlet", spec.inputs)
    } else {
        ("outlet", spec.outputs)
    };
    let port = names.iter().position(|&p| p == name).ok_or_else(|| {
        CompileError::new(line, format!("unknown signal {label} '{alias}.{name}'"))
    })?;
    Ok(PortRef { object, port })
}

impl PortRef {
    // An outlet's position within its producer is fixed by the catalog.
    // Both internal cables and public exports refer to this same value.
    fn value(self, bases: &[usize], line: usize) -> Result<ValueId, CompileError> {
        u8::try_from(bases[self.object].saturating_add(self.port))
            .map(ValueId)
            .map_err(|_| CompileError::new(line, "patch exceeds 256 signal buses"))
    }
}

// Kahn's algorithm (A. B. Kahn, "Topological sorting of large networks",
// CACM 5(11), 1962). Keep the lowest declaration index ready to break ties.
// Node IDs stay fixed even when a forward cable changes the execution order.
fn schedule(objects: &[Object<'_>]) -> Result<(Vec<Operation>, Vec<usize>), CompileError> {
    // Count incoming cables, including two ports reading the same value.
    // Each edge has one matching entry in its producer's consumer list.
    let mut consumers = vec![Vec::new(); objects.len()];
    let mut pending = Vec::with_capacity(objects.len());
    let mut ready = BTreeSet::new();
    for (id, object) in objects.iter().enumerate() {
        for (name, source) in object.spec.inputs.iter().zip(&object.sources) {
            let source = source.ok_or_else(|| {
                CompileError::new(
                    object.line,
                    format!("unconnected inlet '{}.{name}'", object.alias),
                )
            })?;
            consumers[source.object].push(id);
        }
        pending.push(object.sources.len());
        if object.sources.is_empty() {
            ready.insert(id);
        }
    }

    // Only ready operations can consume values. By induction their producers
    // already have a base, even when the producer appears later in the file.
    let mut operations = Vec::with_capacity(objects.len());
    let mut bases = vec![0usize; objects.len()];
    let mut next = 0;
    while let Some(id) = ready.pop_first() {
        let object = &objects[id];
        let inputs = object
            .sources
            .iter()
            .flatten()
            .map(|source| source.value(&bases, object.line))
            .collect::<Result<Vec<_>, _>>()?;

        // Reserve consecutive values for this operation, then release its
        // dependents. The first new value is also the base of outlet zero.
        let op = Operation::new(
            object.kind,
            inputs,
            next,
            object.spec.outputs.len(),
            object.line,
        )?;
        bases[id] = next;
        next = op.outputs.end;
        operations.push(op);
        for &dependent in &consumers[id] {
            pending[dependent] = pending[dependent].saturating_sub(1);
            if pending[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }

    // With no ready producer left, any unsatisfied dependency leads back
    // to a cycle. Keep the declaration line for the blocked operation.
    if let Some(id) = pending.iter().position(|&count| count > 0) {
        let object = &objects[id];
        return Err(CompileError::new(
            object.line,
            format!("signal cycle prevents scheduling '{}'", object.alias),
        ));
    }
    Ok((operations, bases))
}

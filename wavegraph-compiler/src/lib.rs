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
pub use subpatch::Module;
pub use syntax::Endpoint;
pub use wavegraph_core::bytecode::Resources;

use alloc::{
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
    fn unknown_kind(&self) -> CompileError {
        CompileError::new(
            self.line,
            format!("unknown node type '{}' at '{}'", self.kind, self.alias),
        )
    }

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
    /// Zero means there is no source location, as with an unknown host
    /// override or an invalid bytecode instruction.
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

struct Object {
    alias: String,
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

// One registration pass assigns state slots before either kind of cable
// is resolved. The signal scheduler also sees stateless gains and mixes.
struct Signals {
    nodes: Vec<Node>,
    objects: Vec<Object>,
}

impl Signals {
    fn source(self, graph: &Graph<'_>) -> Result<ir::Source, CompileError> {
        if graph.outlets.is_empty() {
            return Err(CompileError::new(
                graph.last_line,
                "a source patch requires a signal outlet",
            ));
        }
        self.schedule(graph, |bus| {
            graph
                .outlets
                .iter()
                .map(|(name, binding)| Ok(((*name).into(), bus(binding)?)))
                .collect()
        })
    }

    // In the signal-only language every catalog entry owns a state slot.
    fn bind(
        graph: &mut Graph<'_>,
        catalog: impl Fn(&str) -> Option<NodeSpec>,
    ) -> Result<Self, CompileError> {
        Self::register(graph, |node, _| {
            catalog(&node.kind)
                .map(Some)
                .ok_or_else(|| node.unknown_kind())
        })
    }

    // The callback can attach typed receivers to the next native slot. A
    // message-only conversion returns None and consumes neither a slot nor a bus.
    fn register(
        graph: &mut Graph<'_>,
        mut register: impl FnMut(&Node, usize) -> Result<Option<NodeSpec>, CompileError>,
    ) -> Result<Self, CompileError> {
        let mut nodes = Vec::new();
        let mut objects = Vec::new();
        let mut aliases = BTreeMap::new();
        let mut instances = BTreeSet::new();
        for (line, alias, leaf) in core::mem::take(&mut graph.leaves) {
            let (spec, kind) = match leaf {
                Leaf::Native(kind, options) => {
                    let node = bind_node(line, &alias, kind, &options)?;
                    if let Some(id) = node.instance() {
                        if !instances.insert(id.to_string()) {
                            return Err(CompileError::new(
                                line,
                                format!("duplicate instance ID '{id}' at '{alias}'"),
                            ));
                        }
                        // IDs must be unique across the graph. Only a cable
                        // in the declaring scope can use that spelling.
                        aliases.insert(subpatch::qualify(node.scoped_alias().0, id), alias.clone());
                    }
                    let Some(spec) = register(&node, nodes.len())? else {
                        continue;
                    };
                    let id = u8::try_from(nodes.len())
                        .map_err(|_| CompileError::new(line, "patch exceeds 256 native nodes"))?;
                    spec.validate(kind, line)?;
                    nodes.push(node);
                    (spec, Kind::Call(NodeId(id)))
                }
                Leaf::Gain(level) => (GAIN, Kind::Gain(level)),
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

        graph.resolve_instances(&aliases);
        Ok(Self { nodes, objects })
    }

    fn schedule<Outputs>(
        self,
        graph: &Graph<'_>,
        select: impl FnOnce(&Bus<'_>) -> Result<Outputs, CompileError>,
    ) -> Result<Schedule<Outputs>, CompileError> {
        let Self { nodes, mut objects } = self;
        let ids = objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.alias.clone(), index))
            .collect();

        // Check exported ports even if this parent instance leaves one unused.
        for binding in graph.links.values() {
            let (pin, line) = graph.source(&binding.from, binding.line, |_| {})?;
            resolve_port(&objects, &ids, line, pin, false)?;
        }
        for Wire { line, from, to } in &graph.wires {
            let line = *line;
            let (pin, origin) = graph.source(from, line, |_| {})?;
            let source = resolve_port(&objects, &ids, origin, pin, false)?;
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
            let (pin, line) = graph.source(&binding.from, binding.line, |_| {})?;
            let port = resolve_port(&objects, &ids, line, pin, false)?;
            port.value(&bases, binding.line)
        })?;
        Ok(Schedule {
            nodes,
            operations,
            outputs,
        })
    }
}

// Both interfaces select from the same scheduled buses. Keep stereo routing
// a fixed pair so existing callers never allocate a table of outlet names.
type Bus<'a> = dyn Fn(&subpatch::Binding<'_>) -> Result<ValueId, CompileError> + 'a;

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
    objects: &[Object],
    ids: &BTreeMap<String, usize>,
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
fn schedule(objects: &[Object]) -> Result<(Vec<Operation>, Vec<usize>), CompileError> {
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

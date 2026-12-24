//! Static routing for a source instrument with typed controls.
//!
//! Rust declares the payloads. WGL connects them. Each public inlet starts
//! one synchronous route through unary maps to native receivers. Specialize
//! those routes with [`scheduled_bindings`] for a native renderer or
//! [`rust_bindings`] when the host also needs portable signal bytecode.
//! No type IDs, message queues, or message instructions enter the audio graph.

mod rust;

pub use rust::{Control, rust_bindings, scheduled_bindings};

use crate::{
    CompileError, CompiledSource, NodeSpec, bind_node, ir, source_signals,
    subpatch::{Domain, Graph, Leaf, Pin, qualify},
    syntax,
};
use alloc::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};
use core::any::{TypeId, type_name};

#[derive(Clone, Copy, Debug)]
struct Payload {
    id: TypeId,
    name: &'static str,
}

impl Payload {
    fn of<T: Copy + 'static>() -> Self {
        Self {
            id: TypeId::of::<T>(),
            name: type_name::<T>(),
        }
    }
}

/// A public control or a native message input. Payloads must support fan-out.
#[derive(Clone, Copy, Debug)]
pub struct Inlet {
    name: &'static str,
    payload: Payload,
    receiver: Option<&'static str>,
}

impl Inlet {
    /// Declare the Rust type the host will send to this inlet.
    #[must_use]
    pub fn of<T: Copy + 'static>(name: &'static str) -> Self {
        Self {
            name,
            payload: Payload::of::<T>(),
            receiver: None,
        }
    }

    /// Infer the payload from a receiver's actual Rust signature.
    /// Compilation neither calls the receiver nor stores a function pointer.
    #[must_use]
    pub fn receiver<S, T: Copy + 'static>(name: &'static str, _: fn(&mut S, T)) -> Self {
        Self::of::<T>(name)
    }

    /// Supply the target-side Rust function path for this receiver.
    /// A build script can use `stringify!` on the same path it passed to
    /// [`Self::receiver`]. Dotted WGL port names never become Rust syntax.
    #[must_use]
    pub fn bind(mut self, path: &'static str) -> Self {
        self.receiver = Some(path);
        self
    }
}

#[derive(Debug)]
enum Output {
    Signals(NodeSpec),
    Message(Payload),
}

/// A signal processor with optional control inputs, or a message-only map.
#[derive(Debug)]
pub struct Native {
    inputs: Vec<Inlet>,
    output: Output,
    conversion: Option<&'static str>,
}

impl Native {
    /// Each receiver addresses the same instance as the signal call.
    #[must_use]
    pub fn processor(signals: NodeSpec, inputs: impl Into<Vec<Inlet>>) -> Self {
        Self {
            inputs: inputs.into(),
            output: Output::Signals(signals),
            conversion: None,
        }
    }

    /// Explicit conversion with a single `in` and `out`. Supply a pure
    /// function. One invocation produces one value shared by all consumers.
    #[must_use]
    pub fn map<I: Copy + 'static, O: Copy + 'static>(_: fn(I) -> O) -> Self {
        Self {
            inputs: vec![Inlet::of::<I>("in")],
            output: Output::Message(Payload::of::<O>()),
            conversion: None,
        }
    }

    /// Supply the target-side Rust function path for a [`Self::map`].
    #[must_use]
    pub fn bind_map(mut self, path: &'static str) -> Self {
        self.conversion = Some(path);
        self
    }
}

/// One direct call in a route. Value zero is the incoming message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// Bind `output` to the result of the catalog function applied to `input`.
    Map {
        /// Catalog name of the conversion.
        kind: &'static str,
        /// Previously produced value.
        input: usize,
        /// Fresh value local to this route.
        output: usize,
    },
    /// Call the named receiver on a native signal object.
    Deliver {
        /// Index in signal declaration order, unchanged by scheduling or encoding.
        node: usize,
        /// Receiver name from the Rust catalog.
        inlet: &'static str,
        /// Previously produced value.
        input: usize,
    },
}

/// Synchronous calls for one public inlet, in execution order.
#[derive(Debug, Eq, PartialEq)]
pub struct Route {
    /// Host control name.
    pub inlet: &'static str,
    /// Complete these calls before processing the next event, even at a tie.
    pub steps: Vec<Step>,
}

/// Build-time bindings for one instrument. The [`ir::Source`] schedule and
/// its [`CompiledSource`] encoding share the same receiver indices.
#[derive(Debug, Eq, PartialEq)]
pub struct Instrument<S = CompiledSource> {
    /// Signal program, including all native receiver instances.
    pub signals: S,
    /// One route per public message inlet, in WGL declaration order.
    pub routes: Vec<Route>,
}

impl Instrument<ir::Source> {
    /// Encode the signals for the block interpreter. Routes still address
    /// the original instances and run in cable order.
    #[must_use]
    pub fn into_compiled(self) -> Instrument {
        Instrument {
            signals: self.signals.into_compiled(),
            routes: self.routes,
        }
    }
}

#[derive(Clone, Copy)]
enum Target {
    Map(&'static str, usize),
    Receiver(usize, &'static str),
}

struct Sender {
    line: usize,
    name: String,
    payload: Payload,
    targets: Vec<(Vec<usize>, Target)>,
}

#[derive(Default)]
struct Wiring<'a> {
    senders: Vec<Sender>,
    outputs: BTreeMap<Pin<'a>, usize>,
    inputs: BTreeMap<Pin<'a>, (Payload, Target)>,
    aliases: BTreeMap<String, String>,
    instances: BTreeSet<String>,
}

impl<'a> Wiring<'a> {
    fn sender(&mut self, line: usize, alias: &str, payload: Payload) -> usize {
        let index = self.senders.len();
        self.outputs.insert(Pin::new(alias, "out"), index);
        self.senders.push(Sender {
            line,
            name: alias.into(),
            payload,
            targets: Vec::new(),
        });
        index
    }

    // Resolve IDs in their declaring scope before checking for two drivers
    // of one port. An alias and its instance ID refer to the same receiver.
    fn canonical<'p>(&self, pin: &'p Pin<'a>) -> Cow<'p, Pin<'a>> {
        match self.aliases.get(&pin.alias) {
            Some(alias) => Cow::Owned(Pin::new(alias, pin.port)),
            None => Cow::Borrowed(pin),
        }
    }

    fn register(
        &mut self,
        line: usize,
        alias: &str,
        kind: &'static str,
        options: &[(&str, &str)],
        spec: &Native,
        node: usize,
    ) -> Result<(), CompileError> {
        let binding = bind_node(line, alias, kind, options)?;
        if let Some(id) = binding.instance() {
            if !self.instances.insert(id.into()) {
                return Err(CompileError::new(
                    line,
                    format!("duplicate instance ID '{id}'"),
                ));
            }
            let address = qualify(binding.scoped_alias().0, id);
            self.aliases.insert(address, alias.into());
        }
        let map = match spec.output {
            Output::Signals(_) => None,
            Output::Message(payload) => {
                if options.iter().any(|(key, _)| *key != "instance") {
                    return Err(CompileError::new(
                        line,
                        "a message map takes no constructor options",
                    ));
                }
                Some(self.sender(line, alias, payload))
            }
        };
        for &Inlet { name, payload, .. } in &spec.inputs {
            if !syntax::valid_port(name) {
                return Err(CompileError::new(
                    line,
                    format!("invalid message inlet '{name}' on '{kind}'"),
                ));
            }
            let target = match map {
                Some(index) => Target::Map(kind, index),
                None => Target::Receiver(node, name),
            };
            let pin = Pin::new(alias, name);
            if matches!(spec.output, Output::Signals(signals) if signals.inputs.contains(&name))
                || self.inputs.insert(pin, (payload, target)).is_some()
            {
                return Err(CompileError::new(
                    line,
                    format!("duplicate inlet '{name}' on '{kind}'"),
                ));
            }
        }
        Ok(())
    }

    // Split at native endpoints, after following the same transparent links
    // as the signal compiler. Check even unused exports before dropping them.
    fn split(&mut self, graph: &mut Graph<'a>) -> Result<(), CompileError> {
        let mut driven = BTreeSet::new();
        for wire in core::mem::take(&mut graph.wires) {
            let line = wire.line;
            let mut path = vec![line];
            let from = self.canonical(graph.source(&wire.from, line, |link| path.push(link.line))?);
            let to = self.canonical(&wire.to);
            let source = self.outputs.get(&*from);
            let target = self.inputs.get(&*to);
            let (source, expected, target) = match (source, target) {
                (None, None) => {
                    graph.wires.push(wire);
                    continue;
                }
                (Some(&source), Some(&(payload, target))) => (source, payload, target),
                (None, _) => {
                    return Err(CompileError::new(
                        line,
                        format!(
                            "expected message outlet '{}.{}' for '{}.{}'",
                            from.alias, from.port, to.alias, to.port
                        ),
                    ));
                }
                (_, None) => {
                    return Err(CompileError::new(
                        line,
                        format!(
                            "expected message inlet '{}.{}' for '{}.{}'",
                            to.alias, to.port, from.alias, from.port
                        ),
                    ));
                }
            };
            let sender = &mut self.senders[source];
            if sender.payload.id != expected.id {
                return Err(CompileError::new(
                    line,
                    format!(
                        "'{}.{}' to '{}.{}' expected {}, found {}",
                        from.alias,
                        from.port,
                        to.alias,
                        to.port,
                        expected.name,
                        sender.payload.name
                    ),
                ));
            }
            if !driven.insert(to.into_owned()) {
                return Err(CompileError::new(
                    line,
                    format!(
                        "inlet '{}.{}' already connected",
                        wire.to.alias, wire.to.port
                    ),
                ));
            }
            // Expansion visits a child at its node declaration. Delivery
            // instead follows the cable into the child. Compare the path of
            // statement lines starting at the sender, so the first branch
            // that differs determines order, even through nested patches.
            path.reverse();
            sender.targets.push((path, target));
        }
        for sender in &mut self.senders {
            sender.targets.sort_by(|a, b| a.0.cmp(&b.0));
        }

        let mut transparent = Vec::new();
        for (name, outlet) in &graph.outlets {
            let from = graph.source(&outlet.from, outlet.line, |_| {})?;
            if self.outputs.contains_key(&*self.canonical(from)) {
                return Err(CompileError::new(
                    outlet.line,
                    format!("outlet '{name}' requires a signal"),
                ));
            }
        }
        for (pin, link) in &graph.links {
            let from = graph.source(&link.from, link.line, |_| {})?;
            if self.outputs.contains_key(&*self.canonical(from)) {
                transparent.push(pin.clone());
            }
        }
        for pin in transparent {
            graph.links.remove(&pin);
        }
        for (pin, (_, target)) in &self.inputs {
            if let Target::Map(_, index) = *target
                && !driven.contains(pin)
            {
                return Err(CompileError::new(
                    self.senders[index].line,
                    format!("unconnected message inlet '{}.in'", pin.alias),
                ));
            }
        }
        Ok(())
    }

    // Every map has exactly one driver. Thus the part reachable from the
    // public inlets is a forest. Visit each edge once, in depth-first cable
    // order, without recursion or duplicating a conversion at a branch.
    fn routes(self, roots: &[&'static str]) -> Result<Vec<Route>, CompileError> {
        let mut routes = Vec::new();
        let mut visited = vec![false; self.senders.len()];
        for (root, &inlet) in roots.iter().enumerate() {
            let mut steps = Vec::new();
            let mut next = 0usize;
            let mut stack = vec![(0, self.senders[root].targets.iter())];
            visited[root] = true;
            while let Some((input, targets)) = stack.last_mut() {
                let input = *input;
                match targets.next().map(|&(_, target)| target) {
                    None => {
                        stack.pop();
                    }
                    Some(Target::Receiver(node, inlet)) => {
                        steps.push(Step::Deliver { node, inlet, input });
                    }
                    Some(Target::Map(kind, index)) => {
                        visited[index] = true;
                        next = next.saturating_add(1);
                        steps.push(Step::Map {
                            kind,
                            input,
                            output: next,
                        });
                        stack.push((next, self.senders[index].targets.iter()));
                    }
                }
            }
            routes.push(Route { inlet, steps });
        }
        // With no missing drivers, following any unvisited map's input
        // backwards must eventually revisit a map, even in a detached loop.
        for (sender, reached) in self.senders.iter().zip(visited) {
            if !reached {
                return Err(CompileError::new(
                    sender.line,
                    format!("message cycle feeds '{}'", sender.name),
                ));
            }
            if sender.targets.is_empty() {
                return Err(CompileError::new(
                    sender.line,
                    format!("unused message outlet '{}.out'", sender.name),
                ));
            }
        }
        Ok(routes)
    }
}

/// Compile a named source with typed control routes and portable signal bytecode.
///
/// # Errors
/// Returns the same errors as [`schedule`].
pub fn compile(
    source: &str,
    name: &str,
    controls: &[Inlet],
    catalog: &[(&'static str, Native)],
) -> Result<Instrument, CompileError> {
    schedule(source, name, controls, catalog).map(Instrument::into_compiled)
}

/// Schedule a named source with Rust-typed public controls and signal outlets.
///
/// Each public `inlet` must match a Rust declaration by name. A cable can
/// cross transparent subpatch boundaries. Conversions require an explicit
/// [`Native::map`]. Signals and messages share a port namespace per direction.
///
/// # Errors
/// Rejects missing or ambiguous bindings, incompatible payloads, multiple
/// drivers, cycles, unused message sources, and invalid signal schedules.
pub fn schedule(
    source: &str,
    name: &str,
    controls: &[Inlet],
    catalog: &[(&'static str, Native)],
) -> Result<Instrument<ir::Source>, CompileError> {
    let mut graph = Graph::expand(
        source,
        Domain::Source {
            name,
            messages: true,
        },
    )?;
    let mut wiring = Wiring::default();
    let mut public = BTreeMap::new();
    for &control in controls {
        if public.insert(control.name, control).is_some() {
            return Err(CompileError::new(
                graph.last_line,
                format!("duplicate control '{}'", control.name),
            ));
        }
    }
    let mut roots = Vec::new();
    for &(line, name) in &graph.inlets {
        let control = public
            .remove(name)
            .ok_or_else(|| CompileError::new(line, format!("unknown control '{name}'")))?;
        roots.push(control.name);
        wiring.sender(line, name, control.payload);
    }
    if let Some((missing, _)) = public.first_key_value() {
        return Err(CompileError::new(
            graph.last_line,
            format!("missing inlet '{missing}'"),
        ));
    }

    // Remove message-only objects before assigning signal IDs. Keep the
    // remaining declarations in their original order, including built-ins.
    let mut kinds = BTreeMap::new();
    for (kind, spec) in catalog {
        if kinds.insert(*kind, spec).is_some() {
            return Err(CompileError::new(
                graph.last_line,
                format!("duplicate node type '{kind}'"),
            ));
        }
    }
    let mut node = 0usize;
    for (line, alias, leaf) in core::mem::take(&mut graph.leaves) {
        if let Leaf::Native(kind, ref options) = leaf {
            let (&key, spec) = kinds
                .get_key_value(kind)
                .ok_or_else(|| CompileError::new(line, format!("unknown node type '{kind}'")))?;
            wiring.register(line, &alias, key, options, spec, node)?;
            if let Output::Message(_) = spec.output {
                continue;
            }
            node = node.saturating_add(1);
        }
        graph.leaves.push((line, alias, leaf));
    }
    wiring.split(&mut graph)?;
    let routes = wiring.routes(&roots)?;
    let signals = source_signals(&graph, |kind| match kinds.get(kind)?.output {
        Output::Signals(spec) => Some(spec),
        Output::Message(_) => None,
    })?;
    Ok(Instrument { signals, routes })
}

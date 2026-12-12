use crate::v2::valid_path;
use alloc::{string::String, vec::Vec};
use core::{fmt, num::NonZeroU32};
use std::io;
use wavegraph_core::{InstrumentId, Op, bytecode::VERSION};

/// Kind of one ordered process port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortKind {
    /// An audio signal bus.
    Signal,
    /// Discrete, frame-timed messages.
    Message,
}

/// A local port in process order, including non-signal ports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Port {
    /// Whether this port carries audio or messages.
    pub kind: PortKind,
    /// Public port name such as `kick` or `audio.left`, if published.
    pub name: Option<String>,
}

impl From<PortKind> for Port {
    fn from(kind: PortKind) -> Self {
        Self { kind, name: None }
    }
}

/// A native process in a captured graph, including its current MIDI binding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    /// Object-table index in this snapshot's bytecode.
    pub id: u8,
    /// Assignment generation within this running engine session.
    pub generation: u32,
    /// Unique alias including its patch scope, such as `rack.acid`.
    pub alias: String,
    /// Type name supplied by the running endpoint.
    pub kind: String,
    /// Stable project identity when explicitly bound. Never inferred from an alias.
    pub instance: Option<InstrumentId<String>>,
    /// One-based musical track number when assigned, independent of MIDI routing.
    pub track: Option<NonZeroU32>,
    /// Shared parameter definition within this session and revision, if advertised.
    pub definition: Option<u16>,
    /// Current MIDI input binding, if any.
    pub midi_channel: Option<crate::Channel>,
    /// Local inlets in order, including message ports.
    pub inlets: Vec<Port>,
    /// Local outlets in order, including message ports.
    pub outlets: Vec<Port>,
}

impl Node {
    /// Enclosing patch path and local alias. A top-level node has empty scope.
    #[must_use]
    pub fn scoped_alias(&self) -> (&str, &str) {
        self.alias.rsplit_once('.').unwrap_or(("", &self.alias))
    }
}

/// Which side of a processor a port belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    /// Receives data.
    Inlet,
    /// Produces data.
    Outlet,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Inlet => "in",
            Self::Outlet => "out",
        })
    }
}

/// A built-in operation executed directly by the signal interpreter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    /// Scale a signal by the given level in units of 1/128.
    Gain(u8),
    /// Sum two signals with saturation.
    Mix,
}

/// One end of a signal connection in a particular graph snapshot.
///
/// Use the typed fields for lookup. Display labels favor the instrument ID
/// and published port name, falling back to aliases and local port numbers.
/// Brackets mark a scoped alias such as `[rack.acid].out` in diagnostic
/// output. This distinguishes it from the public WGL port `rack.acid.out`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endpoint<'a> {
    /// A local port of a native process.
    Native {
        /// Process in the captured graph.
        node: &'a Node,
        /// Inlet or outlet.
        direction: Direction,
        /// Zero-based index in the full list, including message ports.
        index: usize,
    },
    /// Port of a built-in signal instruction, which has no native node ID.
    Operation {
        /// Zero-based instruction ordinal in this snapshot's program.
        instruction: usize,
        /// Type and operands of the operation.
        operation: Operation,
        /// Inlet or outlet.
        direction: Direction,
        /// Zero-based local port number.
        index: usize,
    },
    /// Zero-based physical output index.
    Output(usize),
}

impl<'a> Endpoint<'a> {
    /// The native process, if this endpoint refers to one.
    #[must_use]
    pub fn node(&self) -> Option<&'a Node> {
        match *self {
            Self::Native { node, .. } => Some(node),
            _ => None,
        }
    }

    /// The local port, if this endpoint refers to a valid native port.
    #[must_use]
    pub fn port(&self) -> Option<&'a Port> {
        match *self {
            Self::Native {
                node,
                direction,
                index,
            } => match direction {
                Direction::Inlet => node.inlets.get(index),
                Direction::Outlet => node.outlets.get(index),
            },
            _ => None,
        }
    }
}

impl fmt::Display for Endpoint<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Native {
                node,
                direction,
                index,
            } => {
                if let Some(id) = &node.instance {
                    write!(f, "{id}.")?;
                } else if node.alias.contains('.') {
                    write!(f, "[{}].", node.alias)?;
                } else {
                    write!(f, "{}.", node.alias)?;
                }
                if let Some(name) = self.port().and_then(|port| port.name.as_deref()) {
                    f.write_str(name)
                } else {
                    write!(f, "{direction}{index}")
                }
            }
            Self::Operation {
                instruction,
                operation,
                direction,
                index,
            } => {
                match operation {
                    Operation::Gain(level) => write!(f, "@gain{instruction}({level}/128)")?,
                    Operation::Mix => write!(f, "@mix{instruction}")?,
                }
                write!(f, ".{direction}{index}")
            }
            Self::Output(index) => write!(f, "output{index}"),
        }
    }
}

/// One audio connection, reconstructed from the actual signal bytecode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Connection<'a> {
    /// Native outlet or built-in signal producer.
    pub source: Endpoint<'a>,
    /// Native inlet, built-in operation, or physical output.
    pub destination: Endpoint<'a>,
}

impl fmt::Display for Connection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} -> {}", self.source, self.destination)
    }
}

/// Coherent graph description returned by a running endpoint.
///
/// Object IDs and generations are meaningful within an engine session; aliases
/// are snapshot labels. A reconnect requires a new snapshot. Internal DSP inside
/// a native process is opaque. `connections` describes signal routing; MIDI
/// bindings are reported on the nodes, and arbitrary message cords are not yet
/// represented by this protocol version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Graph {
    /// Target connection epoch, not a globally unique or persistent boot ID.
    pub session: u32,
    /// Applied topology revision within this engine session.
    pub revision: u32,
    /// First frame of the accepted audio block that introduced this revision.
    pub first_frame: u64,
    /// Native process descriptions.
    pub nodes: Vec<Node>,
    /// Exact active signal program, including its bytecode version.
    pub program: Vec<u8>,
    /// Active signal buses bound to physical outputs, in output order.
    pub outputs: Vec<u8>,
}

impl Graph {
    /// Find a node by its exact, case-sensitive alias.
    #[must_use]
    pub fn node(&self, alias: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.alias == alias)
    }

    /// Look up an explicitly bound instrument independently of its alias and MIDI channel.
    #[must_use]
    pub fn by_instance(&self, id: InstrumentId<&str>) -> Option<&Node> {
        self.nodes.iter().find(|node| {
            node.instance
                .as_ref()
                .is_some_and(|bound| bound.kind == id.kind && bound.number() == id.number())
        })
    }

    /// Resolve a canonical ID or exact scoped alias. An unbound ID never falls
    /// back to an alias, and an underscore in an alias retains its literal meaning.
    #[must_use]
    pub fn resolve(&self, target: &str) -> Option<&Node> {
        match InstrumentId::parse(target) {
            Some(id) => self.by_instance(id),
            None if valid_path(target) => self.node(target),
            None => None,
        }
    }

    /// Reconstruct signal connections from the program and node port layouts.
    ///
    /// Message ports retain their local indices even though bytecode signal
    /// operands omit them. Built-in gain/mix operations have `@gainN`/`@mixN`
    /// labels; `N` is their instruction ordinal, independent of native IDs.
    ///
    /// # Errors
    /// Rejects unknown versions, duplicate identities or calls, missing nodes,
    /// invalid port layouts, forward bus references and invalid output bindings.
    pub fn connections(&self) -> io::Result<Vec<Connection<'_>>> {
        self.validate_nodes()?;
        let Some((&VERSION, mut code)) = self.program.split_first() else {
            return Err(invalid("unsupported or missing signal bytecode version"));
        };
        let mut buses = Vec::new();
        let mut edges = Vec::new();
        let mut called = [false; 256];
        let mut instruction = 0usize;
        while !code.is_empty() {
            let (op, rest) = Op::decode(code).map_err(|_| invalid("invalid signal bytecode"))?;
            code = rest;
            let port = |operation, direction, index| Endpoint::Operation {
                instruction,
                operation,
                direction,
                index,
            };
            match op {
                Op::Call {
                    object,
                    inputs,
                    outputs,
                } => {
                    if core::mem::replace(&mut called[usize::from(object)], true) {
                        return Err(invalid("process appears twice in the signal program"));
                    }
                    let node = self
                        .nodes
                        .iter()
                        .find(|node| node.id == object)
                        .ok_or_else(|| invalid("signal program references an unknown process"))?;
                    let inlets = signals(&node.inlets);
                    let outlets = signals(&node.outlets);
                    if inlets.clone().count() != inputs.len()
                        || outlets.clone().count() != usize::from(outputs)
                    {
                        return Err(invalid("signal program does not match process ports"));
                    }
                    for (index, bus) in inlets.zip(inputs) {
                        edges.push(Connection {
                            source: source(&buses, *bus)?,
                            destination: Endpoint::Native {
                                node,
                                direction: Direction::Inlet,
                                index,
                            },
                        });
                    }
                    for index in outlets {
                        buses.push(Endpoint::Native {
                            node,
                            direction: Direction::Outlet,
                            index,
                        });
                    }
                }
                Op::Gain { input, level } => {
                    edges.push(Connection {
                        source: source(&buses, input)?,
                        destination: port(Operation::Gain(level), Direction::Inlet, 0),
                    });
                    buses.push(port(Operation::Gain(level), Direction::Outlet, 0));
                }
                Op::Mix { left, right } => {
                    for (index, bus) in [left, right].into_iter().enumerate() {
                        edges.push(Connection {
                            source: source(&buses, bus)?,
                            destination: port(Operation::Mix, Direction::Inlet, index),
                        });
                    }
                    buses.push(port(Operation::Mix, Direction::Outlet, 0));
                }
            }
            if buses.len() > 256 {
                return Err(invalid("signal program exceeds 256 buses"));
            }
            instruction = instruction.saturating_add(1);
        }
        for (index, bus) in self.outputs.iter().enumerate() {
            edges.push(Connection {
                source: source(&buses, *bus)?,
                destination: Endpoint::Output(index),
            });
        }
        Ok(edges)
    }

    fn validate_nodes(&self) -> io::Result<()> {
        for (i, node) in self.nodes.iter().enumerate() {
            if !valid_path(&node.alias)
                || node
                    .instance
                    .as_ref()
                    .is_some_and(|id| id.kind != node.kind || !InstrumentId::valid_kind(&id.kind))
            {
                return Err(invalid("invalid graph alias or instance kind"));
            }
            if self.nodes[..i].iter().any(|other| {
                other.id == node.id
                    || other.alias == node.alias
                    || node.instance.is_some() && other.instance == node.instance
                    || node.track.is_some() && other.track == node.track
            }) {
                return Err(invalid("duplicate node ID, alias, instance, or track"));
            }
            for ports in [&node.inlets, &node.outlets] {
                for (index, port) in ports.iter().enumerate() {
                    if let Some(name) = &port.name
                        && (!valid_path(name) || ports[..index].iter().any(|p| p.name == port.name))
                    {
                        return Err(invalid("invalid or duplicate port name"));
                    }
                }
            }
        }
        Ok(())
    }
}

fn signals(ports: &[Port]) -> impl Iterator<Item = usize> + Clone {
    ports
        .iter()
        .enumerate()
        .filter_map(|(i, port)| (port.kind == PortKind::Signal).then_some(i))
}

fn source<'a>(buses: &[Endpoint<'a>], bus: u8) -> io::Result<Endpoint<'a>> {
    buses
        .get(usize::from(bus))
        .copied()
        .ok_or_else(|| invalid("signal references an unavailable bus"))
}

pub(crate) fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

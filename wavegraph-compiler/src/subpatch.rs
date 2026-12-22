//! Expand named patch instances before assigning native objects and signal buses.

use crate::{
    CompileError,
    syntax::{self, Endpoint, Statement},
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec::Vec,
};

type Line<'a> = (usize, Statement<'a>);
type Definitions<'a> = BTreeMap<&'a str, Vec<Line<'a>>>;

// Bound expansion even for a tree of patches containing only virtual ports.
const MAX_INSTANCES: usize = 4096;

struct Instance<'d, 'a> {
    name: &'a str,
    scope: String,
    lines: core::slice::Iter<'d, Line<'a>>,
    names: BTreeSet<&'a str>,
    exports: BTreeSet<&'a str>,
}

impl<'d, 'a> Instance<'d, 'a> {
    fn new(name: &'a str, scope: String, lines: &'d [Line<'a>]) -> Self {
        Self {
            name,
            scope,
            lines: lines.iter(),
            names: BTreeSet::new(),
            exports: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Pin<'a> {
    pub alias: String,
    pub port: &'a str,
}

pub(super) fn qualify(scope: &str, alias: &str) -> String {
    if scope.is_empty() {
        alias.into()
    } else {
        format!("{scope}.{alias}")
    }
}

impl<'a> Pin<'a> {
    pub(super) fn new(alias: &str, port: &'a str) -> Self {
        Self {
            alias: alias.into(),
            port,
        }
    }

    fn scoped(scope: &str, endpoint: Endpoint<'a>) -> Self {
        Self {
            alias: qualify(scope, endpoint.target),
            port: endpoint.port,
        }
    }
}

pub(super) enum Leaf<'a> {
    Native(&'a str, Vec<(&'a str, &'a str)>),
    Gain(u8),
    Mix,
}

pub(super) struct Wire<'a> {
    pub line: usize,
    pub from: Pin<'a>,
    pub to: Pin<'a>,
}

/// A public outlet or the source driving a child's inlet.
pub(super) struct Binding<'a> {
    pub line: usize,
    pub from: Pin<'a>,
    pub keys: Option<Vec<u8>>,
}

#[derive(Default)]
pub(super) struct Graph<'a> {
    pub leaves: Vec<(usize, String, Leaf<'a>)>,
    pub wires: Vec<Wire<'a>>,
    pub stereo: [Option<Binding<'a>>; 2],
    pub inlets: Vec<(usize, &'a str)>,
    pub outlets: Vec<(&'a str, Binding<'a>)>,
    pub last_line: usize,
    // An inlet is addressed from the parent as instance.port. Inside the child
    // it is a source named port.out. Neither spelling reserves an audio bus.
    inputs: BTreeMap<Pin<'a>, (usize, Pin<'a>)>,
    pub links: BTreeMap<Pin<'a>, Binding<'a>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Domain<'a> {
    Signal,
    Source { name: &'a str, messages: bool },
    Notes,
}

impl<'a> Graph<'a> {
    pub fn expand(source: &'a str, domain: Domain<'_>) -> Result<Self, CompileError> {
        let mut root = Vec::new();
        let mut definitions = Definitions::new();
        let mut current = None;
        let mut last_line = 1;
        for (index, text) in source.lines().enumerate() {
            let line = index.saturating_add(1);
            last_line = line;
            match syntax::parse_line(text, line)? {
                None => (),
                Some(Statement::Patch(name)) => {
                    if current.is_some() {
                        return Err(CompileError::new(line, "define patches at file scope"));
                    }
                    if definitions.insert(name, Vec::new()).is_some() {
                        return Err(CompileError::new(line, format!("duplicate patch '{name}'")));
                    }
                    current = Some(name);
                }
                Some(Statement::End) => {
                    if current.take().is_none() {
                        return Err(CompileError::new(line, "end outside patch definition"));
                    }
                }
                Some(stmt) => {
                    let body = current
                        .and_then(|n| definitions.get_mut(n))
                        .unwrap_or(&mut root);
                    body.push((line, stmt));
                }
            }
        }
        if let Some(name) = current {
            return Err(CompileError::new(
                last_line,
                format!("missing end for patch '{name}'"),
            ));
        }
        let mut graph = Self {
            last_line,
            ..Self::default()
        };
        // A source instrument exports named signals directly. Start at its
        // definition, without inventing a stereo parent or copying its buses.
        let body = match domain {
            Domain::Source { name, .. } => definitions.get(name).ok_or_else(|| {
                CompileError::new(last_line, format!("unknown source patch '{name}'"))
            })?,
            _ => &root,
        };
        graph.instantiate(body, &definitions, domain)?;
        let mut wires = Vec::new();
        for wire in core::mem::take(&mut graph.wires) {
            if let Some((_, internal)) = graph.inputs.get(&wire.to) {
                let binding = Binding {
                    line: wire.line,
                    from: wire.from,
                    keys: None,
                };
                if graph.links.insert(internal.clone(), binding).is_some() {
                    return Err(CompileError::new(
                        wire.line,
                        format!(
                            "inlet '{}.{}' already connected",
                            wire.to.alias, wire.to.port
                        ),
                    ));
                }
            } else {
                wires.push(wire);
            }
        }
        for (port, (line, internal)) in &graph.inputs {
            if !graph.links.contains_key(internal) {
                return Err(CompileError::new(
                    *line,
                    format!("unconnected inlet '{}.{}'", port.alias, port.port),
                ));
            }
        }
        graph.wires = wires;
        Ok(graph)
    }

    fn instantiate(
        &mut self,
        lines: &[Line<'a>],
        definitions: &Definitions<'a>,
        domain: Domain<'_>,
    ) -> Result<(), CompileError> {
        let mut stack = alloc::vec![Instance::new("", String::new(), lines)];
        let mut active = BTreeSet::new();
        let mut remaining = MAX_INSTANCES;
        while let Some(frame) = stack.last_mut() {
            let Some((line, stmt)) = frame.lines.next() else {
                active.remove(frame.name);
                stack.pop();
                continue;
            };
            let scope = frame.scope.as_str();
            let line = *line;
            let alias = match stmt {
                Statement::Node { alias, .. }
                | Statement::Gain { alias, .. }
                | Statement::Mix { alias, .. }
                | Statement::Inlet(alias) => Some(*alias),
                _ => None,
            };
            if let Some(name) = alias
                && !frame.names.insert(name)
            {
                return Err(CompileError::new(
                    line,
                    format!("duplicate object '{}'", qualify(scope, name)),
                ));
            }
            match *stmt {
                Statement::Node {
                    alias,
                    kind,
                    ref options,
                } => {
                    let path = qualify(scope, alias);
                    if let Some(body) = definitions.get(kind) {
                        if !options.is_empty() {
                            return Err(CompileError::new(
                                line,
                                format!("patch '{kind}' takes no constructor options"),
                            ));
                        }
                        if !active.insert(kind) {
                            return Err(CompileError::new(
                                line,
                                format!("recursive patch '{kind}' at '{path}'"),
                            ));
                        }
                        remaining = remaining.checked_sub(1).ok_or_else(|| {
                            CompileError::new(line, "patch exceeds 4096 subpatch instances")
                        })?;
                        stack.push(Instance::new(kind, path, body));
                    } else {
                        self.leaves
                            .push((line, path, Leaf::Native(kind, options.clone())));
                    }
                }
                Statement::Gain { alias, from, level } => {
                    let path = qualify(scope, alias);
                    self.wires.push(Wire {
                        line,
                        from: Pin::scoped(scope, from),
                        to: Pin::new(&path, "in"),
                    });
                    self.leaves.push((line, path, Leaf::Gain(level)));
                }
                Statement::Mix { alias, left, right } => {
                    let path = qualify(scope, alias);
                    for (from, port) in [(left, "left"), (right, "right")] {
                        self.wires.push(Wire {
                            line,
                            from: Pin::scoped(scope, from),
                            to: Pin::new(&path, port),
                        });
                    }
                    self.leaves.push((line, path, Leaf::Mix));
                }
                Statement::Connect { from, to } => self.wires.push(Wire {
                    line,
                    from: Pin::scoped(scope, from),
                    to: Pin::scoped(scope, to),
                }),
                Statement::Inlet(name) => {
                    if scope.is_empty() {
                        if !matches!(
                            domain,
                            Domain::Notes | Domain::Source { messages: true, .. }
                        ) {
                            return Err(CompileError::new(
                                line,
                                "a signal inlet needs an enclosing patch instance",
                            ));
                        }
                        self.inlets.push((line, name));
                    } else {
                        self.inputs.insert(
                            Pin::new(scope, name),
                            (line, Pin::new(&qualify(scope, name), "out")),
                        );
                    }
                }
                Statement::Outlet {
                    name,
                    from,
                    ref keys,
                } => {
                    if !frame.exports.insert(name) {
                        return Err(CompileError::new(
                            line,
                            format!("duplicate outlet '{name}'"),
                        ));
                    }
                    if keys.is_some() && domain != Domain::Notes {
                        return Err(CompileError::new(
                            line,
                            "a key filter requires a MIDI note stream",
                        ));
                    }
                    if let Some(keys) = keys {
                        for (i, key) in keys.iter().enumerate() {
                            if keys[..i].contains(key) {
                                return Err(CompileError::new(
                                    line,
                                    format!("duplicate MIDI key {key} on outlet '{name}'"),
                                ));
                            }
                        }
                    }
                    let binding = Binding {
                        line,
                        from: Pin::scoped(scope, from),
                        keys: keys.clone(),
                    };
                    if scope.is_empty() {
                        if domain == Domain::Signal {
                            return Err(CompileError::new(
                                line,
                                "bind a physical output with 'output left' or 'output right'",
                            ));
                        }
                        self.outlets.push((name, binding));
                    } else {
                        self.links.insert(Pin::new(scope, name), binding);
                    }
                }
                Statement::Output { side, from } => {
                    if !scope.is_empty() || domain != Domain::Signal {
                        return Err(CompileError::new(
                            line,
                            "physical outputs belong to the top-level signal patch",
                        ));
                    }
                    let binding = Binding {
                        line,
                        from: Pin::scoped(scope, from),
                        keys: None,
                    };
                    if self.stereo[usize::from(side == "right")]
                        .replace(binding)
                        .is_some()
                    {
                        return Err(CompileError::new(line, format!("duplicate {side} output")));
                    }
                }
                Statement::Patch(_) | Statement::End => {
                    unreachable!("definition boundaries were consumed")
                }
            }
        }
        Ok(())
    }

    /// Follow transparent boundaries back to a leaf, visiting bindings from
    /// consumer to producer. Count hops so a cycle made entirely of forwarded
    /// ports also fails, before scheduling.
    pub fn source<'g>(
        &'g self,
        mut pin: &'g Pin<'a>,
        line: usize,
        mut visit: impl FnMut(&Binding<'a>),
    ) -> Result<&'g Pin<'a>, CompileError> {
        let mut remaining = self.links.len();
        while let Some(link) = self.links.get(pin) {
            remaining = remaining.checked_sub(1).ok_or_else(|| {
                CompileError::new(line, format!("cycle at '{}.{}'", pin.alias, pin.port))
            })?;
            visit(link);
            pin = &link.from;
        }
        Ok(pin)
    }
}

//! Discovery and parameter commands. Resolve a target once per command so a
//! reassignment during an edit or watch cannot redirect it to a different voice.

use super::{Controller, Graph, Node, Session, Transport, commands, label, resolve};
use core::time::Duration;
use std::{
    io::{self, Write},
    time::Instant,
};
use wavegraph_core::{InstrumentId, parameter::ParameterOwner};
use wavegraph_remote::{
    Observation, Parameter,
    v2::{self, READ, Target, WATCH, WRITE},
};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(50);

impl<T: Transport> Session<T> {
    pub(super) fn hello(&mut self, output: &mut impl Write) -> io::Result<()> {
        let flags = self.read(wavegraph_remote::Client::hello)?;
        writeln!(
            output,
            "Remote v{}  graph describe explain {}",
            v2::VERSION,
            operations(flags)
        )
    }

    // Resolve once per command. Retrying the description must keep the
    // captured assignment, even if the host reuses the slot in the meantime.
    fn resolve_controls(&mut self, name: &str) -> io::Result<(Target, Vec<Parameter>)> {
        let graph = self.graph()?;
        self.parameters(&graph, resolve(&graph, name)?)
    }

    pub(super) fn parameters(
        &mut self,
        graph: &Graph,
        node: &Node,
    ) -> io::Result<(Target, Vec<Parameter>)> {
        if node.definition.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{} has no advertised control definition",
                    label(&node.alias)
                ),
            ));
        }
        let target = graph.target(node)?;
        let parameters = self.read(|client, timeout| client.describe(target, timeout))?;
        Ok((target, parameters))
    }

    pub(super) fn controls(&mut self, target: &str, output: &mut impl Write) -> io::Result<()> {
        let (_, parameters) = self.resolve_controls(target)?;
        Self::print_controls(&parameters, output)
    }

    pub(super) fn print_controls(
        parameters: &[Parameter],
        output: &mut impl Write,
    ) -> io::Result<()> {
        writeln!(
            output,
            "  KEY             DOMAIN           UNIT      MIDI      OPERATIONS    LABEL"
        )?;
        for p in parameters {
            let controllers = p
                .ccs
                .iter()
                .map(|cc| format!("CC{cc}"))
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                output,
                "  {:<15} {:<16} {:<9} {:<9} {:<13} {}",
                label(&p.key),
                domain(p),
                label(&p.unit),
                controllers,
                operations(p.operations),
                label(&p.label)
            )?;
        }
        Ok(())
    }

    pub(super) fn explain(
        &mut self,
        target: &str,
        cc: Controller,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let (target, parameters) = self.resolve_controls(target)?;
        let mapping =
            self.read(|client, timeout| client.explain(target, cc.controller, cc.value, timeout))?;
        writeln!(output, "CC{}  {}", cc.controller, cc.value)?;
        if mapping.is_empty() {
            writeln!(output, "  No advertised parameter mappings.")?;
        }
        for (id, value) in mapping {
            let p = parameters.iter().find(|p| p.id == id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "unknown mapped parameter")
            })?;
            writeln!(output, "  {:<16} {}", label(&p.key), native(p, value))?;
        }
        Ok(())
    }

    fn parameter(
        &mut self,
        address: &commands::Parameter,
        flags: u8,
    ) -> io::Result<(Target, Parameter)> {
        let (target, parameters) = self.resolve_controls(&address.target)?;
        let p = parameters
            .into_iter()
            .find(|p| p.key == address.key)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "unknown parameter {}. Use controls {} to list keys.",
                        label(&address.key),
                        label(&address.target)
                    ),
                )
            })?;
        if p.operations & flags != flags {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("{} does not support {}", label(&p.key), operations(flags)),
            ));
        }
        Ok((target, p))
    }

    pub(super) fn get(
        &mut self,
        address: commands::Parameter,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let (target, p) = self.parameter(&address, READ)?;
        let value = self.read(|client, timeout| client.get(target, p.id, timeout))?;
        print_observation(output, &p, &value)
    }

    pub(super) fn set(
        &mut self,
        address: commands::Parameter,
        value: &str,
        output: &mut impl Write,
    ) -> io::Result<()> {
        if InstrumentId::parse(&address.target).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "set requires an explicit instrument ID, for example tb303.1",
            ));
        }
        let (target, p) = self.parameter(&address, WRITE)?;
        let value = p
            .choices
            .iter()
            .zip(0u8..)
            .find_map(|(choice, i)| (choice == value).then_some(f32::from(i)))
            .or_else(|| value.parse().ok())
            .filter(|v| p.accepts(*v))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} expects {}", label(&p.key), domain(&p)),
                )
            })?;
        self.client.set(target, p.id, value, self.timeout)?;
        writeln!(
            output,
            "Queued {} {} {}",
            address.target,
            label(&p.key),
            native(&p, value)
        )
    }

    pub(super) fn watch(
        &mut self,
        address: commands::Parameter,
        count: Option<u32>,
        mut interval: Option<Duration>,
        preview: bool,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let (target, p) = self.parameter(&address, READ | WATCH)?;
        // Negotiate before printing the snapshot so progress always refers
        // to the next control read. A snapshot alone needs no negotiation.
        if count != Some(1) && interval.is_none() {
            let flags = self
                .read(wavegraph_remote::Client::hello)
                .map_err(|e| io::Error::new(e.kind(), format!("watch hello: {e}")))?;
            if flags & v2::WAIT == 0 {
                interval = Some(SAMPLE_INTERVAL);
            }
        }
        let mut subscription =
            self.read(|client, timeout| client.subscribe(target, p.id, timeout))?;
        print_observation(output, &p, &subscription.current)?;
        if count == Some(1) {
            return Ok(());
        }
        // Preserve the REPL's roughly five-second preview even at rest.
        let start = Instant::now();
        // Only the terminal REPL shows progress. Pipes still receive the
        // initial state and changes only, including for a finite watch.
        let mut poll = 1u64;
        while count.is_none_or(|limit| poll < u64::from(limit))
            && (!preview || start.elapsed() < Duration::from_secs(5))
        {
            if self.interactive {
                write!(output, "\rWatching for changes  {poll}")?;
                if let Some(limit) = count {
                    write!(output, "/{limit}")?;
                }
                write!(output, " polls")?;
                output.flush()?;
            }
            if let Some(delay) = interval {
                std::thread::sleep(delay);
            }
            // A lost Wait leaves the observation intact. Spend the existing
            // FM-1 retry on a short Watch for that same binding and frame.
            let mut attempted_wait = false;
            let result = self.read(|client, timeout| {
                if interval.is_some() {
                    client.poll(&mut subscription, timeout)
                } else if attempted_wait {
                    let next = client.poll(&mut subscription, timeout).map_err(|e| {
                        io::Error::new(e.kind(), format!("Wait timed out, Watch retry failed: {e}"))
                    })?;
                    interval = Some(SAMPLE_INTERVAL);
                    Ok(next)
                } else {
                    attempted_wait = true;
                    client.wait_for_change(&mut subscription, timeout)
                }
            });
            let recovered = attempted_wait && interval.is_some();
            if self.interactive && (recovered || !matches!(result, Ok(None))) {
                write!(output, "\r\x1b[K")?;
            }
            if recovered {
                output.flush()?;
                eprintln!("wr: Wait timed out, using 50 ms polling for this watch");
            }
            if let Some(next) = result? {
                print_observation(output, &p, &next)?;
            }
            poll = poll.saturating_add(1);
        }
        if self.interactive {
            writeln!(
                output,
                "\r\x1b[K{poll} polls complete  frame {}",
                subscription.current.frame
            )?;
        }
        Ok(())
    }
}

fn operations(flags: u8) -> String {
    [
        (READ, "get"),
        (WRITE, "set"),
        (WATCH, "watch"),
        (v2::WAIT, "wait"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| (flags & flag != 0).then_some(name))
    .collect::<Vec<_>>()
    .join(" ")
}

fn domain(p: &Parameter) -> String {
    if p.choices.is_empty() {
        let kind = if p.integer { "integer" } else { "float" };
        format!("{kind} {}..={}", p.min, p.max)
    } else {
        label(&p.choices.join(","))
    }
}

fn native(p: &Parameter, value: f32) -> String {
    if let Some((choice, _)) = p
        .choices
        .iter()
        .zip(0u8..)
        .find(|(_, i)| f32::from(*i) == value)
    {
        label(choice)
    } else if p.unit.is_empty() {
        value.to_string()
    } else {
        format!("{value} {}", label(&p.unit))
    }
}

fn print_observation(
    output: &mut impl Write,
    p: &Parameter,
    value: &Observation,
) -> io::Result<()> {
    let owner = match value.state.owner {
        ParameterOwner::Program => "program",
        ParameterOwner::Clip => "clip",
        ParameterOwner::Manual => "manual",
    };
    writeln!(
        output,
        "{}  {}  {}  base {}  frame {}",
        label(&p.key),
        native(p, value.state.effective),
        owner,
        native(p, value.state.base),
        value.frame
    )?;
    output.flush()
}

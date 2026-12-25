//! Specialize the Tr909 signal schedule for frame and span rendering.
//!
//! Each dry outlet gives a native process its public trigger and fader.
//! The parallel return is stateless, so it can run in the source's sample
//! loop. Neither the return nor the dry tap needs another audio buffer.

use wavegraph_compiler::{
    CompileError, Module, NodeSpec,
    ir::{Kind, Source},
};

#[cfg(test)]
pub fn compile(source: &str) -> Result<Source, CompileError> {
    schedule(&Module::parse(source)?)
}

pub fn schedule(module: &Module<'_>) -> Result<Source, CompileError> {
    module.source("Tr909", |kind| {
        let inputs: &[_] = match kind {
            "BassDrum" | "SnareDrum" | "HandClap" | "OneShot" => &[],
            "Drive" => &["in"],
            _ => return None,
        };
        Some(NodeSpec {
            inputs,
            outputs: &["out"],
        })
    })
}

pub fn bind(graph: &Source) -> Result<String, String> {
    // Each drum and the parallel return export a single value. Look up the
    // dry voice by that value even when Drive is declared before its source.
    let outlet = |bus: usize| {
        let mut names = graph.outputs().iter().filter(|(_, id)| id.index() == bus);
        match (names.next(), names.next()) {
            (Some((name, _)), None) => Ok(name.as_str()),
            (None, _) => Err("unexported signal"),
            _ => Err("each outlet needs its own signal"),
        }
    };
    let mut drums = String::new();
    let mut cymbals = String::new();
    let mut drive = None;
    for op in graph.operations() {
        let Kind::Call(object) = op.kind else {
            return Err(format!(
                "line {}: the 909 needs native voices before its wide mix",
                op.line
            ));
        };
        let node = &graph.nodes()[object.index()];
        let error = |why: &str| format!("line {}: '{}': {why}", node.line, node.alias);
        let name = outlet(op.outputs.start).map_err(error)?;
        let kind = node.kind.as_str();
        if kind != "OneShot" && !node.options.is_empty() {
            return Err(error("unexpected constructor option"));
        }

        // The panel tunes the kick in Hz. The other two modeled lanes
        // need only a decay control. Each hat must remain a stoppable player.
        match (name, kind) {
            ("Kick", "BassDrum") | ("Snare" | "Clap", "SnareDrum" | "HandClap") => {
                let field = name.to_ascii_lowercase();
                drums.push_str(&format!("    {name} => {field}: {kind},\n"));
            }
            ("ClosedHat" | "OpenHat" | "Ride", "OneShot") => {
                // A clip selects a host-supplied cursor by value. Two players
                // borrowing the same PCM still advance and choke independently.
                let field = match name {
                    "ClosedHat" => "closed_hat",
                    "OpenHat" => "open_hat",
                    _ => "ride",
                };
                let [(key, clip)] = node.options.as_slice() else {
                    return Err(error("OneShot requires one clip option"));
                };
                let index = match (key.as_str(), clip.as_str()) {
                    ("clip", "closed_hat") => 0,
                    ("clip", "open_hat") => 1,
                    ("clip", "ride") => 2,
                    _ => return Err(error("expected clip=closed_hat, open_hat, or ride")),
                };
                cymbals.push_str(&format!("    {name} => {field}: {index},\n"));
            }
            ("Parallel", "Drive") => {
                drive = Some(outlet(op.inputs[0].index()).map_err(error)?);
            }
            _ => return Err(error(&format!("cannot bind {kind} to '{name}'"))),
        }
    }
    if graph.outputs().len() != 7 {
        return Err("expected six dry voices and one parallel return".into());
    }
    let drive = drive.ok_or("missing parallel return")?;
    Ok(format!(
        "wire_kit! {{\n  drums {{\n{drums}  }}\n  cymbals {{\n{cymbals}  }}\n  drive {drive}\n}}\n"
    ))
}

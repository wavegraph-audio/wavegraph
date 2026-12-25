//! Specialize the WGL schedule for the two renderers used by the kit.
//!
//! The ordinary graph executor writes each outlet to a bus. Here three
//! voices read the same two buses for one frame, so both taps can stay in
//! registers. The other drums can run a span at a time on the FM-1.

use wavegraph_compiler::{
    CompileError, Module, NodeSpec,
    ir::{Kind, Source},
};

#[cfg(test)]
pub fn compile(source: &str) -> Result<Source, CompileError> {
    schedule(&Module::parse(source)?)
}

pub fn schedule(module: &Module<'_>) -> Result<Source, CompileError> {
    module.source("Tr808", |kind| {
        let inputs: &[_] = match kind {
            "Metal" => {
                return Some(NodeSpec {
                    inputs: &[],
                    outputs: &["hats", "pair"],
                });
            }
            "BassDrum" | "SnareDrum" | "HandClap" => &[],
            "ClosedHat" | "OpenHat" | "Cowbell" => &["in"],
            _ => return None,
        };
        Some(NodeSpec {
            inputs,
            outputs: &["out"],
        })
    })
}

// Only native drum calls fit this specialization. Binary WGL mix instructions
// would saturate intermediate sums and change the sound of a loud chord.
pub fn bind(graph: &Source) -> Result<String, String> {
    let mut direct = String::new();
    let mut shared = String::new();
    let mut bank = None;
    for op in graph.operations() {
        let Kind::Call(object) = op.kind else {
            return Err(format!(
                "line {}: the 808 needs dry voices before its single clipping stage",
                op.line
            ));
        };
        let node = &graph.nodes()[object.index()];
        let error = |why: &str| format!("line {}: '{}': {why}", node.line, node.alias);
        if !node.options.is_empty() {
            return Err(error("unexpected constructor option"));
        }

        // Both Metal taps are internal. Keep their scheduled range so each
        // downstream voice can select the tap connected to its input.
        if node.kind == "Metal" {
            if bank.replace(&op.outputs).is_some() {
                return Err(error("use one shared Metal bank"));
            }
            continue;
        }

        let mut outlets = graph
            .outputs()
            .iter()
            .filter(|(_, id)| op.outputs.contains(&id.index()));
        let Some((voice, _)) = outlets.next() else {
            return Err(error("unexported drum"));
        };
        if outlets.next().is_some() {
            return Err(error("each drum needs its own dry outlet"));
        }

        // The public outlet owns the MIDI and control address. The node
        // supplies the implementation, independently of its local alias.
        let field = match voice.as_str() {
            "ClosedHat" => "closed".to_owned(),
            "OpenHat" => "open".to_owned(),
            _ => voice.to_ascii_lowercase(),
        };
        let drum = match node.kind.as_str() {
            "ClosedHat" => "HiHat(false)",
            "OpenHat" => "HiHat(true)",
            kind => kind,
        };
        let binding = format!("{voice} => {field}: {drum}");
        match op.inputs.as_slice() {
            [] => direct.push_str(&format!("    {binding},\n")),
            [input] => {
                let tap = match bank.and_then(|taps| input.index().checked_sub(taps.start)) {
                    Some(0) => "hats",
                    Some(1) => "pair",
                    _ => return Err(error("expected a Metal outlet")),
                };
                shared.push_str(&format!("    {binding} <- {tap},\n"));
            }
            _ => return Err(error("unexpected number of inputs")),
        }
    }
    let Some(taps) = bank else {
        return Err("missing Metal bank".into());
    };
    if graph
        .outputs()
        .iter()
        .any(|(_, id)| taps.contains(&id.index()))
    {
        return Err("a raw Metal tap cannot be a dry drum outlet".into());
    }
    Ok(format!(
        "wire_kit! {{\n  direct {{\n{direct}  }}\n  metal(hats, pair) {{\n{shared}  }}\n}}\n"
    ))
}

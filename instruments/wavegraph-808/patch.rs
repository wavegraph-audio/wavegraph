//! Specialize the WGL schedule for the two renderers used by the kit.
//!
//! The ordinary graph executor writes each outlet to a bus. Here three
//! voices read the same two buses for one frame, so both taps can stay in
//! registers. The other drums can run a span at a time on the FM-1.

use wavegraph_compiler::{CompileError, CompiledSource, NodeSpec, compile_source};
use wavegraph_core::bytecode::Op;

pub fn compile(source: &str) -> Result<CompiledSource, CompileError> {
    compile_source(source, "Tr808", |kind| {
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

// The caller supplies the compiler's validated program. Only native drum
// calls fit this specialization. In particular, binary WGL mix instructions
// would saturate intermediate sums and change the sound of a loud chord.
pub fn bind(graph: &CompiledSource) -> Result<String, String> {
    let mut direct = String::new();
    let mut shared = String::new();
    let mut bank = None;
    let mut bus = 0_usize;
    let mut program = &graph.bytecode[1..];
    while !program.is_empty() {
        let (op, rest) = Op::decode(program).map_err(|e| format!("{e:?}"))?;
        program = rest;
        let Op::Call {
            object,
            inputs,
            outputs,
        } = op
        else {
            return Err("the 808 needs dry voices before its single clipping stage".into());
        };
        let node = &graph.nodes[usize::from(object)];
        let error = |why: &str| format!("line {}: '{}': {why}", node.line, node.alias);
        if !node.options.is_empty() {
            return Err(error("unexpected constructor option"));
        }

        // Instructions append their buses in execution order. A declaration
        // can precede its source, so the object index is not a bus number.
        let first = bus;
        bus = bus.saturating_add(usize::from(outputs));
        if node.kind == "Metal" {
            if bank.replace(first).is_some() {
                return Err(error("use one shared Metal bank"));
            }
            continue;
        }

        let mut outlets = graph
            .outputs
            .iter()
            .filter(|(_, id)| usize::from(*id) == first);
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
        match inputs {
            [] => direct.push_str(&format!("    {binding},\n")),
            &[input] => {
                let tap = match bank.and_then(|base| usize::from(input).checked_sub(base)) {
                    Some(0) => "hats",
                    Some(1) => "pair",
                    _ => return Err(error("expected a Metal outlet")),
                };
                shared.push_str(&format!("    {binding} <- {tap},\n"));
            }
            _ => return Err(error("unexpected number of inputs")),
        }
    }
    let Some(base) = bank else {
        return Err("missing Metal bank".into());
    };
    if graph
        .outputs
        .iter()
        .any(|(_, id)| (base..base.saturating_add(2)).contains(&usize::from(*id)))
    {
        return Err("a raw Metal tap cannot be a dry drum outlet".into());
    }
    Ok(format!(
        "wire_kit! {{\n  direct {{\n{direct}  }}\n  metal(hats, pair) {{\n{shared}  }}\n}}\n"
    ))
}

//! The v1 backend. Only the compatibility path for already compiled,
//! caller-editable source patches needs to recover a schedule from bytes.

use super::{Kind, Operation, Schedule, Source};
use crate::{CompiledPatch, CompiledSource};
use alloc::{vec, vec::Vec};
use wavegraph_core::bytecode::{Op, VERSION};

impl Schedule {
    /// Encode the rack as v1 bytecode and retain its stereo bus selection.
    #[must_use]
    pub fn into_compiled(self) -> CompiledPatch {
        CompiledPatch {
            bytecode: encode(&self.operations),
            nodes: self.nodes,
            outputs: self.outputs.map(|id| id.0),
        }
    }
}

impl Source {
    /// Encode the source as v1 bytecode and retain its named outlets.
    #[must_use]
    pub fn into_compiled(self) -> CompiledSource {
        CompiledPatch {
            bytecode: encode(&self.operations),
            nodes: self.nodes,
            outputs: self
                .outputs
                .into_iter()
                .map(|(name, id)| (name, id.0))
                .collect(),
        }
    }
}

fn encode(operations: &[Operation]) -> Vec<u8> {
    // The catalog limits both arities to 255. A CALL needs four header
    // bytes and one byte per input. The other instructions take three bytes.
    // Reuse the two scratch arrays for the entire schedule.
    let mut inputs = [0; u8::MAX as usize];
    let mut encoded = [0; 4 + u8::MAX as usize];
    let mut bytes = vec![VERSION];
    for op in operations {
        // Value IDs are already in append order. The decoder recovers each
        // output range from the preceding counts, so only its length travels.
        let wire = match op.kind {
            Kind::Call(id) => {
                let args = &mut inputs[..op.inputs.len()];
                for (dst, src) in args.iter_mut().zip(&op.inputs) {
                    *dst = src.0;
                }
                Op::Call {
                    object: id.0,
                    inputs: args,
                    outputs: u8::try_from(op.outputs.len()).expect("checked outlet count"),
                }
            }
            Kind::Gain(level) => Op::Gain {
                input: op.inputs[0].0,
                level,
            },
            Kind::Mix => Op::Mix {
                left: op.inputs[0].0,
                right: op.inputs[1].0,
            },
        };
        let len = wire
            .encode(&mut encoded)
            .expect("one bounded v1 instruction");
        bytes.extend_from_slice(&encoded[..len]);
    }
    bytes
}

#[cfg(feature = "build")]
impl Source {
    // A CompiledSource exposes mutable bytes, nodes, and exports. Recheck
    // their relationships before sharing the fusion pass with ir::source.
    // The bytecode has no catalog or source lines for built-ins.
    pub(crate) fn from_compiled(graph: &CompiledSource) -> Result<Self, crate::CompileError> {
        use super::{NodeId, ValueId};
        use crate::CompileError;

        let Some(mut code) = graph.bytecode.strip_prefix(&[VERSION]) else {
            return Err(CompileError::new(0, "invalid signal bytecode version"));
        };
        let mut called = vec![false; graph.nodes.len()];
        let mut operations = Vec::new();
        let mut next = 0;
        while !code.is_empty() {
            let (op, rest) =
                Op::decode(code).map_err(|_| CompileError::new(0, "invalid signal instruction"))?;
            code = rest;

            // A native ID addresses one state slot. Check it before using
            // the node's declaration line, and reject a second state advance.
            let (kind, inputs, count, line) = match op {
                Op::Call {
                    object,
                    inputs,
                    outputs,
                } => {
                    let id = NodeId(object);
                    let Some(node) = graph.nodes.get(id.index()) else {
                        return Err(CompileError::new(0, "unknown signal object"));
                    };
                    if core::mem::replace(&mut called[id.index()], true) {
                        return Err(CompileError::new(node.line, "repeated signal object"));
                    }
                    let inputs = inputs.iter().copied().map(ValueId).collect();
                    (Kind::Call(id), inputs, usize::from(outputs), node.line)
                }
                Op::Gain { input, level } => (Kind::Gain(level), vec![ValueId(input)], 1, 0),
                Op::Mix { left, right } => (Kind::Mix, vec![ValueId(left), ValueId(right)], 1, 0),
            };

            // Reconstruct precisely the same prefix of available values as
            // the scheduler. A missing producer is an error even at the end.
            let operation = Operation::new(kind, inputs, next, count, line)?;
            next = operation.outputs.end;
            operations.push(operation);
        }

        // Every state slot must run, and every exported value must exist.
        if called.contains(&false) {
            return Err(CompileError::new(0, "incomplete signal schedule"));
        }
        let mut outputs = Vec::with_capacity(graph.outputs.len());
        for (name, value) in &graph.outputs {
            if usize::from(*value) >= next {
                return Err(CompileError::new(0, "signal outlet has no producer"));
            }
            outputs.push((name.clone(), ValueId(*value)));
        }
        Ok(Self {
            nodes: graph.nodes.clone(),
            operations,
            outputs,
        })
    }
}

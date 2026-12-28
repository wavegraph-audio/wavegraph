//! Play a compiled text patch through the existing DSP interpreter.
use wavegraph_compiler::{NodeSpec, compile};
use wavegraph_dsp::{Port, Process, ProcessContext, bytecode::Program, dsp::Software};

struct StereoInput;

impl Process for StereoInput {
    fn inlets(&self) -> &[Port] {
        &[]
    }

    fn outlets(&self) -> &[Port] {
        &[Port::Signal; 2]
    }

    fn process(&mut self, cx: &mut ProcessContext<'_, '_>) {
        cx.outputs[0].copy_from_slice(&[0.75, 0.5, -0.25, -0.75]);
        cx.outputs[1].copy_from_slice(&[-0.25, 0.5, 0.75, -0.75]);
    }
}

#[test]
fn compiler_output_binds_and_renders_stereo_samples() {
    let source = include_str!("fixtures/stereo.wg");
    let compiled = compile(source, |kind| {
        (kind == "stereo").then_some(NodeSpec {
            inputs: &[],
            outputs: &["left", "right"],
        })
    })
    .expect("compile stereo patch");

    let program = Program::<4>::decode(&compiled.bytecode).expect("decode compiled program");
    let mut input = StereoInput;
    let mut objects = [&mut input];
    let mut patch = program.bind_nodes(&mut objects).expect("bind input node");
    let mut buses = vec![[0.0; 4]; program.buses()];
    patch
        .render(&mut Software, &mut buses, &[], |_, event| Err(event))
        .expect("render compiled patch");

    let [left, right] = compiled.outputs.map(usize::from);
    assert_eq!(buses[left], [0.25, 0.5, 0.25, -0.75]);
    assert_eq!(buses[right], [-0.25, 0.5, 0.75, -0.75]);
}

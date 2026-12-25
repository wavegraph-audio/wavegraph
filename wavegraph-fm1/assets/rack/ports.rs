//! Native signal ports shared by the FM-1 rack build and its reference tests.

use wavegraph_compiler::NodeSpec;

pub(super) fn signal_ports(kind: &str) -> Option<NodeSpec> {
    Some(match kind {
        "channel" => NodeSpec {
            inputs: &[],
            outputs: &["out", "aux"],
        },
        "inserts" => NodeSpec {
            inputs: &["ch1", "aux1", "ch2", "aux2", "ch3", "aux3", "ch4", "aux4"],
            outputs: &["strip1", "strip2", "strip3", "strip4", "side", "scope"],
        },
        "mixer" => NodeSpec {
            inputs: &["ch1", "ch2", "ch3", "ch4"],
            outputs: &["dry", "reverbSend", "delaySend"],
        },
        "reverb" | "delay" => NodeSpec {
            inputs: &["in"],
            outputs: &["out"],
        },
        "master" => NodeSpec {
            inputs: &[
                "dry", "reverb", "delay", "acid1", "acid2", "acid3", "acid4", "side",
            ],
            outputs: &["left", "right"],
        },
        _ => return None,
    })
}

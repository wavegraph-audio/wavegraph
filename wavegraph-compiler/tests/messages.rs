//! Cross the same transparent boundaries with messages and signals.
#![cfg(feature = "build")]

use wavegraph_compiler::{
    CompileError, NodeSpec, bind_message,
    build::messages::{
        Inlet, Instrument, Native, Step, compile, rust_bindings, scheduled_bindings,
    },
    compile_source,
    ir::Kind,
};

const VOICE: NodeSpec = NodeSpec {
    inputs: &[],
    outputs: &["out"],
};

#[test]
fn rust_routes_share_one_conversion_and_address_the_right_instances() {
    fn widen(value: u8) -> u16 {
        value.into()
    }
    fn tune(state: &mut u16, hz: u16) {
        *state = hz;
    }

    // The patch uses Rust keywords and a dotted port. Only the host knows
    // the Rust names. Cable order deliberately reverses declaration order.
    let source = "patch Pair
        inlet type
        node first voice
        node cast match
        node second voice
        connect type.out cast.in
        connect cast.out second.filter.hz
        connect cast.out first.filter.hz
        mix sum first.out second.out
        outlet audio sum.out
    end";
    let controls = [bind_message!(control type: u8)];
    let voice = Native::processor(VOICE, [bind_message!(receiver "filter.hz" => tune)]);
    let catalog = [("voice", voice), ("match", bind_message!(map widen))];
    let bind =
        |targets: &[&str]| rust_bindings(source, "Pair", &controls, &catalog, "Pair", targets);
    let (_, rust) = bind(&["&mut synth.a", "&mut synth.b"]).expect("two state slots");
    assert!(rust.contains("fn route_type(synth: &mut Pair, v0: u8)"));
    assert_eq!(rust.matches("widen(").count(), 1);
    assert!(
        rust.contains(
            "let v1 = widen(v0);\n    tune(&mut synth.b, v1);\n    tune(&mut synth.a, v1);"
        )
    );
    let error = bind(&["synth"]).expect_err("missing state slot");
    assert!(error.message.contains("expected 2 Rust targets"));
}

#[test]
fn changing_signal_order_preserves_receiver_indices_and_cable_order() {
    fn set(state: &mut u8, value: u8) {
        *state = value;
    }

    // Declare the filter and send it the control first. The oscillator
    // must still render first because its signal feeds the filter.
    let source = "patch Lead
        inlet amount
        node tone Filter
        node osc Osc
        connect amount.out tone.depth
        connect amount.out osc.depth
        connect osc.out tone.audio
        outlet audio tone.out
    end";
    let controls = [bind_message!(control amount: u8)];
    let depth = bind_message!(receiver "depth" => set);
    let filter = NodeSpec {
        inputs: &["audio"],
        outputs: &["out"],
    };
    let catalog = [
        ("Filter", Native::processor(filter, [depth])),
        ("Osc", Native::processor(VOICE, [depth])),
    ];
    let targets = ["&mut synth.tone", "&mut synth.osc"];
    let (patch, rust) = scheduled_bindings(source, "Lead", &controls, &catalog, "Lead", &targets)
        .expect("native signal schedule");
    assert!(matches!(patch.signals.operations()[0].kind, Kind::Call(id) if id.index() == 1));
    assert!(rust.contains("set(&mut synth.tone, v0);\n    set(&mut synth.osc, v0);"));

    let encoded = rust_bindings(source, "Lead", &controls, &catalog, "Lead", &targets)
        .expect("portable signal program");
    assert_eq!(encoded, (patch.into_compiled(), rust));
}

#[test]
fn an_unbound_map_or_receiver_never_turns_into_a_rust_path() {
    let source = "patch One
        inlet value
        node m convert
        node v voice
        connect value.out m.in
        connect m.out v.key
        outlet audio v.out
    end";
    let controls = [bind_message!(control value: u8)];
    let error = |map| {
        let voice = Native::processor(VOICE, [Inlet::of::<u8>("key")]);
        rust_bindings(
            source,
            "One",
            &controls,
            &[("convert", map), ("voice", voice)],
            "Voice",
            &["synth"],
        )
        .expect_err("missing function path")
    };
    let map = error(Native::map(core::convert::identity::<u8>));
    assert_eq!(map.line, 3);
    assert!(map.message.contains("map 'convert' at 'm'"));
    let missing = error(bind_message!(map core::convert::identity::<u8>));
    assert_eq!(missing.line, 4);
    assert!(missing.message.contains("voice.key"));
    assert!(missing.message.contains("at 'v'"));
}

fn instrument(source: &str) -> Result<Instrument, CompileError> {
    type Velocity = u8;
    let catalog = [
        (
            "voice",
            Native::processor(
                VOICE,
                [Inlet::of::<Velocity>("level"), Inlet::of::<u16>("tone.hz")],
            ),
        ),
        ("wide", Native::map(<u16 as From<u8>>::from)),
        ("narrow", Native::map(|n: u16| n.to_le_bytes()[0])),
        ("pass", Native::map(core::convert::identity::<u8>)),
    ];
    compile(source, "Duo", &[Inlet::of::<u8>("velocity")], &catalog)
}

#[test]
fn nested_maps_share_values_and_follow_expanded_cable_order() {
    let source = "
        patch Scale
            inlet level
            node convert wide
            connect level.out convert.in
            outlet value convert.out
        end
        patch Duo
            inlet velocity
            node scale Scale
            connect velocity.out scale.level
            connect scale.value voice.2.tone.hz
            connect scale.value limit.in
            connect limit.out low.level
            connect velocity.out high.level

            node low voice
            node limit narrow
            node high voice instance=voice.2
            mix sum low.out high.out
            outlet audio sum.out
        end";
    let patch = instrument(source).expect("forward reference through a subpatch");
    let aliases = instrument(&source.replace("voice.2.tone.hz", "high.tone.hz")).expect("alias");
    assert_eq!(patch, aliases);
    let plain = compile_source(
        "patch Duo
            node low voice
            node high voice instance=voice.2
            mix sum low.out high.out
            outlet audio sum.out
        end",
        "Duo",
        |_| Some(VOICE),
    )
    .expect("ordinary signal graph");
    assert_eq!(patch.signals.bytecode, plain.bytecode);
    assert_eq!(patch.signals.outputs, plain.outputs);
    assert_eq!(patch.signals.nodes[1].instance(), Some("voice.2"));
    assert_eq!(
        patch.routes[0].steps,
        [
            Step::Map {
                kind: "wide",
                input: 0,
                output: 1
            },
            Step::Deliver {
                node: 1,
                inlet: "tone.hz",
                input: 1
            },
            Step::Map {
                kind: "narrow",
                input: 1,
                output: 2
            },
            Step::Deliver {
                node: 0,
                inlet: "level",
                input: 2
            },
            Step::Deliver {
                node: 1,
                inlet: "level",
                input: 0
            },
        ]
    );
}

#[test]
fn equal_names_in_different_rust_modules_are_distinct() {
    mod first {
        #[derive(Clone, Copy)]
        pub struct Hz;
    }
    mod second {
        #[derive(Clone, Copy)]
        pub struct Hz;
    }
    let error = compile(
        "patch P\ninlet freq\nnode v voice\nconnect freq.out v.hz\noutlet out v.out\nend",
        "P",
        &[Inlet::of::<first::Hz>("freq")],
        &[(
            "voice",
            Native::processor(VOICE, [Inlet::of::<second::Hz>("hz")]),
        )],
    )
    .expect_err("two nominal types");
    assert_eq!(error.line, 4);
    assert!(error.message.contains("first::Hz"));
    assert!(error.message.contains("second::Hz"));
}

#[test]
fn bad_connections_report_the_offending_line() {
    for (line, reason) in [
        ("connect velocity.out voice.1.level", "already connected"),
        ("connect velocity.out v.tone.hz", "expected u16, found u8"),
        ("connect velocity.out v.missing", "message inlet"),
        ("connect voice.2.out v.tone.hz", "message outlet"),
        ("connect v.out v.tone.hz", "message outlet"),
        ("gain level velocity.out 32", "message inlet"),
        ("outlet control velocity.out", "requires a signal"),
        ("inlet other", "unknown control"),
        ("node a pass", "unconnected message inlet"),
        ("node a pass amount=1", "constructor options"),
        ("node a voice instance=voice.1", "duplicate instance"),
    ] {
        let program = format!(
            "patch Duo
            inlet velocity
            node v voice instance=voice.1
            connect velocity.out v.level
            {line}
            outlet out v.out
        end"
        );
        let error = instrument(&program).expect_err(line);
        assert_eq!(error.line, 5, "{error}");
        assert!(error.message.contains(reason), "{line} produced {error}");
    }
}

#[test]
fn detached_cycles_and_dead_ends_fail_even_with_a_valid_route() {
    for (extra, reason) in [
        (
            "node a pass\nnode b pass\nconnect a.out b.in\nconnect b.out a.in",
            "message cycle",
        ),
        (
            "node a pass\nconnect velocity.out a.in",
            "unused message outlet",
        ),
    ] {
        let source = format!(
            "patch Duo
            inlet velocity
            node v voice
            connect velocity.out v.level
            {extra}
            outlet out v.out
        end"
        );
        let error = instrument(&source).expect_err("dead control");
        assert_eq!(error.line, 5);
        assert!(error.message.contains(reason), "{error}");
    }
}

#[test]
fn one_namespace_per_direction_and_one_rust_binding_per_control() {
    let source = "patch Duo\ninlet velocity\nnode v voice\nconnect velocity.out v.level\noutlet out v.out\nend";
    let level = Inlet::of::<u8>("level");
    let velocity = Inlet::of::<u8>("velocity");
    let check = |ports: &[Inlet], signals, inputs: &[Inlet]| {
        compile(
            source,
            "Duo",
            ports,
            &[("voice", Native::processor(signals, inputs))],
        )
        .expect_err("invalid interface")
        .message
    };
    let collision = NodeSpec {
        inputs: &["level"],
        ..VOICE
    };
    assert!(check(&[velocity], collision, &[level]).contains("duplicate inlet"));
    assert!(check(&[velocity], VOICE, &[level, level]).contains("duplicate inlet"));
    assert!(
        check(&[velocity], VOICE, &[Inlet::of::<u8>("1.ctrl")]).contains("invalid message inlet")
    );
    assert!(check(&[velocity, velocity], VOICE, &[level]).contains("duplicate control"));
    assert!(check(&[velocity, level], VOICE, &[level]).contains("missing inlet"));
}

#[test]
fn a_child_receives_at_its_cable_position_even_when_declared_first() {
    let source = "
        patch Layer
            inlet level
            node inside voice
            connect level.out inside.level
            outlet audio inside.out
        end
        patch Duo
            inlet velocity
            node child Layer
            node outside voice
            connect velocity.out outside.level
            connect velocity.out child.level
            mix sum outside.out child.audio
            outlet audio sum.out
        end";
    let patch = instrument(source).expect("two voices");
    let deliver = |node| Step::Deliver {
        node,
        inlet: "level",
        input: 0,
    };
    assert_eq!(patch.routes[0].steps, [deliver(1), deliver(0)]);
    let escaped = source.replace("child.level", "child.inside.level");
    assert!(instrument(&escaped).is_err());
}

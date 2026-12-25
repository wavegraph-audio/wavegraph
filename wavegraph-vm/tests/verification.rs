//! Wire limits are independent of an application's inline table sizes.

use wavegraph_vm::{DecodeError, Error, Program, Resources, VERSION, verify};

#[test]
fn inspection_and_loading_agree_on_sparse_state_and_repeated_taps() {
    let code = [
        VERSION, 1, 255, 0, 2, // two signals from the last addressable object
        3, 1, 1, // fan out into both inputs of a mix
        1, 31, 3, 0, 2, 0, 2, // a sink reads three signals, one twice
    ];
    let taps = [2, 0, 2];
    let expected = Resources {
        objects: 256,
        calls: 2,
        operations: 3,
        values: 3,
        taps: 3,
        max_inputs: 3,
        max_outputs: 2,
    };
    let plan = Program::<3, 3>::load(&code, &taps).expect("fits exactly");
    assert_eq!(verify(&code, &taps), Ok(expected));
    assert_eq!(plan.resources(), expected);
    assert_eq!(plan.taps(), taps);
    assert_eq!(plan.buses(), 3);
    assert_eq!(expected.signal_bytes::<f32>(128), Some(1536));
    assert_eq!(expected.signal_bytes::<f32>(usize::MAX), None);
    assert_eq!(expected.signal_bytes::<f32>(0), Some(0));

    // The wire format accepts this graph even if a smaller host cannot.
    assert_eq!(
        Program::<2, 3>::load(&code, &taps).expect_err("invalid program"),
        Error::Capacity
    );
    assert_eq!(
        Program::<3, 2>::load(&code, &taps).expect_err("invalid program"),
        Error::Capacity
    );
}

#[test]
fn object_identity_covers_all_eight_words_even_without_signal_outputs() {
    let mut code = vec![VERSION];
    for id in 0..=u8::MAX {
        code.extend([1, id, 0, 0]);
    }
    let report = verify(&code, &[]).expect("256 distinct sinks");
    assert_eq!(
        (report.calls, report.operations, report.values),
        (256, 256, 0)
    );
    assert_eq!(report.signal_bytes::<i32>(usize::MAX), Some(0));

    // Every possible repeated call must fail, including both edges of
    // each 32-bit word in the verifier's set of active objects.
    let prefix = code.len();
    for id in 0..=u8::MAX {
        code.extend([1, id, 0, 0]);
        assert_eq!(verify(&code, &[]), Err(Error::Object));
        code.truncate(prefix);
    }
}

#[test]
fn the_last_address_is_255_but_the_final_prefix_can_have_256_values() {
    let mut code = vec![VERSION, 1, 0, 0, 255];
    assert_eq!(verify(&code, &[254, 255]), Err(Error::Bus));
    code.extend([2, 254, 64]);
    {
        let program = Program::<2, 255>::load(&code, &[255]).expect("last bus");
        assert_eq!(program.buses(), 256);
        assert_eq!(program.resources().max_outputs, 255);
    }
    assert_eq!(
        Program::<2, 254>::decode(&code).expect_err("invalid program"),
        Error::Capacity
    );
    code.extend([3, 255, 0]);
    assert_eq!(verify(&code, &[]), Err(Error::Capacity));
}

#[test]
fn no_partial_program_can_escape_a_failed_load() {
    // Each pair differs from a valid prefix by a malformed instruction,
    // a missing producer, a second call, or an invalid external tap.
    let cases: &[(&[u8], &[u8], Error)] = &[
        (&[], &[], Error::Version),
        (&[2], &[], Error::Version),
        (
            &[1, 4],
            &[],
            Error::Instruction(DecodeError::UnknownOpcode(4)),
        ),
        (
            &[1, 1, 0, 1, 2],
            &[],
            Error::Instruction(DecodeError::Truncated),
        ),
        (&[1, 1, 0, 0, 1, 1, 0, 0, 0], &[], Error::Object),
        (&[1, 1, 0, 1, 2, 0], &[], Error::Bus),
        (&[1, 2, 0, 64], &[], Error::Bus),
        (&[1, 1, 0, 0, 1, 3, 0, 1], &[], Error::Bus),
        (&[1], &[0], Error::Bus),
        (&[1, 1, 0, 0, 1], &[0, 1], Error::Bus),
    ];
    for &(code, taps, expected) in cases {
        assert_eq!(verify(code, taps), Err(expected));
        assert_eq!(
            Program::<2>::load(code, taps).expect_err("invalid program"),
            expected
        );
    }
    assert_eq!(
        Program::<0, 0>::decode(&[1]).expect("empty").resources(),
        Resources::default()
    );
}

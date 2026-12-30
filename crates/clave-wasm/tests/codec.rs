use clave::{MAX_BYTES, MAX_DEPTH, MAX_NODES, Value, decode_reply, encode};

// r[verify wasm.call]
#[test]
fn replies_preserve_plain_data_and_reject_malformed_envelopes() {
    let value = Value::Map(vec![(
        Value::List(vec![Value::Symbol("κ".into()), Value::Blob(*b"abcdefgh")]),
        Value::List(vec![Value::Number(-0.0), Value::String("☃".into())]),
    )]);
    let mut reply = vec![0];
    reply.extend(encode(&value).unwrap());
    assert_eq!(decode_reply(&reply).unwrap(), value);
    reply.push(0);
    assert!(decode_reply(&reply).is_err());
    assert_eq!(
        decode_reply(b"\x01unknown seed").unwrap_err(),
        "unknown seed"
    );
    for bytes in [
        &[][..],
        &[9][..],
        &[0, 0][..],
        &[0, 3, 255, 255, 255, 255, 15][..],
        &[1, 255][..],
    ] {
        assert!(decode_reply(bytes).is_err());
    }
}

// r[verify wasm.call]
#[test]
fn enforce_byte_depth_and_total_node_budgets() {
    let mut deep = Value::List(vec![]);
    for _ in 0..MAX_DEPTH {
        deep = Value::List(vec![deep]);
    }
    assert!(encode(&deep).is_ok());
    let mut bytes = vec![0, 3, 1];
    bytes.extend(encode(&deep).unwrap());
    assert!(decode_reply(&bytes).is_err());
    assert!(encode(&Value::List(vec![deep])).is_err());
    let excess = Value::List(vec![Value::List(vec![]); MAX_NODES]);
    assert!(encode(&excess).is_err());
    assert!(encode(&Value::String("x".repeat(MAX_BYTES))).is_err());
}

// r[verify wasm.call]
#[test]
fn v1_bytes_are_architecture_independent_and_preserve_number_bits() {
    let value = Value::Map(vec![(
        Value::Symbol("x".into()),
        Value::List(vec![
            Value::Number(-0.0),
            Value::String("é".into()),
            Value::Blob(*b"01234567"),
        ]),
    )]);
    let expected = [
        &[4, 1, 1, 1, b'x', 3, 3, 0][..],
        &(-0.0_f64).to_le_bytes(),
        &[2, 2, 0xc3, 0xa9, 5],
        b"01234567",
    ]
    .concat();
    assert_eq!(encode(&value).unwrap(), expected);
    let long = encode(&Value::String("x".repeat(128))).unwrap();
    assert_eq!(&long[..3], &[2, 0x80, 0x01]);

    let nan_bits = 0x7ff8_0000_0000_000c_u64;
    let reply = [&[0, 0][..], &nan_bits.to_le_bytes()].concat();
    let Value::Number(nan) = decode_reply(&reply).unwrap() else {
        panic!("expected number")
    };
    assert_eq!(nan.to_bits(), nan_bits);
    assert!(encode(&Value::Symbol("\0slot".into())).is_err());
    assert!(decode_reply(&[0, 1, 1, 0]).is_err());
}

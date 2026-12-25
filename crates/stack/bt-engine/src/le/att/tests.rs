use super::*;

const T0: Time = Time::ZERO;
const H: u16 = 0x40;

fn att() -> Att {
    let mut a = Att::default();
    a.on_link_up(H);
    a
}

/// The next PDU sent
fn sent(a: &mut Att) -> Vec<u8> {
    match a.next_output() {
        Some(Output::Frame { handle: H, frame }) => {
            assert_eq!(frame[2..4], [4, 0]);
            frame[4..].to_vec()
        }
        other => panic!("{other:?}"),
    }
}

fn done(a: &mut Att, id: u32) -> Result<Answer, u8> {
    match a.next_output() {
        Some(Output::Done { id: of, result }) if of == id => result,
        other => panic!("{other:?}"),
    }
}

/// Begins an operation on a link whose MTU is settled
fn begun(mtu: u16, operation: Operation) -> Att {
    let mut a = att();
    a.start(T0, H, 1, operation);
    assert_eq!(sent(&mut a), [0x02, 0x05, 0x02]);
    a.on_pdu(T0, H, &att::mtu_response(mtu));
    a
}

fn error(request: u8, code: u8) -> Vec<u8> {
    att::error_response(request, 1, code)
}

/// A server with these attributes: handle, type, value
fn serve(db: &[(u16, u16, Vec<u8>)], request: &[u8]) -> Vec<u8> {
    let word = |i: usize| u16::from_le_bytes([request[i], request[i + 1]]);
    let end_of = |start: u16| {
        let next = db.iter().find(|a| a.0 > start && (a.1 == 0x2800 || a.1 == 0x2801));
        next.map_or(db.last().unwrap().0, |a| a.0 - 1)
    };
    match request[0] {
        0x02 => att::mtu_response(64),
        0x0A => match db.iter().find(|a| a.0 == word(1)) {
            Some(a) => [&[0x0B][..], &a.2].concat(),
            None => error(0x0A, 1),
        },
        op @ (0x08 | 0x10) => {
            let hits: Vec<_> = db.iter().filter(|a| (word(1)..=word(3)).contains(&a.0) && a.1 == word(5)).collect();
            let Some(first) = hits.first() else { return error(op, 0x0A) };
            // Values of one length, as many as fit in 64 bytes
            let head = if op == 0x10 { 4 } else { 2 };
            let len = first.2.len() + head;
            let mut answer = vec![op + 1, len as u8];
            for a in hits.iter().take_while(|a| a.2.len() == first.2.len()).take(62 / len) {
                answer.extend(a.0.to_le_bytes());
                if op == 0x10 {
                    answer.extend(end_of(a.0).to_le_bytes());
                }
                answer.extend(&a.2);
            }
            answer
        }
        _ => error(request[0], 6),
    }
}

fn run(a: &mut Att, answer: impl Fn(&[u8]) -> Vec<u8>) -> Result<Answer, u8> {
    for _ in 0..5000 {
        match a.next_output() {
            Some(Output::Frame { frame, .. }) => a.on_pdu(T0, H, &answer(&frame[4..])),
            Some(Output::Done { result, .. }) => return result,
            other => panic!("{other:?}"),
        }
    }
    panic!("no end");
}

#[test]
fn discovery_finds_services_included_ones_and_characteristics() {
    let long: Vec<u8> = (0..16).collect();
    let characteristic =
        |properties: u8, value: u16, uuid: &[u8]| [&[properties][..], &value.to_le_bytes(), uuid].concat();
    let db = [
        (1, 0x2800, vec![0x53, 0x18]),
        // Includes a set and a service with a long UUID
        (2, 0x2802, vec![20, 0, 23, 0, 0x46, 0x18]),
        (3, 0x2802, vec![30, 0, 30, 0]),
        (10, 0x2800, vec![0x4E, 0x18]),
        (11, 0x2803, characteristic(0x12, 12, &[0xC4, 0x2B])),
        (12, 0x2BC4, vec![]),
        (13, 0x2902, vec![0, 0]),
        (14, 0x2803, characteristic(0x18, 15, &[0xC6, 0x2B])),
        (15, 0x2BC6, vec![]),
        (16, 0x2902, vec![0, 0]),
        (20, 0x2801, vec![0x46, 0x18]),
        (21, 0x2803, characteristic(0x02, 22, &[0x84, 0x2B])),
        (22, 0x2B84, vec![]),
        (30, 0x2801, long.clone()),
        (40, 0x2800, long.clone()),
        (41, 0x2803, characteristic(0x0C, 42, &long)),
        (42, 0, vec![]),
    ];
    let mut a = att();
    a.start(T0, H, 1, Operation::Discover);
    let Ok(Answer::Services(s)) = run(&mut a, |p| serve(&db, p)) else { panic!() };
    let short = Uuid::from_short;
    let long = Uuid::parse(&long).unwrap();
    let seen: Vec<_> = s.iter().map(|s| (s.uuid, s.start, s.end, s.included_by, s.characteristics.len())).collect();
    assert_eq!(
        seen,
        [
            (short(0x1853), 1, 9, None, 0),
            (short(0x184E), 10, 19, None, 2),
            (long, 40, 42, None, 1),
            (short(0x1846), 20, 23, Some(1), 1),
            (long, 30, 30, Some(1), 0),
        ]
    );
    let c = &s[1].characteristics;
    assert_eq!((c[0].uuid, c[0].value, c[0].end, c[0].properties), (short(0x2BC4), 12, 13, 0x12));
    assert_eq!((c[1].declaration, c[1].value, c[1].end), (14, 15, 19));
}

#[test]
fn a_server_that_never_ends_or_goes_backwards_is_left() {
    let mut a = att();
    a.start(T0, H, 1, Operation::Discover);
    let result = run(&mut a, |p| match p[0] {
        0x02 => att::mtu_response(23),
        // Always the same service, always the same characteristic
        0x10 => vec![0x11, 6, 1, 0, 9, 0, 0x4E, 0x18],
        0x08 if p[5] == 3 => vec![0x09, 7, 2, 0, 2, 3, 0, 0xC4, 0x2B],
        _ => error(p[0], 0x0A),
    });
    let Ok(Answer::Services(s)) = result else { panic!() };
    assert_eq!((s.len(), s[0].characteristics.len()), (1, 2));
    // Zero as a handle, a last handle of 0xFFFF
    for groups in [&[0u8, 0, 0, 0, 1, 1][..], &[1, 0, 0xFF, 0xFF, 1, 1], &[9, 0, 1, 0, 1, 1]] {
        let mut a = att();
        a.start(T0, H, 1, Operation::Discover);
        let result = run(&mut a, |p| match p[0] {
            0x02 => att::mtu_response(23),
            0x10 => [&[0x11, 6][..], groups].concat(),
            _ => error(p[0], 0x0A),
        });
        assert!(result.is_ok());
    }
}

#[test]
fn discovery_ends_with_the_servers_error() {
    let mut a = begun(23, Operation::Discover);
    assert_eq!(sent(&mut a), [0x10, 1, 0, 0xFF, 0xFF, 0, 0x28]);
    a.on_pdu(T0, H, &error(0x10, 0x05));
    assert_eq!(done(&mut a, 1), Err(0x05));
}

#[test]
fn a_long_value_is_read_in_parts() {
    let mut a = begun(23, Operation::Read { value: 9 });
    assert_eq!(sent(&mut a), [0x0A, 9, 0]);
    a.on_pdu(T0, H, &[&[0x0B][..], &[1; 22]].concat());
    assert_eq!(sent(&mut a), [0x0C, 9, 0, 22, 0]);
    a.on_pdu(T0, H, &[0x0D, 2]);
    assert_eq!(done(&mut a, 1), Ok(Answer::Value([&[1; 22][..], &[2]].concat())));
    // One that just fits, on a server that says so with an error
    let mut a = begun(23, Operation::Read { value: 9 });
    sent(&mut a);
    a.on_pdu(T0, H, &[&[0x0B][..], &[1; 22]].concat());
    sent(&mut a);
    a.on_pdu(T0, H, &error(0x0C, 0x0B));
    assert_eq!(done(&mut a, 1), Ok(Answer::Value(vec![1; 22])));
    let mut a = begun(23, Operation::Read { value: 9 });
    sent(&mut a);
    a.on_pdu(T0, H, &error(0x0A, 0x05));
    assert_eq!(done(&mut a, 1), Err(0x05));
}

#[test]
fn a_long_value_is_written_in_parts_or_not_at_all() {
    let data: Vec<u8> = (0..30).collect();
    let write = || Operation::Write { value: 9, data: (0..30).collect() };
    let mut a = begun(23, write());
    let first = sent(&mut a);
    assert_eq!((&first[..5], &first[5..]), (&[0x16, 9, 0, 0, 0][..], &data[..18]));
    a.on_pdu(T0, H, &[&[0x17][..], &first[1..]].concat());
    let second = sent(&mut a);
    assert_eq!((&second[..5], &second[5..]), (&[0x16, 9, 0, 18, 0][..], &data[18..]));
    a.on_pdu(T0, H, &[&[0x17][..], &second[1..]].concat());
    assert_eq!(sent(&mut a), [0x18, 1]);
    a.on_pdu(T0, H, &[0x19]);
    assert_eq!(done(&mut a, 1), Ok(Answer::Done));
    // The server repeats something else, or refuses a part
    for (answer, code) in [(vec![0x17, 9, 0, 0, 0, 7], error::UNLIKELY_ERROR), (error(0x16, 0x03), 0x03)] {
        let mut a = begun(23, write());
        sent(&mut a);
        a.on_pdu(T0, H, &answer);
        assert_eq!(sent(&mut a), [0x18, 0]);
        a.on_pdu(T0, H, &[0x19]);
        assert_eq!(done(&mut a, 1), Err(code));
    }
    let mut a = begun(517, Operation::Write { value: 9, data: vec![0; 513] });
    assert!(matches!(sent(&mut a)[0], 0x12));
    let mut a = begun(23, Operation::Write { value: 9, data: vec![0; 513] });
    assert_eq!(done(&mut a, 1), Err(0x0D));
}

#[test]
fn notifications_are_turned_on_at_their_descriptor() {
    let mut a = begun(23, Operation::Subscribe { value: 9, end: 14, indicate: false });
    assert_eq!(sent(&mut a), [0x04, 10, 0, 14, 0]);
    // It is not among the first ones
    a.on_pdu(T0, H, &[0x05, 1, 10, 0, 0x01, 0x29, 11, 0, 0x04, 0x29]);
    assert_eq!(sent(&mut a), [0x04, 12, 0, 14, 0]);
    a.on_pdu(T0, H, &[0x05, 1, 12, 0, 0x02, 0x29]);
    assert_eq!(sent(&mut a), [0x12, 12, 0, 1, 0]);
    a.on_pdu(T0, H, &[0x13]);
    assert_eq!(done(&mut a, 1), Ok(Answer::Done));
    a.on_pdu(T0, H, &[0x1B, 9, 0, 7]);
    a.on_pdu(T0, H, &[0x1D, 9, 0, 8]);
    let value = |v| Some(Output::Value { handle: H, value: 9, data: vec![v] });
    assert_eq!(a.next_output(), value(7));
    assert_eq!(sent(&mut a), [0x1E]);
    assert_eq!(a.next_output(), value(8));
}

#[test]
fn a_characteristic_without_the_descriptor() {
    let mut a = begun(23, Operation::Subscribe { value: 9, end: 9, indicate: true });
    assert_eq!(done(&mut a, 1), Err(0x0A));
    let mut a = begun(23, Operation::Subscribe { value: 0xFFFF, end: 0xFFFF, indicate: true });
    assert_eq!(done(&mut a, 1), Err(0x0A));
    for answer in [&[0x05, 1, 14, 0, 0x01, 0x29][..], &[0x05, 1, 5, 0, 0x01, 0x29], &[0x05, 1, 20, 0, 0x02, 0x29]] {
        let mut a = begun(23, Operation::Subscribe { value: 9, end: 14, indicate: true });
        sent(&mut a);
        a.on_pdu(T0, H, answer);
        assert_eq!(done(&mut a, 1), Err(0x0A));
    }
}

#[test]
fn requests_wait_for_each_other_and_commands_do_not() {
    let mut a = begun(23, Operation::Read { value: 1 });
    a.start(T0, H, 2, Operation::Read { value: 2 });
    a.start(T0, H, 3, Operation::WriteCommand { value: 3, data: vec![5] });
    a.start(T0, H, 4, Operation::WriteCommand { value: 3, data: vec![5; 21] });
    assert_eq!(sent(&mut a), [0x0A, 1, 0]);
    assert_eq!(sent(&mut a), [0x52, 3, 0, 5]);
    assert_eq!(done(&mut a, 3), Ok(Answer::Done));
    assert_eq!(done(&mut a, 4), Err(0x0D));
    // Answers to something else change nothing
    for stray in [&[0x13][..], &[0x01, 0x12, 0, 0, 1], &[0x03, 23, 0], &[0x09, 0]] {
        a.on_pdu(T0, H, stray);
        assert_eq!(a.next_output(), None);
    }
    a.on_pdu(T0, H, &[0x0B, 1]);
    assert_eq!(done(&mut a, 1), Ok(Answer::Value(vec![1])));
    assert_eq!(sent(&mut a), [0x0A, 2, 0]);
    a.on_link_down(H);
    assert_eq!(done(&mut a, 2), Err(LINK_GONE));
    a.start(T0, H, 5, Operation::Discover);
    assert_eq!(done(&mut a, 5), Err(LINK_GONE));
}

#[test]
fn a_silent_server_is_given_up() {
    let mut a = begun(23, Operation::Read { value: 1 });
    a.start(T0, H, 2, Operation::Read { value: 2 });
    sent(&mut a);
    assert_eq!(a.next_timeout(), Some(TIMEOUT));
    a.on_timeout(TIMEOUT);
    assert_eq!((done(&mut a, 1), done(&mut a, 2)), (Err(NO_ANSWER), Err(NO_ANSWER)));
    a.start(T0, H, 3, Operation::Read { value: 2 });
    assert_eq!(done(&mut a, 3), Err(NO_ANSWER));
    assert_eq!(a.next_timeout(), None);
}

#[test]
fn a_device_that_asks_is_answered() {
    let mut a = att();
    a.on_pdu(T0, H, &[0x02, 100, 0]);
    assert_eq!(sent(&mut a), [0x03, 0x05, 0x02]);
    assert_eq!(a.links[0].mtu, 100);
    a.on_pdu(T0, H, &[0x10, 1, 0, 0xFF, 0xFF, 0, 0x28]);
    assert_eq!(sent(&mut a), [0x01, 0x10, 1, 0, 0x0A]);
    a.on_pdu(T0, H, &[0x12, 5, 0, 1]);
    assert_eq!(sent(&mut a), [0x01, 0x12, 5, 0, 0x01]);
    a.on_pdu(T0, H, &[0x20, 5, 0, 1]);
    assert_eq!(sent(&mut a), [0x01, 0x20, 5, 0, 0x06]);
}

#[test]
fn any_answer_to_any_request_ends_without_a_panic() {
    let all = [
        Operation::Discover,
        Operation::Read { value: 9 },
        Operation::Write { value: 9, data: vec![1] },
        Operation::Write { value: 9, data: vec![1; 60] },
        Operation::Subscribe { value: 9, end: 20, indicate: false },
    ];
    for operation in all {
        for fill in [0u8, 1, 2, 9, 0xFF] {
            for len in 0..23usize {
                let mut a = att();
                a.start(T0, H, 1, operation.clone());
                // Every answer has the right code and nonsense in it
                let result = run(&mut a, |p| match p[0] {
                    0x02 => att::mtu_response(23),
                    op => [&[op + 1][..], &vec![fill; len]].concat(),
                });
                drop(result);
            }
        }
    }
}

#[test]
fn reading_every_attribute_of_a_type() {
    let read = || begun(64, Operation::ReadByType { start: 1, end: 0x20, uuid: 0x2902 });
    let mut a = read();
    assert_eq!(sent(&mut a), [0x08, 1, 0, 0x20, 0, 0x02, 0x29]);
    a.on_pdu(T0, H, &[0x09, 4, 9, 0, 1, 0, 0x0C, 0, 0, 0]);
    assert_eq!(sent(&mut a)[1..3], [0x0D, 0]);
    a.on_pdu(T0, H, &error(0x08, 0x0A));
    assert_eq!(done(&mut a, 1), Ok(Answer::Values(vec![(9, vec![1, 0]), (0x0C, vec![0, 0])])));
    // None at all; a server that repeats itself
    let mut a = read();
    sent(&mut a);
    a.on_pdu(T0, H, &error(0x08, 0x0A));
    assert_eq!(done(&mut a, 1), Err(0x0A));
    let mut a = read();
    for _ in 0..2 {
        sent(&mut a);
        a.on_pdu(T0, H, &[0x09, 4, 9, 0, 1, 0]);
    }
    assert!(matches!(done(&mut a, 1), Ok(Answer::Values(v)) if v.len() == 2));
}

#[test]
fn a_server_above_is_asked() {
    let mut a = att();
    a.serve(true);
    let asked = |pdu: &[u8]| Some(Output::Asked { handle: H, pdu: pdu.to_vec() });
    for pdu in [&[0x0A, 3, 0][..], &[0x52, 3, 0, 1], &[0x1E], &[0x18, 1]] {
        a.on_pdu(T0, H, pdu);
        assert_eq!(a.next_output(), asked(pdu));
    }
    // Any other command is nobody's
    a.on_pdu(T0, H, &[0xD2, 3, 0]);
    assert_eq!(a.next_output(), None);
    a.on_pdu(T0, H, &[0x02, 64, 0]);
    assert_eq!(a.next_output(), Some(Output::Mtu { handle: H, mtu: 64 }));
    assert_eq!(sent(&mut a), [0x03, 5, 2]);
    a.send_pdu(H, &[0x0B, 7]);
    assert_eq!(sent(&mut a), [0x0B, 7]);
    a.send_pdu(H + 1, &[0x0B, 7]);
    assert_eq!(a.next_output(), None);
}

#[test]
fn a_secured_link_agrees_on_the_mtu_first() {
    let mut a = att();
    a.on_secured(T0, H);
    assert_eq!(a.next_output(), None);
    a.serve(true);
    a.on_secured(T0, H);
    assert_eq!(sent(&mut a), [0x02, 5, 2]);
    a.on_secured(T0, H);
    a.start(T0, H, 1, Operation::Read { value: 3 });
    assert_eq!(a.next_output(), None);
    a.on_pdu(T0, H, &att::mtu_response(64));
    assert_eq!(a.next_output(), Some(Output::Mtu { handle: H, mtu: 64 }));
    assert_eq!(sent(&mut a), [0x0A, 3, 0]);
}

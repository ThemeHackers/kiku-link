use super::*;

const T0: Time = Time::ZERO;
const A: LeAddr = LeAddr { random: false, addr: BdAddr([0, 1, 2, 3, 4, 5]) };
const B: LeAddr = LeAddr { random: true, addr: BdAddr([0xC3, 1, 2, 3, 4, 5]) };
const LE: Transport = Transport::Le { cross: true };

/// Different at every call, and the same in every run
fn fill(b: &mut [u8]) {
    use std::cell::Cell;
    thread_local!(static NEXT: Cell<u64> = const { Cell::new(1) });
    for v in b {
        NEXT.set(NEXT.get().wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        *v = (NEXT.get() >> 56) as u8;
    }
}

/// What the user types for the number shown
type Typed = fn(u32) -> u32;

struct Ends {
    a: Pairing,
    b: Option<Pairing>,
    /// Changes what goes over the air, code and all
    tamper: Tamper,
    b_transport: Transport,
    /// B's keys arrive before A's controller tells of the encryption
    late_event: bool,
    /// B is a keyboard with these features, on which this is typed for the
    /// number shown
    keyboard: Option<(Features, Typed)>,
    shown: Vec<Passkey>,
}

type Results = (Option<Result<Bond, Failure>>, Option<Result<Bond, Failure>>);

impl Ends {
    fn new(t: Transport) -> Ends {
        Ends {
            a: Pairing::initiate(T0, t, false, A, B, fill),
            b: None,
            tamper: |_, _| {},
            b_transport: t,
            late_event: false,
            keyboard: None,
            shown: Vec::new(),
        }
    }

    fn with_keyboard(display: bool, features: Features, typed: fn(u32) -> u32) -> Ends {
        let a = Pairing::initiate(T0, LE, display, A, B, fill);
        Ends { a, keyboard: Some((features, typed)), ..Ends::new(LE) }
    }

    fn run(&mut self) -> Results {
        let mut results = (None, None);
        let mut encrypted = false;
        for _ in 0..100 {
            while let Some(o) = self.a.next_output() {
                match o {
                    Output::Send(m) => {
                        let mut p = m.encode();
                        (self.tamper)(true, &mut p);
                        match (&mut self.b, Message::parse(&p)) {
                            (None, Ok(Some(Message::Request(f)))) => {
                                let own = self.keyboard.map_or(offer(self.b_transport), |k| k.0);
                                self.b = Some(Pairing::answer(T0, (self.b_transport, own), B, A, fill, f));
                            }
                            (Some(b), _) => b.on_message(T0, &p),
                            (None, _) => {}
                        }
                    }
                    Output::Encrypt { key, ediv, rand } => {
                        let b = self.b.as_mut().unwrap();
                        assert_eq!((b.responder_key(), ediv, rand), (Some(key), 0, [0; 8]));
                        b.on_encrypted(T0, Ok(()));
                        encrypted = true;
                        if !self.late_event {
                            self.a.on_encrypted(T0, Ok(()));
                        }
                    }
                    Output::Passkey(p) => {
                        self.shown.push(p);
                        let typed = self.keyboard.unwrap().1(p.0);
                        self.b.as_mut().unwrap().passkey = Some(Passkey(typed));
                    }
                    Output::Done(r) => results.0 = Some(r),
                }
            }
            while let Some(o) = self.b.as_mut().and_then(Pairing::next_output) {
                match o {
                    Output::Send(m) => {
                        let mut p = m.encode();
                        (self.tamper)(false, &mut p);
                        self.a.on_message(T0, &p);
                    }
                    Output::Encrypt { .. } | Output::Passkey(_) => panic!("the initiator does that"),
                    Output::Done(r) => results.1 = Some(r),
                }
            }
            if encrypted && self.late_event {
                self.a.on_encrypted(T0, Ok(()));
            }
        }
        results
    }
}

#[test]
fn secure_connections_gives_both_the_same_keys() {
    for late_event in [false, true] {
        let mut e = Ends { late_event, ..Ends::new(LE) };
        let (Some(Ok(a)), Some(Ok(b))) = e.run() else { panic!() };
        assert!(a.secure_connections && a.ltk.is_some() && a.link_key.is_some());
        assert_eq!((a.ltk, a.link_key, a.key_size), (b.ltk, b.link_key, 16));
        assert_eq!((a.identity, b.identity), (Some(B), Some(A)));
        // Neither has one
        assert_eq!((a.irk, a.ediv, a.rand), (None, 0, [0; 8]));
        assert_eq!(e.a.next_timeout(), None);
        let shown = format!("{a:?} {:?}", e.a);
        assert_eq!(
            shown,
            "Bond(identity true, irk false, ltk true, secure connections true, link key true) Pairing(Ended)"
        );
    }
}

#[test]
fn no_link_key_unless_both_want_it() {
    let mut e = Ends { b_transport: Transport::Le { cross: false }, ..Ends::new(LE) };
    let (Some(Ok(a)), Some(Ok(b))) = e.run() else { panic!() };
    assert_eq!((a.link_key, b.link_key), (None, None));
    assert_eq!(a.ltk, b.ltk);
}

/// A keyboard that wants a number, with Secure Connections or without
fn keyboard(secure: bool) -> Features {
    let f = offer(LE);
    let auth = auth::BONDING | auth::MITM | if secure { auth::SECURE_CONNECTIONS } else { 0 };
    Features { io: IO_KEYBOARD_ONLY, auth, ..f }
}

#[test]
fn a_keyboard_pairs_with_the_number_shown() {
    for secure in [true, false] {
        let mut e = Ends::with_keyboard(true, keyboard(secure), |shown| shown);
        let (Some(Ok(a)), Some(Ok(_))) = e.run() else { panic!("{secure}") };
        assert_eq!((a.authenticated, a.secure_connections), (true, secure));
        assert!(a.ltk.is_some());
        let [shown] = e.shown[..] else { panic!() };
        assert!(shown.0 < 1_000_000 && shown.digits().len() == 6);
        assert_eq!(format!("{:?}", Output::Passkey(shown)), "Passkey(Passkey)");
    }
}

#[test]
fn a_wrong_number_ends_the_pairing() {
    // Its last bit, and its first: Secure Connections finds out as soon as
    // that bit is proved
    for (secure, typed) in [(true, (|n| n ^ 1) as fn(u32) -> u32), (true, |n| n ^ 1 << 19), (false, |n| n ^ 1)] {
        let mut e = Ends::with_keyboard(true, keyboard(secure), typed);
        let (Some(Err(a)), Some(Err(b))) = e.run() else { panic!() };
        // The keyboard hears our number first
        assert_eq!(b, Failure::Rejected(reason::CONFIRM_VALUE_FAILED));
        assert_eq!(a, Failure::Refused(reason::CONFIRM_VALUE_FAILED));
    }
}

#[test]
fn no_number_without_a_display_or_a_wish_for_one() {
    let undemanding = Features { auth: auth::BONDING | auth::SECURE_CONNECTIONS, ..keyboard(true) };
    let mouse = Features { io: IO_NO_INPUT_NO_OUTPUT, ..keyboard(true) };
    for (display, features) in [(false, keyboard(true)), (true, undemanding), (true, mouse)] {
        let mut e = Ends::with_keyboard(display, features, |shown| shown);
        let (Some(Ok(a)), Some(Ok(b))) = e.run() else { panic!() };
        assert_eq!((a.authenticated, a.ltk, e.shown.len()), (false, b.ltk, 0));
    }
}

#[test]
fn a_user_who_types_has_time() {
    let mut p = Pairing::initiate(T0, LE, true, A, B, fill);
    p.on_message(T0, &Message::Response(keyboard(true)).encode());
    let later = TIMEOUT - Duration::from_secs(1);
    p.on_message(later, &[KEYPRESS_NOTIFICATION, 0]);
    assert_eq!(p.next_timeout(), Some(later + TIMEOUT));
    let ends = std::iter::from_fn(|| p.next_output()).any(|o| matches!(o, Output::Done(_)));
    assert!(!ends);
}

#[test]
fn our_own_public_key_is_not_taken_from_a_device() {
    let mut p = Pairing::initiate(T0, LE, true, A, B, fill);
    p.on_message(T0, &Message::Response(keyboard(true)).encode());
    let key = std::iter::from_fn(|| p.next_output())
        .find_map(|o| if let Output::Send(m @ Message::PublicKey(..)) = o { Some(m) } else { None });
    p.on_message(T0, &key.unwrap().encode());
    assert_eq!(p.next_output(), Some(Output::Send(Message::Failed(reason::INVALID_PARAMETERS))));
}

/// Changes what one side (true: the initiator) sends
type Tamper = fn(bool, &mut [u8]);

/// What an old device would send: no Secure Connections
fn old(from_a: bool, p: &mut [u8]) {
    if !from_a && p[0] == 0x02 || from_a && p[0] == 0x01 {
        p[3] &= !auth::SECURE_CONNECTIONS;
    }
}

#[test]
fn as_a_legacy_responder_this_side_keeps_the_key_it_gives() {
    let request = Features { auth: auth::BONDING, ..offer(LE) };
    let mut b = Pairing::respond(T0, LE, B, A, fill, request);
    let Some(Output::Send(Message::Response(response))) = b.next_output() else { panic!() };
    let x = Exchange { request: coded(1, request), response: coded(2, response), initiator: A, responder: B };
    let theirs = [7; 16];
    b.on_message(T0, &Message::Confirm(crypto::c1(&[0; 16], theirs, &x)).encode());
    b.on_message(T0, &Message::Random(theirs).encode());
    let [Some(Output::Send(Message::Confirm(_))), Some(Output::Send(Message::Random(ours))), None] =
        [b.next_output(), b.next_output(), b.next_output()]
    else {
        panic!()
    };
    assert_eq!(b.responder_key(), Some(crypto::s1(&[0; 16], ours, theirs)));
    b.on_encrypted(T0, Ok(()));
    let Some(Output::Send(Message::EncryptionInformation(ltk))) = b.next_output() else { panic!() };
    let Some(Output::Send(Message::CentralIdentification { ediv, rand })) = b.next_output() else { panic!() };
    for m in [
        Message::EncryptionInformation([9; 16]),
        Message::CentralIdentification { ediv: !ediv, rand: [5; 8] },
        Message::IdentityInformation([8; 16]),
        Message::IdentityAddress { random: false, addr: A.addr },
    ] {
        b.on_message(T0, &m.encode());
    }
    let Some(Output::Done(Ok(bond))) = std::iter::from_fn(|| b.next_output()).last() else { panic!() };
    assert_eq!((bond.ltk, bond.ediv, bond.rand), (Some(ltk), ediv, rand));
}

#[test]
fn legacy_pairing_takes_the_responders_key() {
    // The initiator's request goes unchanged into both confirm values, so
    // only a device that is old from the start pairs
    let mut a = Pairing::initiate(T0, LE, false, A, B, fill);
    let Some(Output::Send(Message::Request(request))) = a.next_output() else { panic!() };
    let response = Features { auth: auth::BONDING, key_size: 7, responder_keys: 0x03, initiator_keys: 0x01, ..request };
    a.on_message(T0, &Message::Response(response).encode());
    let x = Exchange { request: coded(1, request), response: coded(2, response), initiator: A, responder: B };
    let (Some(Output::Send(Message::Confirm(confirm))), None) = (a.next_output(), a.next_output()) else { panic!() };
    let theirs = [7; 16];
    a.on_message(T0, &Message::Confirm(crypto::c1(&[0; 16], theirs, &x)).encode());
    let Some(Output::Send(Message::Random(ours))) = a.next_output() else { panic!() };
    assert_eq!(confirm, crypto::c1(&[0; 16], ours, &x));
    a.on_message(T0, &Message::Random(theirs).encode());
    let Some(Output::Encrypt { key, ediv: 0, rand }) = a.next_output() else { panic!() };
    assert_eq!((&key[..9], rand), (&[0; 9][..], [0; 8]));
    assert_eq!(key[9..], crypto::s1(&[0; 16], theirs, ours)[9..]);
    a.on_encrypted(T0, Ok(()));
    for m in [
        Message::EncryptionInformation([9; 16]),
        Message::CentralIdentification { ediv: 0x1234, rand: [5; 8] },
        Message::IdentityInformation([8; 16]),
    ] {
        a.on_message(T0, &m.encode());
        assert_eq!(a.next_output(), None);
    }
    a.on_message(T0, &Message::IdentityAddress { random: true, addr: B.addr }.encode());
    let out: Vec<_> = std::iter::from_fn(|| a.next_output()).collect();
    assert!(matches!(
        out[..2],
        [Output::Send(Message::EncryptionInformation(_)), Output::Send(Message::CentralIdentification { .. })]
    ));
    let bond = Bond {
        identity: Some(B),
        irk: Some([8; 16]),
        ltk: Some([9; 16]),
        ediv: 0x1234,
        rand: [5; 8],
        key_size: 7,
        secure_connections: false,
        authenticated: false,
        link_key: None,
        link_key_h7: false,
    };
    assert_eq!(out[2..], [Output::Done(Ok(bond))]);
}

#[test]
fn a_changed_offer_is_found_out() {
    // Someone in between takes Secure Connections out: the confirm values
    // of legacy pairing hold both offers
    let mut e = Ends { tamper: old, ..Ends::new(LE) };
    let (a, _) = e.run();
    assert_eq!(a, Some(Err(Failure::Refused(reason::CONFIRM_VALUE_FAILED))));
}

#[test]
fn a_changed_number_ends_a_pairing() {
    let flip: [(Tamper, Failure); 4] = [
        (
            |a, p| {
                if !a && p[0] == 0x03 {
                    p[1] ^= 1
                }
            },
            Failure::Rejected(reason::CONFIRM_VALUE_FAILED),
        ),
        (
            |a, p| {
                if !a && p[0] == 0x0D {
                    p[1] ^= 1
                }
            },
            Failure::Rejected(reason::DHKEY_CHECK_FAILED),
        ),
        (
            |a, p| {
                if a && p[0] == 0x0D {
                    p[1] ^= 1
                }
            },
            Failure::Refused(reason::DHKEY_CHECK_FAILED),
        ),
        // No point of the curve
        (
            |a, p| {
                if !a && p[0] == 0x0C {
                    p[1] ^= 1
                }
            },
            Failure::Rejected(reason::INVALID_PARAMETERS),
        ),
    ];
    for (tamper, failure) in flip {
        let mut e = Ends { tamper, ..Ends::new(LE) };
        assert_eq!(e.run().0, Some(Err(failure)));
    }
}

#[test]
fn over_br_edr_the_link_key_gives_the_long_term_key() {
    let mut link_key = std::array::from_fn(|i| i as u8);
    let t = Transport::BrEdr { link_key };
    // HCI has its keys the other way round
    link_key.reverse();
    let mut e = Ends::new(t);
    let (Some(Ok(a)), Some(Ok(b))) = e.run() else { panic!() };
    assert_eq!(a.ltk, Some(crypto::ltk_from_link_key(&link_key, true)));
    assert_eq!((b.ltk, a.identity, a.link_key), (a.ltk, Some(B), None));
    // An end without the function h7
    let mut e = Ends {
        tamper: |_, p| {
            if p[0] <= 2 {
                p[3] = 0
            }
        },
        ..Ends::new(t)
    };
    let (Some(Ok(a)), _) = e.run() else { panic!() };
    assert_eq!(a.ltk, Some(crypto::ltk_from_link_key(&link_key, false)));
    // One that gives no encryption key
    let mut e = Ends {
        tamper: |a, p| {
            if !a && p[0] == 2 {
                p[6] = 0
            }
        },
        ..Ends::new(t)
    };
    let (Some(Ok(a)), _) = e.run() else { panic!() };
    assert_eq!((a.ltk, a.identity), (None, None));
}

fn waiting(state: State) -> Pairing {
    let mut p = Pairing::initiate(T0, LE, false, A, B, fill);
    p.state = state;
    while p.next_output().is_some() {}
    p
}

const STATES: [State; 7] = [
    State::Response,
    State::PublicKey,
    State::Confirm,
    State::Random,
    State::DhKeyCheck,
    State::Encryption,
    State::Keys,
];

#[test]
fn every_wait_ends() {
    for state in STATES {
        let mut p = waiting(state);
        assert_eq!(p.next_timeout(), Some(TIMEOUT));
        p.on_timeout(TIMEOUT - Duration::from_millis(1));
        assert_eq!(p.next_output(), None);
        p.on_timeout(TIMEOUT);
        assert_eq!(p.next_output(), Some(Output::Done(Err(Failure::Timeout))));
        assert_eq!((p.next_output(), p.next_timeout()), (None, None));
        let mut p = waiting(state);
        p.on_message(T0, &[0x05, 5]);
        assert_eq!(p.next_output(), Some(Output::Done(Err(Failure::Refused(5)))));
        let mut p = waiting(state);
        p.on_link_down(0x08);
        assert_eq!(p.next_output(), Some(Output::Done(Err(Failure::LinkDown(8)))));
    }
    let mut p = waiting(State::Encryption);
    p.on_encrypted(T0, Err(6));
    assert_eq!(p.next_output(), Some(Output::Done(Err(Failure::Encryption(6)))));
}

#[test]
fn rubbish_in_any_state_ends_it_once_and_never_panics() {
    for state in STATES {
        for code in 0..=0x20u8 {
            for len in [0, 1, 6, 7, 10, 16, 17, 64, 65, 200] {
                let mut p = waiting(state);
                let pdu = [&[code][..], &vec![0xA5; len]].concat();
                for _ in 0..10 {
                    p.on_message(T0, &pdu);
                }
                p.on_message(T0, &[]);
                let ends = std::iter::from_fn(|| p.next_output()).filter(|o| matches!(o, Output::Done(_))).count();
                assert_eq!(ends, 1, "{state:?} 0x{code:02X} {len}");
            }
        }
    }
}

#[test]
fn a_short_key_or_foreign_data_is_refused() {
    let answer = |f: Features| {
        let mut p = waiting(State::Response);
        p.on_message(T0, &Message::Response(f).encode());
        p.next_output()
    };
    let f = offer(LE);
    let failed = |why| Some(Output::Send(Message::Failed(why)));
    assert_eq!(answer(Features { key_size: 6, ..f }), failed(reason::ENCRYPTION_KEY_SIZE));
    assert_eq!(answer(Features { oob: 1, ..f }), failed(reason::INVALID_PARAMETERS));
}

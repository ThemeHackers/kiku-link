//! The Security Manager's functions (Core Vol 3 Part H, 2.2 and 2.4.2),
//! from AES-128, AES-CMAC and P-256 as the RustCrypto crates have them.
//! Every value is most significant octet first, as the specification writes
//! its formulas.

use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit};
use bt_proto::BdAddr;
use bt_proto::hci::le::LeAddr;
use cmac::{Cmac, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};

pub type Key = [u8; 16];

/// Fills a buffer with random bytes, good enough for keys
pub type Random = fn(&mut [u8]);

pub fn random<const N: usize>(fill: Random) -> [u8; N] {
    let mut b = [0; N];
    fill(&mut b);
    b
}

/// Security function e: AES-128 of one block
fn e(key: &Key, block: Key) -> Key {
    let mut b = block.into();
    Aes128::new(&(*key).into()).encrypt_block(&mut b);
    b.into()
}

fn cmac(key: &Key, parts: &[&[u8]]) -> Key {
    let mut m = <Cmac<Aes128> as KeyInit>::new(&(*key).into());
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

fn xor(a: Key, b: Key) -> Key {
    std::array::from_fn(|i| a[i] ^ b[i])
}

/// The hash in a resolvable private address: of its random part
pub fn ah(irk: &Key, r: [u8; 3]) -> [u8; 3] {
    let mut block = [0; 16];
    block[13..].copy_from_slice(&r);
    let h = e(irk, block);
    [h[13], h[14], h[15]]
}

/// Whether a resolvable private address is of the device with this identity
/// resolving key
pub fn resolves(irk: &Key, addr: BdAddr) -> bool {
    let [a, b, c, hash @ ..] = addr.0;
    LeAddr { random: true, addr }.is_resolvable() && *irk != [0; 16] && ah(irk, [a, b, c]) == hash
}

/// What both ends told each other before a legacy confirm value is made
#[derive(Debug, Clone, Copy)]
pub struct Exchange {
    /// Pairing Request and Response, code first as on the wire
    pub request: [u8; 7],
    pub response: [u8; 7],
    pub initiator: LeAddr,
    pub responder: LeAddr,
}

/// Legacy pairing: the confirm value of `r`
pub fn c1(k: &Key, r: Key, x: &Exchange) -> Key {
    let mut p1 = [0; 16];
    p1[..7].copy_from_slice(&x.response);
    p1[7..14].copy_from_slice(&x.request);
    // They are in the order of the wire
    p1[..7].reverse();
    p1[7..14].reverse();
    p1[14] = x.responder.kind();
    p1[15] = x.initiator.kind();
    let mut p2 = [0; 16];
    p2[4..10].copy_from_slice(&x.initiator.addr.0);
    p2[10..].copy_from_slice(&x.responder.addr.0);
    e(k, xor(e(k, xor(r, p1)), p2))
}

/// Legacy pairing: the short term key from both random numbers
pub fn s1(k: &Key, responder: Key, initiator: Key) -> Key {
    let mut r = [0; 16];
    r[..8].copy_from_slice(&responder[8..]);
    r[8..].copy_from_slice(&initiator[8..]);
    e(k, r)
}

/// Secure Connections: the confirm value
pub fn f4(u: &[u8; 32], v: &[u8; 32], x: &Key, z: u8) -> Key {
    cmac(x, &[u, v, &[z]])
}

/// An address as f5 and f6 take it
fn typed(a: LeAddr) -> [u8; 7] {
    let mut t = [a.kind(); 7];
    t[1..].copy_from_slice(&a.addr.0);
    t
}

/// Secure Connections: the MacKey and the long term key
pub fn f5(w: &[u8; 32], n1: &Key, n2: &Key, a1: LeAddr, a2: LeAddr) -> (Key, Key) {
    const SALT: Key = [0x6C, 0x88, 0x83, 0x91, 0xAA, 0xF5, 0xA5, 0x38, 0x60, 0x37, 0x0B, 0xDB, 0x5A, 0x60, 0x83, 0xBE];
    let t = cmac(&SALT, &[w]);
    let part = |counter: u8| cmac(&t, &[&[counter], b"btle", n1, n2, &typed(a1), &typed(a2), &[1, 0]]);
    (part(0), part(1))
}

/// Secure Connections: the check of the whole exchange; `io` is AuthReq,
/// OOB flag and IO capability
pub fn f6(w: &Key, n1: &Key, n2: &Key, r: &Key, io: [u8; 3], a1: LeAddr, a2: LeAddr) -> Key {
    cmac(w, &[n1, n2, r, &io, &typed(a1), &typed(a2)])
}

/// Secure Connections: the number both users compare, before it is cut to
/// six digits. Nobody compares it with "Just Works".
#[cfg(test)]
fn g2(u: &[u8; 32], v: &[u8; 32], x: &Key, y: &Key) -> u32 {
    let [.., a, b, c, d] = cmac(x, &[u, v, y]);
    u32::from_be_bytes([a, b, c, d])
}

fn h6(w: &Key, id: &[u8; 4]) -> Key {
    cmac(w, &[id])
}

fn h7(salt: &Key, w: &Key) -> Key {
    cmac(salt, &[w])
}

fn salt(id: &[u8; 4]) -> Key {
    let mut s = [0; 16];
    s[12..].copy_from_slice(id);
    s
}

/// The LE long term key of devices that share a BR/EDR link key (2.4.2.5)
pub fn ltk_from_link_key(key: &Key, ct2: bool) -> Key {
    let between = if ct2 { h7(&salt(b"tmp2"), key) } else { h6(key, b"tmp2") };
    h6(&between, b"brle")
}

/// The BR/EDR link key of devices that share a long term key (2.4.2.4)
pub fn link_key_from_ltk(ltk: &Key, ct2: bool) -> Key {
    let between = if ct2 { h7(&salt(b"tmp1"), ltk) } else { h6(ltk, b"tmp1") };
    h6(&between, b"lebr")
}

/// A P-256 key pair for one pairing
pub struct KeyPair {
    secret: SecretKey,
    /// X and Y
    pub public: ([u8; 32], [u8; 32]),
}

/// Never the secret
impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyPair(..)")
    }
}

impl KeyPair {
    pub fn new(fill: Random) -> KeyPair {
        loop {
            // Zero and what is beyond the curve's order are no keys: about
            // one in 2^32
            if let Some(pair) = KeyPair::from_secret(&random(fill)) {
                return pair;
            }
        }
    }

    fn from_secret(secret: &[u8; 32]) -> Option<KeyPair> {
        let secret = SecretKey::from_slice(secret).ok()?;
        let point = secret.public_key().to_sec1_point(false);
        let public = ((*point.x()?).into(), (*point.y()?).into());
        Some(KeyPair { secret, public })
    }

    /// The Diffie-Hellman key with the other end's public key. None: that is
    /// no point of the curve (an attacker could learn our secret from it),
    /// or our own one sent back.
    pub fn agree(&self, (x, y): &([u8; 32], [u8; 32])) -> Option<[u8; 32]> {
        if *x == self.public.0 {
            return None;
        }
        let point = p256::Sec1Point::from_affine_coordinates(x.into(), y.into(), false);
        let public = PublicKey::from_sec1_bytes(point.as_bytes()).ok()?;
        let shared = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), public.as_affine());
        Some((*shared.raw_secret_bytes()).into())
    }
}

/// The specification's sample data (Core Vol 3 Part H, Appendix C and D)
#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(s: &str) -> [u8; N] {
        let digits: Vec<u8> = s.bytes().filter(|b| *b != b' ').collect();
        assert_eq!(digits.len(), 2 * N);
        std::array::from_fn(|i| {
            u8::from_str_radix(std::str::from_utf8(&digits[2 * i..2 * i + 2]).unwrap(), 16).unwrap()
        })
    }

    fn addr(random: bool, s: &str) -> LeAddr {
        LeAddr { random, addr: BdAddr(hex(s)) }
    }

    const PRIVATE_A: &str = "3f49f6d4 a3c55f38 74c9b3e3 d2103f50 4aff607b eb40b799 5899b8a6 cd3c1abd";
    const PUBLIC_AX: &str = "20b003d2 f297be2c 5e2c83a7 e9f9a5b9 eff49111 acf4fddb cc030148 0e359de6";
    const PUBLIC_AY: &str = "dc809c49 652aeb6d 63329abf 5a52155c 766345c2 8fed3024 741c8ed0 1589d28b";
    const PRIVATE_B: &str = "55188b3d 32f6bb9a 900afcfb eed4e72a 59cb9ac2 f19d7cfb 6b4fdd49 f47fc5fd";
    const PUBLIC_BX: &str = "1ea1f0f0 1faf1d96 09592284 f19e4c00 47b58afd 8615a69f 559077b2 2faaa190";
    const PUBLIC_BY: &str = "4c55f33e 429dad37 7356703a 9ab85160 472d1130 e28e3676 5f89aff9 15b1214a";
    const DHKEY: &str = "ec0234a3 57c8ad05 341010a6 0a397d9b 99796b13 b4f866f1 868d34f3 73bfa698";
    const N1: &str = "d5cb8454 d177733e ffffb2ec 712baeab";
    const N2: &str = "a6e8e7cc 25a75f6e 216583f7 ff3dc4cf";
    const MAC_KEY: &str = "2965f176 a1084a02 fd3f6a20 ce636e20";
    const LTK: &str = "69867911 69d7cd23 980522b5 94750a38";
    const KEY: &str = "ec0234a3 57c8ad05 341010a6 0a397d9b";

    #[test]
    fn p_256_key_agreement() {
        let a = KeyPair::from_secret(&hex(PRIVATE_A)).unwrap();
        let b = KeyPair::from_secret(&hex(PRIVATE_B)).unwrap();
        assert_eq!(a.public, (hex(PUBLIC_AX), hex(PUBLIC_AY)));
        assert_eq!(b.public, (hex(PUBLIC_BX), hex(PUBLIC_BY)));
        assert_eq!(a.agree(&b.public), Some(hex(DHKEY)));
        assert_eq!(b.agree(&a.public), Some(hex(DHKEY)));
        assert_eq!(format!("{a:?}"), "KeyPair(..)");
    }

    #[test]
    fn a_point_off_the_curve_or_our_own_is_refused() {
        let a = KeyPair::from_secret(&hex(PRIVATE_A)).unwrap();
        let mut off = (hex(PUBLIC_BX), hex(PUBLIC_BY));
        off.1[31] ^= 1;
        assert_eq!(a.agree(&off), None);
        assert_eq!(a.agree(&([0; 32], [0; 32])), None);
        assert_eq!(a.agree(&([0xFF; 32], [0xFF; 32])), None);
        assert_eq!(a.agree(&a.public), None);
    }

    #[test]
    fn cmac_of_rfc_4493() {
        let k = hex("2b7e1516 28aed2a6 abf71588 09cf4f3c");
        assert_eq!(cmac(&k, &[]), hex("bb1d6929 e9593728 7fa37d12 9b756746"));
        let m: [u8; 16] = hex("6bc1bee2 2e409f96 e93d7e11 7393172a");
        assert_eq!(cmac(&k, &[&m]), hex("070a16b4 6b4d4144 f79bdd9d d04a287c"));
        assert_eq!(cmac(&k, &[&m[..5], &m[5..]]), hex("070a16b4 6b4d4144 f79bdd9d d04a287c"));
    }

    #[test]
    fn legacy_c1_and_s1() {
        let x = Exchange {
            request: [0x01, 0x01, 0, 0, 0x10, 0x07, 0x07],
            response: [0x02, 0x03, 0, 0, 0x08, 0, 0x05],
            initiator: addr(true, "A1A2A3A4A5A6"),
            responder: addr(false, "B1B2B3B4B5B6"),
        };
        let r = hex("5783D521 56AD6F0E 6388274E C6702EE0");
        assert_eq!(c1(&[0; 16], r, &x), hex("1e1e3fef 878988ea d2a74dc5 bef13b86"));
        let (r1, r2) = (hex("000F0E0D 0C0B0A09 11223344 55667788"), hex("01020304 05060708 99AABBCC DDEEFF00"));
        assert_eq!(s1(&[0; 16], r1, r2), hex("9a1fe1f0 e8b0f49b 5b4216ae 796da062"));
    }

    #[test]
    fn secure_connections_f4_f5_f6_g2() {
        // The samples of f4 and g2 have this one as V, not B's public key
        let (u, v) = (hex(PUBLIC_AX), hex(PRIVATE_B));
        assert_eq!(f4(&u, &v, &hex(N1), 0), hex("f2c916f1 07a9bd1c f1eda1be a974872d"));
        let (a1, a2) = (addr(false, "561237 37bfce"), addr(false, "a71370 2dcfc1"));
        assert_eq!(f5(&hex(DHKEY), &hex(N1), &hex(N2), a1, a2), (hex(MAC_KEY), hex(LTK)));
        let r = hex("12a3343b b453bb54 08da42d2 0c2d0fc8");
        let check = f6(&hex(MAC_KEY), &hex(N1), &hex(N2), &r, [1, 1, 2], a1, a2);
        assert_eq!(check, hex("e3c47398 9cd0e8c5 d26c0b09 da958f61"));
        assert_eq!(g2(&u, &v, &hex(N1), &hex(N2)), 0x2f9e_d5ba);
    }

    #[test]
    fn h6_h7_and_ah() {
        assert_eq!(h6(&hex(KEY), b"lebr"), hex("2d9ae102 e76dc91c e8d3a9e2 80b16399"));
        assert_eq!(h7(&salt(b"tmp1"), &hex(KEY)), hex("fb173597 c6a3c0ec d2998c2a 75a57011"));
        assert_eq!(ah(&hex(KEY), hex("708194")), hex::<3>("0dfbaa"));
        assert!(resolves(&hex(KEY), BdAddr(hex("708194 0dfbaa"))));
        assert!(!resolves(&hex(KEY), BdAddr(hex("708194 0dfbab"))));
        assert!(!resolves(&[0; 16], BdAddr(hex("708194 0dfbaa"))));
    }

    #[test]
    fn keys_for_the_other_transport() {
        let ltk = hex("368df9bc e3264b58 bd066c33 334fbf64");
        assert_eq!(link_key_from_ltk(&ltk, true), hex("287ad379 dca40253 0a39f1f4 3047b835"));
        assert_eq!(link_key_from_ltk(&ltk, false), hex("bc1ca4ef 633fc1bd 0d8230af ee388fb0"));
        let link_key = hex("05040302 01000908 07060504 03020100");
        assert_eq!(ltk_from_link_key(&link_key, true), hex("e85e09eb 5eccb3e2 69418a13 3211bc79"));
        assert_eq!(ltk_from_link_key(&link_key, false), hex("a813fb72 f1a3dfa1 8a2c9a43 f10d0a30"));
    }
}

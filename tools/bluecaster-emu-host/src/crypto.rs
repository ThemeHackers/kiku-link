//! The cryptography of LE pairing and private addresses (Core Vol 3 Part H,
//! 2.2). AES, CMAC and P-256 come from crates; keys and values here have
//! their highest byte first, as in the specification's formulas.

use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit};
use cmac::{Cmac, Mac};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};

use crate::Address;

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system has random numbers");
    bytes
}

pub struct KeyPair {
    secret: SecretKey,
    /// X, then Y
    pub public: [u8; 64],
}

impl KeyPair {
    pub fn generate() -> KeyPair {
        loop {
            // Nearly every number is a valid key
            if let Ok(secret) = SecretKey::from_slice(&random::<32>()) {
                return KeyPair::from_secret(secret);
            }
        }
    }

    fn from_secret(secret: SecretKey) -> KeyPair {
        let point = secret.public_key().to_sec1_point(false);
        // Uncompressed: 4, X, Y
        let public = point.as_bytes()[1..].try_into().expect("a point of P-256 has 64 bytes");
        KeyPair { secret, public }
    }

    /// The shared secret; None if the other key is not a point of the curve
    pub fn shared_secret(&self, other: &[u8; 64]) -> Option<[u8; 32]> {
        let other = PublicKey::from_sec1_bytes(&[&[4][..], other].concat()).ok()?;
        self.secret.diffie_hellman(&other).raw_secret_bytes().as_slice().try_into().ok()
    }
}

pub fn cmac(key: &[u8; 16], parts: &[&[u8]]) -> [u8; 16] {
    let mut mac = <Cmac<Aes128> as KeyInit>::new(key.into());
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

/// The key of a coordinated set, as its members give it to those who are
/// paired with them (sef; CSIS 1.0, 4.5). Doing it again gives the key back.
pub fn set_key_for(long_term_key: &[u8; 16], set_key: &[u8; 16]) -> [u8; 16] {
    let salt = cmac(&[0; 16], &[b"SIRKenc"]);
    let mask = cmac(&cmac(&salt, &[long_term_key]), &[b"csis"]);
    std::array::from_fn(|i| mask[i] ^ set_key[i])
}

/// The confirm value (f4). `u` and `v`: the X of the public keys
pub fn confirm(u: &[u8], v: &[u8], nonce: &[u8; 16], z: u8) -> [u8; 16] {
    cmac(nonce, &[u, v, &[z]])
}

/// The key for the checks and the long term key (f5)
pub fn derive_keys(secret: &[u8; 32], na: &[u8; 16], nb: &[u8; 16], a: [u8; 7], b: [u8; 7]) -> ([u8; 16], [u8; 16]) {
    const SALT: [u8; 16] = 0x6C88_8391_AAF5_A538_6037_0BDB_5A60_83BE_u128.to_be_bytes();
    let t = cmac(&SALT, &[secret]);
    // 256: the length of the result in bits
    let part = |counter: u8| cmac(&t, &[&[counter], b"btle", na, nb, &a, &b, &[1, 0]]);
    (part(0), part(1))
}

/// The check of the whole exchange (f6). `io`: requirements, OOB, IO
/// capability of the side that makes it
pub fn check(
    key: &[u8; 16],
    n1: &[u8; 16],
    n2: &[u8; 16],
    r: &[u8; 16],
    io: [u8; 3],
    a1: [u8; 7],
    a2: [u8; 7],
) -> [u8; 16] {
    cmac(key, &[n1, n2, r, &io, &a1, &a2])
}

/// The number both users compare (g2)
pub fn comparison_number(u: &[u8], v: &[u8], na: &[u8; 16], nb: &[u8; 16]) -> u32 {
    let [.., a, b, c, d] = cmac(na, &[u, v, nb]);
    u32::from_be_bytes([a, b, c, d]) % 1_000_000
}

/// The LE long term key made from a link key (2.4.2.5): with h7 if both sides
/// know it (CT2), else with h6
pub fn long_term_key_from(link_key: &[u8; 16], h7: bool) -> [u8; 16] {
    let between = if h7 {
        let mut salt = [0; 16];
        salt[12..].copy_from_slice(b"tmp2");
        cmac(&salt, &[link_key])
    } else {
        cmac(link_key, &[b"tmp2"])
    };
    cmac(&between, &[b"brle"])
}

/// The link key made from an LE long term key (2.4.2.4): the other way round
pub fn link_key_from(long_term_key: &[u8; 16], h7: bool) -> [u8; 16] {
    let between = if h7 {
        let mut salt = [0; 16];
        salt[12..].copy_from_slice(b"tmp1");
        cmac(&salt, &[long_term_key])
    } else {
        cmac(long_term_key, &[b"tmp1"])
    };
    cmac(&between, &[b"lebr"])
}

/// The hash in a private address (ah)
fn address_hash(key: &[u8; 16], random: [u8; 3]) -> [u8; 3] {
    let mut block = [0; 16];
    block[13..].copy_from_slice(&random);
    let mut block = block.into();
    Aes128::new(key.into()).encrypt_block(&mut block);
    [block[13], block[14], block[15]]
}

/// A new resolvable private address (Core Vol 6 Part B, 1.3.2.2)
pub fn private_address(key: &[u8; 16]) -> Address {
    let [a, b, c] = random();
    let part = [a & 0x3F | 0x40, b, c];
    let [d, e, f] = address_hash(key, part);
    Address::random([part[0], b, c, d, e, f])
}

/// Whether the address was made with this key
pub fn resolves(key: &[u8; 16], address: Address) -> bool {
    let [a, b, c, hash @ ..] = address.bytes;
    address.is_resolvable() && address_hash(key, [a, b, c]) == hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(text: &str) -> [u8; N] {
        let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        let byte = |d: &[u8]| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap();
        digits.chunks(2).map(byte).collect::<Vec<u8>>().try_into().unwrap()
    }

    // The sample data of Core Vol 3 Part H, Appendix D
    const U: &str = "20b003d2f297be2c5e2c83a7e9f9a5b9eff49111acf4fddbcc0301480e359de6";
    const V: &str = "55188b3d32f6bb9a900afcfbeed4e72a59cb9ac2f19d7cfb6b4fdd49f47fc5fd";
    const N1: &str = "d5cb8454d177733effffb2ec712baeab";
    const N2: &str = "a6e8e7cc25a75f6e216583f7ff3dc4cf";
    const A1: &str = "00561237 37bfce";
    const A2: &str = "00a71370 2dcfc1";

    #[test]
    fn confirm_values() {
        assert_eq!(confirm(&hex::<32>(U), &hex::<32>(V), &hex(N1), 0), hex("f2c916f107a9bd1cf1eda1bea974872d"));
    }

    #[test]
    fn keys() {
        let secret = hex("ec0234a357c8ad05341010a60a397d9b99796b13b4f866f1868d34f373bfa698");
        let (mac_key, long_term_key) = derive_keys(&secret, &hex(N1), &hex(N2), hex(A1), hex(A2));
        assert_eq!(mac_key, hex("2965f176a1084a02fd3f6a20ce636e20"));
        assert_eq!(long_term_key, hex("69867911 69d7cd23 980522b5 94750a38"));
    }

    #[test]
    fn checks() {
        let r = hex("12a3343bb453bb5408da42d20c2d0fc8");
        let key = hex("2965f176a1084a02fd3f6a20ce636e20");
        let value = check(&key, &hex(N1), &hex(N2), &r, hex("010102"), hex(A1), hex(A2));
        assert_eq!(value, hex("e3c473989cd0e8c5d26c0b09da958f61"));
    }

    #[test]
    fn numbers_to_compare() {
        let number = comparison_number(&hex::<32>(U), &hex::<32>(V), &hex(N1), &hex(N2));
        assert_eq!(number, 0x2f9e_d5ba % 1_000_000);
    }

    #[test]
    fn keys_from_link_keys() {
        // h6 and h7, of which the key is made
        let key = hex("ec0234a357c8ad05341010a60a397d9b");
        assert_eq!(cmac(&key, &[b"lebr"]), hex("2d9ae102e76dc91ce8d3a9e280b16399"));
        let salt = hex("000000000000000000000000746D7031");
        assert_eq!(cmac(&salt, &[&key]), hex("fb173597c6a3c0ecd2998c2a75a57011"));
        assert_ne!(long_term_key_from(&key, true), long_term_key_from(&key, false));
    }

    /// Appendix A.2 of the service's specification
    #[test]
    fn keys_of_sets() {
        let long_term_key = hex("676e1b9bd448696f061ec622 3ce5ced9");
        let set_key = hex("457d7d0921a1fd22cecd8c86dd72cccd");
        let encrypted = set_key_for(&long_term_key, &set_key);
        assert_eq!(encrypted, hex("170a3835e13524a07e2562 d5f25fd346"));
        assert_eq!(set_key_for(&long_term_key, &encrypted), set_key);
    }

    #[test]
    fn link_keys_from_long_term_keys() {
        let key = hex("368df9bce3264b58bd066c33334fbf64");
        assert_eq!(link_key_from(&key, true), hex("287ad379dca402530a39f1f43047b835"));
        assert_eq!(link_key_from(&key, false), hex("bc1ca4ef633fc1bd0d8230afee388fb0"));
    }

    #[test]
    fn private_addresses() {
        let key = hex("ec0234a357c8ad05341010a60a397d9b");
        assert_eq!(address_hash(&key, hex("708194")), hex("0dfbaa"));
        let address = private_address(&key);
        assert!(address.is_resolvable() && resolves(&key, address));
        assert!(!resolves(&[1; 16], address));
    }

    /// The key pair the specification publishes for debugging
    #[test]
    fn shared_secrets() {
        let secret = hex::<32>("3f49f6d4a3c55f3874c9b3e3d2103f504aff607beb40b7995899b8a6cd3c1abd");
        let debug = KeyPair::from_secret(SecretKey::from_slice(&secret).unwrap());
        assert_eq!(debug.public[..32], hex::<32>(U));
        let other = KeyPair::generate();
        assert_eq!(debug.shared_secret(&other.public), other.shared_secret(&debug.public));
        assert_eq!(debug.shared_secret(&[5; 64]), None);
    }
}

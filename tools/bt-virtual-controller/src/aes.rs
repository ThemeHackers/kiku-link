//! AES-128, one block at a time (FIPS 197), for LE Encrypt and resolvable
//! addresses. Slow and open to timing attacks: nothing here is secret.

type Block = [u8; 16];

/// Multiplies by x in the field of AES
fn double(a: u8) -> u8 {
    a << 1 ^ if a & 0x80 != 0 { 0x1B } else { 0 }
}

fn multiply(a: u8, b: u8) -> u8 {
    let (mut product, mut a) = (0, a);
    for bit in 0..8 {
        if b >> bit & 1 != 0 {
            product ^= a;
        }
        a = double(a);
    }
    product
}

/// The S-box, worked out: the inverse in the field, then the affine map
fn substitute(a: u8) -> u8 {
    // a^254 is the inverse
    let inverse = (0..254).fold(1, |p, _| multiply(p, a));
    (1..5).fold(inverse, |s, n| s ^ inverse.rotate_left(n)) ^ 0x63
}

/// `key` and `block` with the most significant byte first, as in the standard
pub fn encrypt(key: &Block, block: &Block) -> Block {
    let mut round_key = *key;
    let mut state: Block = std::array::from_fn(|i| block[i] ^ key[i]);
    let mut constant = 1;
    for round in 1..=10 {
        // The next round key
        for i in 0..16 {
            round_key[i] ^= match i {
                0..4 => substitute(round_key[12 + (i + 1) % 4]) ^ if i == 0 { constant } else { 0 },
                _ => round_key[i - 4],
            };
        }
        constant = double(constant);
        // SubBytes and ShiftRows: row r of a column comes from r columns on
        state = std::array::from_fn(|i| substitute(state[(i + 4 * (i % 4)) % 16]));
        if round < 10 {
            // MixColumns
            state = std::array::from_fn(|i| {
                let at = |n: usize| state[i / 4 * 4 + (i + n) % 4];
                double(at(0)) ^ double(at(1)) ^ at(1) ^ at(2) ^ at(3)
            });
        }
        state = std::array::from_fn(|i| state[i] ^ round_key[i]);
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FIPS 197, appendix C.1
    #[test]
    fn the_example_of_the_standard() {
        let key = std::array::from_fn(|i| i as u8);
        let block = std::array::from_fn(|i| i as u8 * 0x11);
        let expected = 0x69C4_E0D8_6A7B_0430_D8CD_B780_70B4_C55Au128.to_be_bytes();
        assert_eq!(encrypt(&key, &block), expected);
    }
}

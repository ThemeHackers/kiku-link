//! BD_ADDR as text, most significant byte first (as printed)

/// "XX:XX:XX:XX:XX:XX"
pub fn addr_str(a: &[u8; 6]) -> String {
    a.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Parses "XX:XX:XX:XX:XX:XX" (or with '-')
pub fn parse_addr(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut a = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        // from_str_radix takes a sign too
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        a[i] = u8::from_str_radix(part, 16).ok()?;
    }
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_as_text() {
        let a = [0x00, 0x1A, 0x7D, 0xDA, 0x71, 0x0F];
        assert_eq!(addr_str(&a), "00:1A:7D:DA:71:0F");
        for text in ["00:1A:7D:DA:71:0F", "00-1a-7d-da-71-0f", " 00:1A:7D:DA:71:0F\n"] {
            assert_eq!(parse_addr(text), Some(a), "{text}");
        }
        // Too short or long, no hex digits, a sign for a digit
        for text in
            ["", "00:1A:7D:DA:71", "00:1A:7D:DA:71:0F:00", "0:1A:7D:DA:71:0F", "0G:1A:7D:DA:71:0F", "+0:1A:7D:DA:71:0F"]
        {
            assert_eq!(parse_addr(text), None, "{text}");
        }
    }
}

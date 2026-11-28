// SPDX-License-Identifier: GPL-2.0-or-later
//! Randomness from the OS CSPRNG (`getrandom`). Used for tokens (§2, 32 bytes), dialog ids
//! (§5.3, 128 bits), consent ids, CDP binding names and nonces (§7.1), pairing codes (§8.5) and
//! the rollout seed (§4). Never use a userspace PRNG for any of these.

use std::io;

/// Fill `buf` from the OS CSPRNG.
pub fn try_fill(buf: &mut [u8]) -> io::Result<()> {
    getrandom::fill(buf).map_err(|e| io::Error::other(format!("OS random source unavailable: {e}")))
}

/// `n` random bytes as `2n` lowercase hex digits.
pub fn try_hex(n: usize) -> io::Result<String> {
    let mut buf = vec![0u8; n];
    try_fill(&mut buf)?;
    Ok(hex::encode(buf))
}

/// `N` random bytes.
pub fn try_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut buf = [0u8; N];
    try_fill(&mut buf)?;
    Ok(buf)
}

/// A uniformly random integer in `0..bound` (rejection sampling, no modulo bias); `bound` > 0.
pub fn try_below(bound: u32) -> io::Result<u32> {
    assert!(bound > 0, "bound must be positive");
    let zone = u32::MAX - (u32::MAX % bound);
    loop {
        let v = u32::from_le_bytes(try_bytes::<4>()?);
        if v < zone {
            return Ok(v % bound);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_has_the_right_shape_and_differs() {
        let a = try_hex(16).unwrap();
        let b = try_hex(16).unwrap();
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b);
    }

    #[test]
    fn below_stays_in_range() {
        for _ in 0..1000 {
            assert!(try_below(1_000_000).unwrap() < 1_000_000);
        }
        assert_eq!(try_below(1).unwrap(), 0);
    }
}

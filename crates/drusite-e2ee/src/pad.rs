// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hiding lengths: everything sealed is padded to at least [`MIN_PADDED`] bytes, then with Padmé
//! (Nikitin et al., "Reducing Metadata Leakage from Encrypted Files and Communication with
//! PURBs", 2019), which reveals only O(log log L) bits of a length L, at a cost of at most 12%.

use crate::{Error, Result};

/// The smallest padded length. A one-character edit and a forty-character paste look the same.
pub const MIN_PADDED: usize = 512;

/// The length Padmé pads `len` to.
pub fn padme(len: usize) -> usize {
    if len < 2 {
        return len;
    }
    // E = floor(log2 L), S = floor(log2 E) + 1; keep the top S bits of L, round the rest up.
    let e = usize::BITS - 1 - len.leading_zeros();
    let s = u32::BITS - e.leading_zeros();
    let low = e - s;
    let mask = (1usize << low) - 1;
    (len + mask) & !mask
}

/// The length `len` bytes of content are padded to (before the 4-byte length prefix is counted).
pub fn padded_len(len: usize) -> usize {
    padme((len + 4).max(MIN_PADDED))
}

/// `data` with its length in front and zeros after, to [`padded_len`].
pub fn pad(data: &[u8]) -> Result<Vec<u8>> {
    let len = u32::try_from(data.len()).map_err(|_| Error::TooLarge)?;
    let total = padded_len(data.len());
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    out.resize(total, 0);
    Ok(out)
}

/// The content of something [`pad`] made. The padding must be zeros.
pub fn unpad(padded: &[u8]) -> Result<&[u8]> {
    let (len, rest) = padded
        .split_first_chunk::<4>()
        .ok_or(Error::Format("padded content"))?;
    let len = usize::try_from(u32::from_be_bytes(*len)).map_err(|_| Error::TooLarge)?;
    if len > rest.len() || rest[len..].iter().any(|&b| b != 0) {
        return Err(Error::Format("padded content"));
    }
    Ok(&rest[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padme_matches_the_paper() {
        // Values from the PURBs paper's definition, worked by hand.
        assert_eq!(padme(0), 0);
        assert_eq!(padme(1), 1);
        assert_eq!(padme(9), 10);
        assert_eq!(padme(100), 104);
        assert_eq!(padme(1000), 1024);
        assert_eq!(padme(1025), 1088);
        assert_eq!(padme(65537), 67584);
    }

    #[test]
    fn overhead_is_at_most_twelve_percent() {
        for len in (MIN_PADDED..2_000_000).step_by(997) {
            let p = padme(len);
            assert!(p >= len);
            assert!((p - len) * 100 <= len * 12, "{len} -> {p}");
        }
    }

    #[test]
    fn small_things_look_the_same() {
        assert_eq!(padded_len(1), padded_len(40));
        assert_eq!(padded_len(0), MIN_PADDED);
    }

    #[test]
    fn round_trips_and_refuses_junk() {
        let p = pad(b"hello").unwrap();
        assert_eq!(p.len(), MIN_PADDED);
        assert_eq!(unpad(&p).unwrap(), b"hello");
        let mut bad = p.clone();
        bad[100] = 1;
        assert!(unpad(&bad).is_err());
        assert!(unpad(&[0, 0, 1]).is_err());
        assert!(unpad(&[0, 0, 0, 9, 1]).is_err());
    }
}

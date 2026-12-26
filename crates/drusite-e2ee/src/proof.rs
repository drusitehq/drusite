// SPDX-License-Identifier: AGPL-3.0-or-later

//! Proof that someone who holds a container's key wants its documents readable again
//! (docs/security/e2ee.md §6.6). The server carries it between devices and can't make one: each
//! line is a MAC under a key derived from the container's key at one epoch.
//!
//! ```text
//! format u8 ‖ suite u8 ‖ container [16] ‖ id [16] ‖ count u16
//!   ‖ count × (epoch u32 ‖ MAC [32])
//! ```
//!
//! One line per epoch the maker holds, so a device that missed the latest rotations can check it
//! too. A device goes by the newest epoch it holds and no other: someone removed holds older ones.

use hkdf::hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;

use crate::codec::{Reader, Writer};
use crate::key::derive;
use crate::{FORMAT_V1, Id, Result, SUITE_V1, SymKey, check_version};

const WHAT: &str = "proof that encryption was turned off";
/// The most epochs a proof covers: the newest ones.
pub const MAX_EPOCHS: usize = 256;
/// No proof is longer.
pub const MAX_LEN: usize = 2 + 16 + 16 + 2 + MAX_EPOCHS * 36;

/// What a proof is made and checked with, from `container`'s key at `epoch`. It opens nothing, so a
/// device may keep it when it gives the container's key up (signed out, say).
pub fn proof_key(key: &SymKey, container: &Id, epoch: u32) -> SymKey {
    let mut info = container.to_vec();
    info.extend_from_slice(&epoch.to_be_bytes());
    derive(key.as_bytes(), "drusite decryption proof key v1", &info)
}

fn mac(key: &SymKey, container: &Id, epoch: u32, id: &Id) -> Option<Hmac<Sha256>> {
    let mut m = Hmac::<Sha256>::new_from_slice(key.as_bytes()).ok()?;
    m.update(b"drusite decryption proof v1\0");
    m.update(container);
    m.update(&epoch.to_be_bytes());
    m.update(id);
    Some(m)
}

/// Makes the proof for `container`, whose `keys` are held by epoch. `id` names this time of
/// turning encryption off, so a device can tell it from another.
pub fn prove(container: &Id, id: &Id, keys: &[(u32, SymKey)]) -> Vec<u8> {
    let mut keys: Vec<&(u32, SymKey)> = keys.iter().collect();
    keys.sort_by_key(|(e, _)| std::cmp::Reverse(*e));
    keys.truncate(MAX_EPOCHS);
    let lines: Vec<(u32, Hmac<Sha256>)> = keys
        .into_iter()
        .filter_map(|(e, k)| Some((*e, mac(&proof_key(k, container, *e), container, *e, id)?)))
        .collect();
    let mut w = Writer::new();
    w.u8(FORMAT_V1)
        .u8(SUITE_V1)
        .bytes(container)
        .bytes(id)
        .u16(u16::try_from(lines.len()).unwrap_or(0));
    for (epoch, m) in lines {
        w.u32(epoch).bytes(&m.finalize().into_bytes());
    }
    w.0
}

/// The container a proof is for, without checking it.
pub fn container_of(proof: &[u8]) -> Result<Id> {
    Reader::new(check_version(proof, WHAT)?, WHAT).array()
}

/// Checks a proof with `container`'s [`proof_key`] at `epoch`, the newest one held. Answers its ID,
/// or `None` if it isn't one.
pub fn check(proof: &[u8], container: &Id, epoch: u32, key: &SymKey) -> Option<Id> {
    let mut r = Reader::new(check_version(proof, WHAT).ok()?, WHAT);
    if &r.array::<16>().ok()? != container {
        return None;
    }
    let id: Id = r.array().ok()?;
    let mut good = false;
    for _ in 0..r.u16().ok()? {
        let e = r.u32().ok()?;
        let line: [u8; 32] = r.array().ok()?;
        if e == epoch {
            good |= mac(key, container, epoch, &id)?.verify_slice(&line).is_ok();
        }
    }
    r.finish().ok()?;
    good.then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random<const N: usize>() -> [u8; N] {
        let mut out = [0; N];
        getrandom::fill(&mut out).unwrap();
        out
    }

    #[test]
    fn a_proof_checks_only_with_the_key_the_place_and_the_epoch_it_was_made_for() {
        let (ws, id, elsewhere) = (random(), random(), random());
        let (k1, k2) = (SymKey::from_bytes(random()), SymKey::from_bytes(random()));
        let proof = prove(&ws, &id, &[(1, k1.clone()), (2, k2.clone())]);
        let (k1, k2) = (proof_key(&k1, &ws, 1), proof_key(&k2, &ws, 2));
        assert!(proof.len() <= MAX_LEN);
        assert_eq!(container_of(&proof), Ok(ws));
        assert_eq!(check(&proof, &ws, 2, &k2), Some(id));
        assert_eq!(check(&proof, &ws, 1, &k1), Some(id));
        assert_eq!(check(&proof, &ws, 2, &k1), None);
        assert_eq!(check(&proof, &ws, 3, &k2), None);
        assert_eq!(check(&proof, &elsewhere, 2, &k2), None);
        for i in 0..proof.len() {
            let mut bad = proof.clone();
            bad[i] ^= 1;
            // A changed line for the other epoch doesn't matter to this one.
            if !(proof.len() - 36..proof.len()).contains(&i) {
                assert_eq!(check(&bad, &ws, 2, &k2), None, "byte {i}");
            }
        }
        assert_eq!(check(&proof[..proof.len() - 1], &ws, 2, &k2), None);
    }
}

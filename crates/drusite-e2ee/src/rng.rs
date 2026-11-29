// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where random bytes come from: the operating system, or (for the golden test vectors only) a
//! deterministic stream.

use std::convert::Infallible;

use crate::{Error, Result};

/// A source of random bytes. Every function that needs randomness takes one, so the test vectors
/// can be reproduced exactly.
pub trait Random {
    fn fill(&mut self, buf: &mut [u8]) -> Result<()>;
}

/// The operating system's random number generator (the browser's `crypto.getRandomValues` in
/// wasm).
#[derive(Debug, Clone, Copy, Default)]
pub struct OsRandom;

impl Random for OsRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        getrandom::fill(buf).map_err(|_| Error::Random)
    }
}

/// The deterministic stream the golden test vectors are made with: BLAKE3's output stream keyed
/// by a label. **Not random.** Only built with the `vectors` feature, which nothing that ships
/// turns on.
#[cfg(feature = "vectors")]
#[derive(Debug)]
pub struct Deterministic(blake3::OutputReader);

#[cfg(feature = "vectors")]
impl Deterministic {
    pub fn new(label: &str) -> Self {
        Self(
            blake3::Hasher::new_derive_key("drusite-e2ee test vectors v1")
                .update(label.as_bytes())
                .finalize_xof(),
        )
    }
}

#[cfg(feature = "vectors")]
impl Random for Deterministic {
    fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        self.0.fill(buf);
        Ok(())
    }
}

/// [`Random`] as the `rand_core` generator HPKE takes.
///
/// HPKE needs an infallible generator. If the operating system's generator fails in the middle
/// of an encapsulation, this panics, as `hpke`'s own `single_shot_seal` does: there is no safe
/// way to go on without randomness.
pub(crate) struct HpkeRng<'a, R: Random + ?Sized>(pub(crate) &'a mut R);

impl<R: Random + ?Sized> rand_core::TryRng for HpkeRng<'_, R> {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> std::result::Result<u32, Infallible> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    fn try_next_u64(&mut self) -> std::result::Result<u64, Infallible> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    #[allow(clippy::panic)]
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> std::result::Result<(), Infallible> {
        if self.0.fill(dst).is_err() {
            panic!("the system's random number generator failed during key encapsulation");
        }
        Ok(())
    }
}

impl<R: Random + ?Sized> rand_core::TryCryptoRng for HpkeRng<'_, R> {}

/// `N` random bytes, wiped when dropped.
pub(crate) fn bytes<const N: usize>(rng: &mut impl Random) -> Result<zeroize::Zeroizing<[u8; N]>> {
    let mut out = zeroize::Zeroizing::new([0u8; N]);
    rng.fill(out.as_mut())?;
    Ok(out)
}

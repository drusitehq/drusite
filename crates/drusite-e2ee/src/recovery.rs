// SPDX-License-Identifier: AGPL-3.0-or-later

//! The recovery key (§3.2 of the plan): 32 random bytes, written as 24 words from the BIP-39
//! English list, whose last word carries a checksum. The bytes are the seed of an encryption key
//! pair; the public half is stored with the account, so any device can wrap a new root key to it
//! without knowing the words.

use std::fmt;

use bip39::{Language, Mnemonic};
use zeroize::Zeroizing;

use crate::identity::EncryptionKeyPair;
use crate::key::derive;
use crate::rng::{self, Random};
use crate::{Error, Result};

pub const WORDS: usize = 24;

#[derive(Clone)]
pub struct RecoveryKey(Zeroizing<[u8; 32]>);

impl RecoveryKey {
    pub fn generate(rng: &mut impl Random) -> Result<Self> {
        Ok(Self(rng::bytes::<32>(rng)?))
    }

    /// The 24 words, separated by single spaces.
    pub fn words(&self) -> Zeroizing<String> {
        // 32 bytes is always valid BIP-39 entropy.
        #[allow(clippy::expect_used)]
        let m = Mnemonic::from_entropy_in(Language::English, self.0.as_ref())
            .expect("32 bytes is valid entropy");
        Zeroizing::new(m.words().collect::<Vec<_>>().join(" "))
    }

    /// The key from its words: any case, any whitespace between them.
    pub fn from_words(words: &str) -> Result<Self> {
        let normal = Zeroizing::new(
            words
                .split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
                .join(" "),
        );
        if normal.split(' ').count() != WORDS {
            return Err(Error::Words);
        }
        let m =
            Mnemonic::parse_in_normalized(Language::English, &normal).map_err(|_| Error::Words)?;
        let entropy = Zeroizing::new(m.to_entropy());
        let arr: [u8; 32] = entropy.as_slice().try_into().map_err(|_| Error::Words)?;
        Ok(Self(Zeroizing::new(arr)))
    }

    /// Whether `word` is on the list, so a mistyped word is caught as it's typed.
    pub fn is_word(word: &str) -> bool {
        Language::English.find_word(&word.to_lowercase()).is_some()
    }

    /// The key pair the root key is wrapped to.
    pub fn key_pair(&self) -> EncryptionKeyPair {
        let seed = derive(self.0.as_ref(), "drusite recovery key v1", b"");
        EncryptionKeyPair::from_seed(seed.as_bytes())
    }
}

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(…)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsRandom;

    #[test]
    fn words_round_trip_with_any_spacing_and_case() {
        let k = RecoveryKey::generate(&mut OsRandom).unwrap();
        let words = k.words();
        assert_eq!(words.split(' ').count(), WORDS);
        let messy = format!("  {}\n", words.to_uppercase().replace(' ', "\t "));
        let back = RecoveryKey::from_words(&messy).unwrap();
        assert_eq!(back.key_pair().public(), k.key_pair().public());
    }

    #[test]
    fn a_wrong_word_or_count_is_refused() {
        let k = RecoveryKey::generate(&mut OsRandom).unwrap();
        let words = k.words();
        let mut list: Vec<&str> = words.split(' ').collect();
        let swapped = if list[3] == "abandon" {
            "ability"
        } else {
            "abandon"
        };
        list[3] = swapped;
        // A different valid word almost always breaks the checksum.
        let changed = list.join(" ");
        if let Ok(other) = RecoveryKey::from_words(&changed) {
            assert_ne!(other.key_pair().public(), k.key_pair().public());
        }
        assert!(RecoveryKey::from_words(&list[..23].join(" ")).is_err());
        assert!(RecoveryKey::from_words("not words at all").is_err());
        assert!(RecoveryKey::is_word("Abandon"));
        assert!(!RecoveryKey::is_word("abandonn"));
    }
}

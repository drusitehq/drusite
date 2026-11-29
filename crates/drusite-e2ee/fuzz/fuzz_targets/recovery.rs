// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any text as recovery words.

#![no_main]

use drusite_e2ee::recovery::RecoveryKey;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = RecoveryKey::from_words(text);
        for w in text.split_whitespace().take(30) {
            let _ = RecoveryKey::is_word(w);
        }
    }
});

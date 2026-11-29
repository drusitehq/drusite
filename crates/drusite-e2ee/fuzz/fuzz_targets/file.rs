// SPDX-License-Identifier: AGPL-3.0-or-later

//! Any bytes as a sealed file, whole or chunk by chunk.

#![no_main]

use drusite_e2ee::SymKey;
use drusite_e2ee::file::{SealedFile, open_file};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let key = SymKey::from_bytes([7; 32]);
    let _ = open_file(&key, &[1; 16], data);
    if let Ok(head) = SealedFile::open_head(&key, &[1; 16], data) {
        for i in 0..head.chunk_count().min(4) {
            let r = head.chunk_range(i);
            if let Some(chunk) = data.get(r) {
                let _ = head.open_chunk(&key, &[1; 16], i, chunk);
            }
        }
    }
});

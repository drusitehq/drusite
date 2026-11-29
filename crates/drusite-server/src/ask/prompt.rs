// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the chat model is sent, and what is kept of what it says: shared with the devices, which
//! build it themselves in end-to-end encrypted workspaces (`drusite_model::ask`).

pub use drusite_ai::Thoughts;
pub use drusite_model::ask::{Source, cited, question, system, without_citations};

/// A random element name for one question's sources.
pub fn random_tag() -> String {
    let mut bytes = [0u8; 6];
    // On failure the name is still unusual enough; it's defence in depth.
    let _ = getrandom::fill(&mut bytes);
    drusite_model::ask::tag_from(bytes)
}

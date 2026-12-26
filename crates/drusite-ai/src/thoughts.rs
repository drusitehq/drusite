// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reasoning held back from a streamed answer.

/// Takes the model's streamed text and holds back reasoning: some self-hosted models (Qwen,
/// DeepSeek and others behind vLLM or SGLang) start the answer with their thinking between
/// `<think>` and `</think>`. (Servers that split reasoning out send it in a field that isn't
/// read at all.)
#[derive(Debug, Default)]
pub struct Thoughts {
    pending: String,
    /// How much of the start of `pending` is known to be whitespace, before the answer starts.
    blank: usize,
    state: ThoughtState,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum ThoughtState {
    /// Nothing but whitespace yet.
    #[default]
    Start,
    Thinking,
    Answer,
}

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

impl Thoughts {
    /// The part of `chunk` that is answer, as far as can be told yet.
    pub fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        loop {
            match self.state {
                ThoughtState::Start => {
                    let trimmed = self.pending[self.blank..].trim_start();
                    self.blank = self.pending.len() - trimmed.len();
                    if trimmed.is_empty() || (OPEN.starts_with(trimmed) && trimmed != OPEN) {
                        return String::new(); // could still become <think>
                    }
                    if trimmed.starts_with(OPEN) {
                        self.pending.drain(..self.blank + OPEN.len());
                        self.state = ThoughtState::Thinking;
                    } else {
                        self.state = ThoughtState::Answer;
                    }
                }
                ThoughtState::Thinking => {
                    if let Some(at) = self.pending.find(CLOSE) {
                        self.pending.drain(..at + CLOSE.len());
                        // The answer usually starts after a blank line.
                        let lead = self.pending.len() - self.pending.trim_start().len();
                        self.pending.drain(..lead);
                        self.state = ThoughtState::Answer;
                        continue;
                    }
                    let keep = partial_suffix(&self.pending, CLOSE);
                    let cut = self.pending.len() - keep;
                    self.pending.drain(..cut);
                    return String::new();
                }
                ThoughtState::Answer => return std::mem::take(&mut self.pending),
            }
        }
    }

    /// Whatever is left once the stream ends.
    pub fn finish(&mut self) -> String {
        if self.state == ThoughtState::Thinking {
            self.pending.clear();
        }
        std::mem::take(&mut self.pending)
    }
}

/// How many bytes at the end of `s` could begin `tag`.
fn partial_suffix(s: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&n| {
            s.len() >= n && s.is_char_boundary(s.len() - n) && tag.starts_with(&s[s.len() - n..])
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&str]) -> String {
        let mut t = Thoughts::default();
        let mut out: String = chunks.iter().map(|c| t.push(c)).collect();
        out.push_str(&t.finish());
        out
    }

    #[test]
    fn blank_beginnings_are_kept_and_read_once() {
        assert_eq!(run(&[" ", "\n", " ", "Yes"]), " \n Yes");
        assert_eq!(run(&[" ", "\n", " <th", "ink>x</think>", "Yes"]), "Yes");
        let mut t = Thoughts::default();
        let start = std::time::Instant::now();
        // Looked through from the start for each, these take hours.
        for _ in 0..2_000_000 {
            assert_eq!(t.push(" "), "");
        }
        assert!(start.elapsed().as_secs() < 30);
        assert_eq!(t.push("ok").len(), 2_000_002);
    }

    #[test]
    fn thinking_is_held_back_however_it_is_split() {
        assert_eq!(run(&["<think>hmm</think>Answer [1]"]), "Answer [1]");
        assert_eq!(run(&["<th", "ink>a", "b</th", "ink>\n\nYes"]), "Yes");
        assert_eq!(run(&["  <think>x</think>ok"]), "ok");
        assert_eq!(
            run(&["Plain answer, ", "no tags."]),
            "Plain answer, no tags."
        );
        assert_eq!(run(&["<think>never closed"]), "");
        assert_eq!(run(&["a < b and </t"]), "a < b and </t");
        // After the answer started, a closing tag is just text.
        assert_eq!(
            run(&["Use ", "</think> literally"]),
            "Use </think> literally"
        );
    }
}

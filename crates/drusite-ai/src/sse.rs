// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-sent events, the format every vendor streams chats in.
//!
//! Only what chats need: `event:` and `data:` fields, comments (OpenRouter sends
//! `: OPENROUTER PROCESSING` while it waits) ignored, any line ending, events split across
//! chunks anywhere, even inside a UTF-8 character.
//!
//! What sends them may be anything a person gave the address of, so an event has a largest size,
//! and each byte is looked at once however the bytes arrive.

use crate::AiError;

/// The largest event, in bytes: the whole answer in one piece, from a server that doesn't stream,
/// is far smaller.
const MAX_EVENT: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub(crate) struct Decoder {
    /// The line that hasn't ended yet.
    buf: Vec<u8>,
    event: Option<String>,
    data: Option<String>,
    /// The previous chunk ended in `\r`: a `\n` starting this one belongs to it.
    after_cr: bool,
}

impl Decoder {
    /// Takes the next bytes; returns the events they complete, or an error once one is too large.
    pub(crate) fn push(&mut self, mut chunk: &[u8]) -> Result<Vec<SseEvent>, AiError> {
        if self.after_cr && chunk.first() == Some(&b'\n') {
            chunk = &chunk[1..];
        }
        self.after_cr = false;
        let mut out = Vec::new();
        while let Some(end) = chunk.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            self.keep(&chunk[..end])?;
            let next = match chunk[end..] {
                [b'\r', b'\n', ..] => end + 2,
                [b'\r'] => {
                    self.after_cr = true;
                    end + 1
                }
                _ => end + 1,
            };
            chunk = &chunk[next..];
            let line = std::mem::take(&mut self.buf);
            if let Some(event) = self.line(&String::from_utf8_lossy(&line)) {
                out.push(event);
            }
        }
        self.keep(chunk)?;
        Ok(out)
    }

    /// Adds to the line that hasn't ended yet, if the event it's part of isn't too large.
    fn keep(&mut self, bytes: &[u8]) -> Result<(), AiError> {
        let held = self.buf.len() + self.data.as_ref().map_or(0, String::len);
        if held + bytes.len() > MAX_EVENT {
            return Err(AiError::Malformed(
                "a piece of the answer is far too long".to_owned(),
            ));
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// The stream ended: an event without its closing blank line still counts.
    pub(crate) fn finish(&mut self) -> Option<SseEvent> {
        let rest = std::mem::take(&mut self.buf);
        if !rest.is_empty() {
            let line = String::from_utf8_lossy(&rest).into_owned();
            if let Some(event) = self.line(&line) {
                return Some(event);
            }
        }
        self.line("")
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            let data = self.data.take()?;
            return Some(SseEvent {
                event: self.event.take(),
                data,
            });
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut d = Decoder::default();
        let mut out: Vec<_> = chunks.iter().flat_map(|c| d.push(c).unwrap()).collect();
        out.extend(d.finish());
        out
    }

    fn ev(event: Option<&str>, data: &str) -> SseEvent {
        SseEvent {
            event: event.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn a_line_that_never_ends_is_refused_without_reading_it_again() {
        let mut d = Decoder::default();
        d.push(b"data: ").unwrap();
        // Tiny pieces of a large line: read again from its start for each, this takes hours.
        let start = std::time::Instant::now();
        let taken = (0..MAX_EVENT).take_while(|_| d.push(b"xx").is_ok()).count();
        assert!(
            2 * taken <= MAX_EVENT && 2 * taken > MAX_EVENT / 2,
            "{taken}"
        );
        assert!(start.elapsed().as_secs() < 30);
        // Nor does an event of many lines grow without end.
        let mut d = Decoder::default();
        let line = format!("data: {}\n", "x".repeat(1000));
        assert!((0..MAX_EVENT).any(|_| d.push(line.as_bytes()).is_err()));
    }

    #[test]
    fn splits_events_however_the_bytes_arrive() {
        let text = "event: a\ndata: {\"x\":1}\n\n: comment\n\ndata: one\ndata: two\n\ndata:é\n\n";
        let want = vec![
            ev(Some("a"), "{\"x\":1}"),
            ev(None, "one\ntwo"),
            ev(None, "é"),
        ];
        assert_eq!(all(&[text.as_bytes()]), want);
        // Every split point, including inside "é".
        let bytes = text.as_bytes();
        for cut in 0..bytes.len() {
            assert_eq!(all(&[&bytes[..cut], &bytes[cut..]]), want, "cut at {cut}");
        }
        // CRLF and lone CR line endings, a CRLF split between chunks.
        assert_eq!(
            all(&[b"data: a\r", b"\n\r\ndata: b\r\r"]),
            vec![ev(None, "a"), ev(None, "b")]
        );
        // No closing blank line.
        assert_eq!(all(&[b"data: [DONE]"]), vec![ev(None, "[DONE]")]);
    }
}

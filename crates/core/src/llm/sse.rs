/// Minimal incremental Server-Sent-Events line decoder.
///
/// Feeds raw text chunks as they arrive over the wire. Consecutive `data:`
/// lines belonging to one event are joined with `\n` (per the SSE spec) and
/// the joined payload is handed back once the blank line that ends the
/// event is seen, or once the current `feed` call runs out of buffered
/// lines, so a lone data line that never gets an explicit trailing blank
/// line in the same read is not held back forever. Lines split mid-line
/// across chunks are buffered until the newline shows up; blank lines with
/// nothing pending and `:`-prefixed keep-alive comments are swallowed.
/// `finish()` flushes whatever is left over, including a trailing line that
/// never got its terminating newline, once the connection ends.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buf: String,
    pending: Option<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, chunk: &str) -> Vec<String> {
        self.buf.push_str(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=pos).collect();
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if let Some(data) = self.pending.take() {
                    out.push(data);
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            self.append_data_line(line);
        }
        if let Some(data) = self.pending.take() {
            out.push(data);
        }
        out
    }

    fn append_data_line(&mut self, line: &str) {
        let Some(data) = line.strip_prefix("data:") else {
            return;
        };
        let data = data.strip_prefix(' ').unwrap_or(data);
        match &mut self.pending {
            Some(existing) => {
                existing.push('\n');
                existing.push_str(data);
            }
            None => self.pending = Some(data.to_string()),
        }
    }

    /// Flushes whatever is left over once the underlying byte stream has
    /// ended: a pending event plus a final unterminated line, if any.
    pub fn finish(&mut self) -> Option<String> {
        if !self.buf.is_empty() {
            let trailing = std::mem::take(&mut self.buf);
            let trailing = trailing.trim_end_matches(['\n', '\r']);
            if !trailing.is_empty() && !trailing.starts_with(':') {
                self.append_data_line(trailing);
            }
        }
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_complete_event() {
        let mut dec = SseDecoder::new();
        let out = dec.feed("data: {\"a\":1}\n\n");
        assert_eq!(out, vec!["{\"a\":1}".to_string()]);
    }

    #[test]
    fn buffers_lines_split_across_chunks() {
        let mut dec = SseDecoder::new();
        assert!(dec.feed("data: {\"a\"").is_empty());
        let out = dec.feed(":1}\n");
        assert_eq!(out, vec!["{\"a\":1}".to_string()]);
    }

    #[test]
    fn ignores_keep_alive_comments_and_blank_lines() {
        let mut dec = SseDecoder::new();
        let out = dec.feed(": keep-alive\n\ndata: hi\n\n");
        assert_eq!(out, vec!["hi".to_string()]);
    }

    #[test]
    fn handles_done_marker() {
        let mut dec = SseDecoder::new();
        let out = dec.feed("data: [DONE]\n\n");
        assert_eq!(out, vec!["[DONE]".to_string()]);
    }

    #[test]
    fn handles_multiple_events_in_one_chunk() {
        let mut dec = SseDecoder::new();
        let out = dec.feed("data: one\n\ndata: two\n\n");
        assert_eq!(out, vec!["one".to_string(), "two".to_string()]);
    }

    #[test]
    fn handles_crlf_line_endings() {
        let mut dec = SseDecoder::new();
        let out = dec.feed("data: hi\r\n\r\n");
        assert_eq!(out, vec!["hi".to_string()]);
    }

    #[test]
    fn joins_consecutive_data_lines_with_newline() {
        let mut dec = SseDecoder::new();
        let out = dec.feed("data: line1\ndata: line2\n\n");
        assert_eq!(out, vec!["line1\nline2".to_string()]);
    }

    #[test]
    fn finish_flushes_pending_event_without_trailing_blank_line() {
        let mut dec = SseDecoder::new();
        assert!(dec.feed("data: partial").is_empty());
        assert_eq!(dec.finish(), Some("partial".to_string()));
        // draining again yields nothing: the pending event is gone.
        assert_eq!(dec.finish(), None);
    }

    #[test]
    fn finish_is_none_when_nothing_pending() {
        let mut dec = SseDecoder::new();
        let _ = dec.feed("data: hi\n\n");
        assert_eq!(dec.finish(), None);
    }
}

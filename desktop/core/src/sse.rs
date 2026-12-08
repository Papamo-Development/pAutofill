//! Incremental splitting of byte streams into server-sent event frames and NDJSON lines.

/// Collects bytes and returns complete server-sent event frames (the text before a blank line,
/// `\r?\n\r?\n`), as the extension's reader does.
#[derive(Debug, Default)]
pub struct Frames {
    buffer: Vec<u8>,
}

/// The buffer grew past its limit without a complete frame or line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the stream sent an oversized frame")]
pub struct Oversized;

fn boundary(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < bytes.len() {
        let first = match bytes[i..] {
            [b'\n', ..] => 1,
            [b'\r', b'\n', ..] => 2,
            _ => {
                i += 1;
                continue;
            }
        };
        let second = match bytes[i + first..] {
            [b'\n', ..] => 1,
            [b'\r', b'\n', ..] => 2,
            _ => {
                i += 1;
                continue;
            }
        };
        return Some((i, first + second));
    }
    None
}

impl Frames {
    /// Adds a chunk and returns the frames it completed. Fails once more than `limit` UTF-16
    /// units are pending, like the extension's `buffer.length` check.
    pub fn push(&mut self, chunk: &[u8], limit: usize) -> Result<Vec<String>, Oversized> {
        self.buffer.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some((at, len)) = boundary(&self.buffer) {
            frames.push(String::from_utf8_lossy(&self.buffer[..at]).into_owned());
            self.buffer.drain(..at + len);
        }
        if String::from_utf8_lossy(&self.buffer).encode_utf16().count() > limit {
            return Err(Oversized);
        }
        Ok(frames)
    }
}

/// Collects bytes and returns complete non-empty lines split on `\n`.
#[derive(Debug, Default)]
pub struct Lines {
    buffer: Vec<u8>,
}

impl Lines {
    /// Adds a chunk and returns the non-empty lines it completed. Bare `\n` keepalives are
    /// skipped. Fails once more than `limit` UTF-16 units are pending.
    pub fn push(&mut self, chunk: &[u8], limit: usize) -> Result<Vec<String>, Oversized> {
        self.buffer.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(at) = self.buffer.iter().position(|&b| b == b'\n') {
            if at > 0 {
                lines.push(String::from_utf8_lossy(&self.buffer[..at]).into_owned());
            }
            self.buffer.drain(..=at);
        }
        if String::from_utf8_lossy(&self.buffer).encode_utf16().count() > limit {
            return Err(Oversized);
        }
        Ok(lines)
    }
}

/// The lines of a frame. JavaScript's multiline `^` and `$` treat `\n`, `\r`, U+2028 and U+2029
/// as line ends.
pub(crate) fn frame_lines(frame: &str) -> impl Iterator<Item = &str> {
    frame.split(['\n', '\r', '\u{2028}', '\u{2029}'])
}

/// The value of the first `event:` line in a frame, with the spaces after the colon removed.
pub(crate) fn event_name(frame: &str) -> Option<&str> {
    frame_lines(frame).find_map(|line| {
        line.strip_prefix("event:")
            .map(|v| v.trim_start_matches(' '))
    })
}

/// The `data:` lines of a frame joined with `\n`, per the SSE specification.
pub(crate) fn event_data(frame: &str) -> Option<String> {
    let mut data: Option<String> = None;
    for line in frame.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if let Some(value) = line.strip_prefix("data:") {
            let value = value.strip_prefix(' ').unwrap_or(value);
            match &mut data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => data = Some(value.to_owned()),
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_on_blank_lines_across_chunks() {
        let mut f = Frames::default();
        assert_eq!(
            f.push(b"event: ready\n", 4096).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(f.push(b"\nevent: arr", 4096).unwrap(), vec!["event: ready"]);
        assert_eq!(
            f.push(b"ival\r\n\r\n:ping\n\r\n", 4096).unwrap(),
            vec!["event: arrival", ":ping"]
        );
        assert_eq!(f.push(&[b'x'; 4097], 4096), Err(Oversized));
    }

    #[test]
    fn lines_skip_keepalives() {
        let mut l = Lines::default();
        assert_eq!(l.push(b"\n\n{\"a\"", 16384).unwrap(), Vec::<String>::new());
        assert_eq!(l.push(b":1}\n\n", 16384).unwrap(), vec!["{\"a\":1}"]);
        assert_eq!(l.push(&vec![b'x'; 16385], 16384), Err(Oversized));
    }

    #[test]
    fn data_lines_join() {
        assert_eq!(
            event_data("event: x\ndata: a\ndata:b").as_deref(),
            Some("a\nb")
        );
        assert_eq!(event_data("event: x"), None);
        assert_eq!(event_name("id: 1\revent:   ready"), Some("ready"));
    }
}

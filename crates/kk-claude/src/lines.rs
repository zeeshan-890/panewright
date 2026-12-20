use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    /// The line was longer than the limit. Its content was discarded up to the newline.
    TooLong,
}

/// Reads one line without its newline. Returns `None` at the end of the stream.
/// Memory use is bounded by `max` however long the line is.
pub async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<Option<Line>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(match (too_long, line.is_empty()) {
                (true, _) => Some(Line::TooLong),
                (false, true) => None,
                (false, false) => Some(Line::Text(line)),
            });
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let part = chunk.get(..end.unwrap_or(chunk.len())).unwrap_or_default();
        if line.len() + part.len() > max {
            too_long = true;
            line = Vec::new();
        }
        if !too_long {
            line.extend_from_slice(part);
        }
        let used = part.len() + usize::from(end.is_some());
        reader.consume(used);
        if end.is_some() {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(if too_long { Line::TooLong } else { Line::Text(line) }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn splits_limits_and_recovers() {
        let data: &[u8] = b"one\r\n\n0123456789\nlast";
        // A 4-byte buffer forces lines to arrive in several chunks.
        let mut reader = BufReader::with_capacity(4, data);
        let mut seen = Vec::new();
        while let Some(line) = read_line(&mut reader, 8).await.unwrap() {
            seen.push(line);
        }
        assert_eq!(
            seen,
            [
                Line::Text(b"one".to_vec()),
                Line::Text(Vec::new()),
                Line::TooLong,
                Line::Text(b"last".to_vec())
            ]
        );
    }
}

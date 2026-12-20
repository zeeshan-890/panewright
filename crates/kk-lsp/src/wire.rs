//! Messages with a `Content-Length` header, as language servers and debuggers send them.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The answer with all references in a large project can be some megabytes.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
const MAX_HEADER: u64 = 8 * 1024;
/// Reading a larger text would hold up a worker.
const LARGE: usize = 256 * 1024;

fn damaged(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// Reads one message, or `None` at the end.
pub async fn read_message<R: AsyncBufRead + Unpin>(from: &mut R) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let count = (&mut *from).take(MAX_HEADER).read_until(b'\n', &mut line).await?;
        if count == 0 {
            return Ok(None);
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        // Some servers print a stray line before they start; it has no length.
        if line.is_empty() && length.is_some() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.filter(|length| *length <= MAX_MESSAGE);
    let mut body = vec![0; length.ok_or_else(|| damaged("the length is missing or too large"))?];
    from.read_exact(&mut body).await?;
    let parse = move || serde_json::from_slice(&body).map_err(|_| damaged("it is not JSON"));
    let message = if length > Some(LARGE) {
        tokio::task::spawn_blocking(parse).await.map_err(io::Error::other)??
    } else {
        parse()?
    };
    Ok(Some(message))
}

pub async fn write_message<W: AsyncWrite + Unpin>(to: &mut W, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    let mut all = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    all.extend_from_slice(body.as_bytes());
    to.write_all(&all).await?;
    to.flush().await
}

/// `C:\a b\c.ts` as `file:///C:/a%20b/c.ts`.
pub fn to_uri(path: &Path) -> String {
    let mut uri = String::from("file:///");
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        if byte.is_ascii_alphanumeric() || b"/:-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// The other way round. Servers write the same file in different ways, such as `c%3A`.
pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:///")?.as_bytes();
    let mut bytes = Vec::with_capacity(rest.len());
    let mut at = 0;
    while let Some(byte) = rest.get(at) {
        let code = rest.get(at + 1..at + 3).and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(code) if *byte == b'%' => {
                bytes.push(code);
                at += 3;
            }
            _ => {
                bytes.push(*byte);
                at += 1;
            }
        }
    }
    let mut path = String::from_utf8(bytes).ok()?.replace('/', "\\");
    if path.get(1..2) == Some(":")
        && let Some(drive) = path.get_mut(0..1)
    {
        drive.make_ascii_uppercase();
    }
    Some(path.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn messages_survive_the_way_and_stray_lines() {
        let mut bytes = b"Starting up...\n\n".to_vec();
        let message = serde_json::json!({"text": "سلام"});
        write_message(&mut bytes, &message).await.unwrap();
        bytes.extend(b"content-length: 2\r\nContent-Type: x\r\n\r\n{}");
        let mut from = BufReader::new(bytes.as_slice());
        assert_eq!(read_message(&mut from).await.unwrap(), Some(message));
        assert_eq!(read_message(&mut from).await.unwrap(), Some(serde_json::json!({})));
        assert_eq!(read_message(&mut from).await.unwrap(), None);
        let mut huge = BufReader::new(b"Content-Length: 99999999999\r\n\r\n".as_slice());
        assert!(read_message(&mut huge).await.is_err());
    }

    #[test]
    fn paths_and_addresses() {
        let path = Path::new("C:\\a b\\ü[1]#.ts");
        assert_eq!(to_uri(path), "file:///C:/a%20b/%C3%BC%5B1%5D%23.ts");
        assert_eq!(from_uri(&to_uri(path)).unwrap(), path);
        assert_eq!(from_uri("file:///c%3A/x/100%.ts").unwrap(), Path::new("C:\\x\\100%.ts"));
        assert_eq!(from_uri("untitled:x"), None);
    }
}

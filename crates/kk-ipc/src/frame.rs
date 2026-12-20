use std::io;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Large enough for several pasted images in one message.
pub const MAX_FRAME: usize = 48 * 1024 * 1024;

const JSON: u8 = 1;
/// Output of a terminal, as `terminal_output` lays it out.
const RAW: u8 = 2;

/// What a frame holds.
#[derive(Debug)]
pub enum Frame<T> {
    Message(T),
    Raw(Vec<u8>),
}

/// Lays out a piece of terminal output: `[u32 terminal][u32 flags][u64 end][bytes]`. Flag 1 says
/// to clear the terminal first, flag 2 that a window has seen this part before.
pub fn terminal_output(terminal: u32, reset: bool, old: bool, end: u64, bytes: &[u8]) -> Vec<u8> {
    let flags = u32::from(reset) | (u32::from(old) << 1);
    let mut payload = Vec::with_capacity(bytes.len() + 16);
    payload.extend(terminal.to_le_bytes());
    payload.extend(flags.to_le_bytes());
    payload.extend(end.to_le_bytes());
    payload.extend(bytes);
    payload
}

/// Writes `[u32 length][u8 kind][payload]`.
pub async fn write_frame<W, T>(writer: &mut W, message: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let mut frame = vec![0, 0, 0, 0, JSON];
    serde_json::to_writer(&mut frame, message)?;
    send(writer, frame).await
}

pub async fn write_raw<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> io::Result<()> {
    let mut frame = vec![0, 0, 0, 0, RAW];
    frame.extend(bytes);
    send(writer, frame).await
}

/// Fills in the length of a frame and sends it.
async fn send<W: AsyncWrite + Unpin>(writer: &mut W, mut frame: Vec<u8>) -> io::Result<()> {
    let length = frame.len() - 5;
    if length > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message is too large"));
    }
    for (slot, byte) in frame.iter_mut().zip((length as u32).to_le_bytes()) {
        *slot = byte;
    }
    writer.write_all(&frame).await?;
    writer.flush().await
}

/// Reads one message. Any error means the connection cannot be used further.
/// Not safe to cancel: use it in a task of its own.
pub async fn read_frame<R, T>(reader: &mut R) -> io::Result<T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    match read_any(reader).await? {
        Frame::Message(message) => Ok(message),
        Frame::Raw(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected frame")),
    }
}

/// Like `read_frame`, for the side that also receives terminal output.
pub async fn read_any<R, T>(reader: &mut R) -> io::Result<Frame<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let length = reader.read_u32_le().await? as usize;
    let kind = reader.read_u8().await?;
    if length > MAX_FRAME || !matches!(kind, JSON | RAW) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected frame"));
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).await?;
    if kind == RAW {
        return Ok(Frame::Raw(payload));
    }
    Ok(Frame::Message(serde_json::from_slice(&payload)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Call, FromHost, ToHost};
    use serde_json::json;

    #[tokio::test]
    async fn frames_round_trip() {
        let (mut left, mut right) = tokio::io::duplex(1 << 16);
        let call = Call::Earlier { session: "s".into(), before: 7 };
        write_frame(&mut left, &ToHost::Call { id: 3, call }).await.unwrap();
        let message: ToHost = read_frame(&mut right).await.unwrap();
        assert!(matches!(message, ToHost::Call { id: 3, call: Call::Earlier { before: 7, .. } }));
        let reply = FromHost::Reply { id: 3, result: Err("no".into()) };
        write_frame(&mut right, &reply).await.unwrap();
        assert!(matches!(
            read_frame(&mut left).await.unwrap(),
            FromHost::Reply { id: 3, result: Err(_) }
        ));
    }

    #[tokio::test]
    async fn terminal_output_keeps_its_bytes() {
        let (mut left, mut right) = tokio::io::duplex(1 << 16);
        let payload = terminal_output(7, true, false, 1 << 40, b"\x1b[31m\xff");
        write_raw(&mut left, &payload).await.unwrap();
        let Frame::Raw(bytes) = read_any::<_, FromHost>(&mut right).await.unwrap() else {
            panic!("expected output");
        };
        assert_eq!(bytes[..8], [7, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(bytes[8..16], (1u64 << 40).to_le_bytes());
        assert_eq!(&bytes[16..], b"\x1b[31m\xff");
    }

    #[tokio::test]
    async fn oversized_and_foreign_frames_are_refused() {
        let mut huge: &[u8] = &[0xff, 0xff, 0xff, 0xff, JSON, 0];
        assert!(read_frame::<_, ToHost>(&mut huge).await.is_err());
        let mut foreign: &[u8] = &[1, 0, 0, 0, 9, 0];
        assert!(read_frame::<_, ToHost>(&mut foreign).await.is_err());
    }

    #[test]
    fn calls_have_the_shape_the_window_sends() {
        let call: Call =
            serde_json::from_value(json!({"call": "openSession", "project": "p", "saved": null}))
                .unwrap();
        assert!(matches!(call, Call::OpenSession { saved: None, .. }));
    }
}

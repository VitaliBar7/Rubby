//! Length-prefixed JSON frames: `u32le length | payload`.

use std::io::{Read, Write};

use crate::messages::{Envelope, PROTOCOL_VERSION};

/// Hard cap so a corrupt length cannot allocate unbounded memory.
pub const MAX_FRAME_LEN: u32 = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum FrameError {
    Io(std::io::Error),
    TooLarge(u32),
    Truncated,
    Version { got: u16, expected: u16 },
    Json(serde_json::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "frame I/O error: {err}"),
            Self::TooLarge(len) => write!(f, "frame length {len} exceeds {MAX_FRAME_LEN}"),
            Self::Truncated => write!(f, "truncated frame"),
            Self::Version { got, expected } => {
                write!(f, "unsupported protocol version {got}, expected {expected}")
            }
            Self::Json(err) => write!(f, "frame JSON error: {err}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<std::io::Error> for FrameError {
    fn from(err: std::io::Error) -> Self {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(err)
        }
    }
}

pub fn encode_frame(envelope: &Envelope) -> Result<Vec<u8>, FrameError> {
    let payload = serde_json::to_vec(envelope).map_err(FrameError::Json)?;
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLarge(u32::MAX))?;
    if len > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(len));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Envelope, FrameError> {
    if bytes.len() < 4 {
        return Err(FrameError::Truncated);
    }
    let len = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    if len > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(len));
    }
    let end = 4 + len as usize;
    if bytes.len() < end {
        return Err(FrameError::Truncated);
    }
    decode_frame_payload(&bytes[4..end])
}

pub fn decode_frame_payload(payload: &[u8]) -> Result<Envelope, FrameError> {
    let envelope: Envelope = serde_json::from_slice(payload).map_err(FrameError::Json)?;
    if envelope.version != PROTOCOL_VERSION {
        return Err(FrameError::Version {
            got: envelope.version,
            expected: PROTOCOL_VERSION,
        });
    }
    Ok(envelope)
}

pub fn write_frame<W: Write>(writer: &mut W, envelope: &Envelope) -> Result<(), FrameError> {
    let bytes = encode_frame(envelope)?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read>(reader: &mut R) -> Result<Envelope, FrameError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf);
    if len > MAX_FRAME_LEN {
        return Err(FrameError::TooLarge(len));
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    decode_frame_payload(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{ClientKind, Message};

    fn hello() -> Envelope {
        Envelope::new(
            7,
            Message::Hello {
                version: PROTOCOL_VERSION,
                token: "abc".into(),
                client_kind: ClientKind::Test,
            },
        )
    }

    #[test]
    fn framing_roundtrip() {
        let encoded = encode_frame(&hello()).unwrap();
        let decoded = decode_frame(&encoded).unwrap();
        assert_eq!(decoded, hello());
        assert_eq!(&encoded[..4], &(encoded.len() as u32 - 4).to_le_bytes());
    }

    #[test]
    fn framing_stream_two_messages() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &hello()).unwrap();
        write_frame(
            &mut buf,
            &Envelope::event(Message::OutputBatch {
                pane_id: 1,
                seq: 2,
                bytes: b"hi".to_vec(),
            }),
        )
        .unwrap();
        let mut cursor = std::io::Cursor::new(buf);
        let first = read_frame(&mut cursor).unwrap();
        let second = read_frame(&mut cursor).unwrap();
        assert_eq!(first.request_id, 7);
        match second.body {
            Message::OutputBatch { bytes, seq, .. } => {
                assert_eq!(seq, 2);
                assert_eq!(bytes, b"hi");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn framing_rejects_truncated_and_oversize() {
        assert!(matches!(decode_frame(&[1, 0]), Err(FrameError::Truncated)));
        let mut oversize = (MAX_FRAME_LEN + 1).to_le_bytes().to_vec();
        oversize.extend_from_slice(&[0, 1, 2]);
        assert!(matches!(
            decode_frame(&oversize),
            Err(FrameError::TooLarge(_))
        ));
    }

    #[test]
    fn framing_rejects_wrong_version() {
        let mut envelope = hello();
        envelope.version = PROTOCOL_VERSION + 1;
        let payload = serde_json::to_vec(&envelope).unwrap();
        let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(&payload);
        assert!(matches!(
            decode_frame(&bytes),
            Err(FrameError::Version { .. })
        ));
    }
}

//! Framed connection with separate read/write handles so a blocked write cannot
//! stall the reader on the same Windows named pipe.

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use crate::framing::{FrameError, MAX_FRAME_LEN, decode_frame_payload, encode_frame};
use crate::ipc::LocalStream;
use crate::messages::Envelope;

pub struct FramedConn {
    reader: Mutex<LocalStream>,
    writer: Mutex<LocalStream>,
    buf: Mutex<Vec<u8>>,
}

impl FramedConn {
    pub fn new(stream: LocalStream) -> Result<Self, FrameError> {
        let reader = stream.try_clone().map_err(FrameError::Io)?;
        Ok(Self {
            reader: Mutex::new(reader),
            writer: Mutex::new(stream),
            buf: Mutex::new(Vec::new()),
        })
    }

    pub fn write_envelope(&self, envelope: &Envelope) -> Result<(), FrameError> {
        let bytes = encode_frame(envelope)?;
        let mut stream = self
            .writer
            .lock()
            .map_err(|_| FrameError::Io(std::io::Error::other("pipe lock poisoned")))?;
        use std::io::Write;
        stream.write_all(&bytes)?;
        stream.flush()?;
        Ok(())
    }

    pub fn read_envelope(&self) -> Result<Envelope, FrameError> {
        loop {
            if let Some(envelope) = self.try_decode()? {
                return Ok(envelope);
            }
            let mut tmp = [0u8; 8192];
            let read = {
                let mut stream = self
                    .reader
                    .lock()
                    .map_err(|_| FrameError::Io(std::io::Error::other("pipe lock poisoned")))?;
                stream.poll_read(&mut tmp)?
            };
            match read {
                Some(0) => return Err(FrameError::Truncated),
                Some(n) => {
                    let mut buf = self.buf.lock().map_err(|_| {
                        FrameError::Io(std::io::Error::other("buffer lock poisoned"))
                    })?;
                    buf.extend_from_slice(&tmp[..n]);
                }
                None => thread::sleep(Duration::from_millis(8)),
            }
        }
    }

    fn try_decode(&self) -> Result<Option<Envelope>, FrameError> {
        let mut buf = self
            .buf
            .lock()
            .map_err(|_| FrameError::Io(std::io::Error::other("buffer lock poisoned")))?;
        if buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes(buf[..4].try_into().unwrap());
        if len > MAX_FRAME_LEN {
            return Err(FrameError::TooLarge(len));
        }
        let end = 4 + len as usize;
        if buf.len() < end {
            return Ok(None);
        }
        let envelope = decode_frame_payload(&buf[4..end])?;
        buf.drain(..end);
        Ok(Some(envelope))
    }
}

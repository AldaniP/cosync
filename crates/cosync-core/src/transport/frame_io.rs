//! Reading and writing frames on a byte stream.
//!
//! A frame is length prefixed, so a stream can carry a sequence of frames
//! back to back. The reader keeps whatever it has read ahead in a buffer,
//! which matters on a LAN where several frames often arrive in one segment.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::crypto::session::TAG_LEN;
use crate::crypto::{SessionReceiver, SessionSender};
use crate::protocol::error::ProtocolError;
use crate::protocol::frame::{Decode, Frame, PacketType, HEADER_LEN};
use crate::transport::error::{Result, TransportError};

/// Reads exactly one frame from the stream.
///
/// The handshake frames are read in the clear; once the session exists the
/// caller switches to [`read_sealed`].
pub async fn read_frame<R>(stream: &mut R, buffer: &mut Vec<u8>) -> Result<Frame>
where
    R: AsyncRead + Unpin,
{
    loop {
        match Frame::decode(buffer) {
            Ok(Decode::Complete { frame, consumed }) => {
                buffer.drain(..consumed);
                return Ok(frame);
            }
            Ok(Decode::Incomplete { needed, have }) => {
                let mut chunk = vec![0u8; needed.saturating_sub(have).max(1024)];
                let read = stream.read(&mut chunk).await?;
                if read == 0 {
                    return Err(TransportError::Protocol(ProtocolError::IncompleteBody {
                        needed,
                        have: buffer.len(),
                    }));
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            Err(error) => return Err(TransportError::Protocol(error)),
        }
    }
}

/// Writes a frame to the stream.
pub async fn write_frame<W>(stream: &mut W, frame: &Frame) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    stream.write_all(&frame.encode()).await?;
    stream.flush().await?;
    Ok(())
}

/// Reads one sealed frame and returns its type and plaintext body.
///
/// The frame header travels in the clear, so the receiver knows how long the
/// ciphertext is, but the header is authenticated as additional data: a
/// changed type or length makes the decryption fail.
pub async fn read_sealed(
    stream: &mut OwnedReadHalf,
    session: &mut SessionReceiver,
    buffer: &mut Vec<u8>,
) -> Result<(PacketType, Vec<u8>)> {
    loop {
        // A frame that arrived early is held back until the gap fills, so
        // there may already be something to hand out.
        if let Some(ready) = session.next_ready() {
            return Ok(ready);
        }

        let frame = read_frame(stream, buffer).await?;
        let header = header_bytes(&frame);

        if let Some(ready) = session.open(&header, frame.body(), frame.ptype())? {
            return Ok(ready);
        }
    }
}

/// Writes one sealed frame.
pub async fn write_sealed(
    stream: &mut OwnedWriteHalf,
    session: &mut SessionSender,
    ptype: PacketType,
    body: &[u8],
) -> Result<()> {
    // The additional data is the header of the frame that goes on the wire,
    // so it has to be built from the *ciphertext* length. The ciphertext is
    // the plaintext plus the Poly1305 tag.
    let header = Frame::header_for(ptype, body.len() + TAG_LEN);
    let sealed = session.seal(&header, body)?;

    let wire = Frame::new(ptype, sealed)?;
    stream.write_all(&wire.encode()).await?;
    stream.flush().await?;
    Ok(())
}

/// The 12 header bytes of a frame, which are the additional data.
fn header_bytes(frame: &Frame) -> [u8; HEADER_LEN] {
    let encoded = frame.encode();
    let mut header = [0u8; HEADER_LEN];
    header.copy_from_slice(&encoded[..HEADER_LEN]);
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_of_a_frame_matches_its_encoding() {
        let frame = Frame::new(PacketType::Data, vec![1, 2, 3]).expect("valid");
        let header = header_bytes(&frame);
        let encoded = frame.encode();

        assert_eq!(&encoded[..HEADER_LEN], &header[..]);
        assert_eq!(header[5], PacketType::Data.as_u8());
    }
}

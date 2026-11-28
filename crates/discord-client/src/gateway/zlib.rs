//! Gateway zlib decompression shared by every host: `zlib-stream` transport
//! compression (one context per connection, each payload ends with a sync
//! flush) and single zlib packets. Pure Rust (`flate2`'s miniz backend), so
//! the Wasm Worker uses it too.

use anyhow::{Result, bail};
use flate2::{Decompress, FlushDecompress};

/// Upper bounds against a hostile or broken stream.
pub const MAX_COMPRESSED: usize = 32 * 1024 * 1024;
pub const MAX_DECOMPRESSED: usize = 128 * 1024 * 1024;
const SYNC_FLUSH: [u8; 4] = [0, 0, 0xff, 0xff];

/// One `zlib-stream` connection: frames accumulate until a payload's sync
/// flush suffix, then inflate through the connection's single context.
pub struct ZlibStream {
    zlib: Decompress,
    pending: Vec<u8>,
}

impl Default for ZlibStream {
    fn default() -> Self {
        Self {
            zlib: Decompress::new(true),
            pending: Vec::new(),
        }
    }
}

impl ZlibStream {
    /// The payload this frame completes, if any.
    pub fn push(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>> {
        if frame.len() > MAX_COMPRESSED - self.pending.len() {
            bail!("Gateway compressed payload exceeds 32 MiB");
        }
        self.pending.extend_from_slice(frame);
        if !self.pending.ends_with(&SYNC_FLUSH) {
            return Ok(None);
        }
        let out = inflate(&mut self.zlib, &self.pending, false)?;
        self.pending.clear();
        Ok(Some(out))
    }
}

/// One complete zlib packet (`zlib-payload` compression).
pub fn inflate_packet(frame: &[u8]) -> Result<Vec<u8>> {
    if frame.len() > MAX_COMPRESSED {
        bail!("Gateway compressed payload exceeds 32 MiB");
    }
    inflate(&mut Decompress::new(true), frame, true)
}

fn inflate(zlib: &mut Decompress, mut input: &[u8], packet: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let (before_in, before_out) = (zlib.total_in(), zlib.total_out());
        let status = zlib.decompress(input, &mut buffer, FlushDecompress::Sync)?;
        let consumed = usize::try_from(zlib.total_in() - before_in)?;
        let produced = usize::try_from(zlib.total_out() - before_out)?;
        if produced > MAX_DECOMPRESSED - out.len() {
            bail!("Gateway decompressed payload exceeds 128 MiB");
        }
        out.extend_from_slice(&buffer[..produced]);
        input = &input[consumed..];
        if packet && status == flate2::Status::StreamEnd {
            if !input.is_empty() {
                bail!("trailing data after Gateway zlib packet");
            }
            break;
        }
        if !packet && input.is_empty() && produced < buffer.len() {
            break;
        }
        if consumed == 0 && produced == 0 {
            bail!("invalid Gateway zlib stream");
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    /// Payloads share one zlib context and may arrive split across frames.
    #[test]
    fn inflates_zlib_stream_across_frames() {
        let mut zlib = Compress::new(Compression::default(), true);
        let mut frame = |payload: &str| {
            let mut out = Vec::with_capacity(payload.len() + 64);
            zlib.compress_vec(payload.as_bytes(), &mut out, FlushCompress::Sync)
                .unwrap();
            out
        };
        let (hello, ack) = (frame(r#"{"op":10}"#), frame(r#"{"op":11}"#));
        let mut stream = ZlibStream::default();
        assert_eq!(stream.push(&hello).unwrap().unwrap(), br#"{"op":10}"#);
        let (first, second) = ack.split_at(ack.len() / 2);
        assert!(stream.push(first).unwrap().is_none());
        assert_eq!(stream.push(second).unwrap().unwrap(), br#"{"op":11}"#);
    }
}

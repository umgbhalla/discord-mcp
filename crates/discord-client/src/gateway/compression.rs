//! Gateway URL and payload negotiation for JSON sockets.
use super::encoding::Encoding;
use anyhow::{Result, bail};
use flate2::{Decompress, FlushDecompress};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CompressionMode {
    Stream,
    Payload,
    None,
}

impl CompressionMode {
    pub(super) fn configured() -> Result<Self> {
        match std::env::var("DISCORD_MCP_GATEWAY_COMPRESSION").as_deref() {
            Ok("zlib-stream") | Err(std::env::VarError::NotPresent) => Ok(Self::Stream),
            Ok("zlib-payload") => Ok(Self::Payload),
            Ok("none") => Ok(Self::None),
            _ => {
                bail!("DISCORD_MCP_GATEWAY_COMPRESSION expects zlib-stream, zlib-payload, or none")
            }
        }
    }

    pub(super) fn query(self, encoding: Encoding) -> Result<String> {
        if self == Self::Payload && encoding == Encoding::Etf {
            bail!("zlib-payload is available only with JSON encoding");
        }
        let compression = if self == Self::Stream {
            "&compress=zlib-stream"
        } else {
            ""
        };
        let version = match std::env::var("DISCORD_MCP_GATEWAY_VERSION").as_deref() {
            Ok("10") => 10,
            Ok("9") | Err(std::env::VarError::NotPresent) => 9,
            _ => bail!("DISCORD_MCP_GATEWAY_VERSION expects 9 or 10"),
        };
        Ok(format!(
            "/?encoding={}&v={version}{compression}",
            encoding.name()
        ))
    }
}

/// zlib-stream transport compression: one zlib context for the whole
/// connection; each payload ends with a sync flush marker.
pub(super) struct Inflater {
    zlib: Decompress,
    pending: Vec<u8>,
}

impl Inflater {
    const MAX_COMPRESSED: usize = 32 * 1024 * 1024;
    const MAX_DECOMPRESSED: usize = 128 * 1024 * 1024;
    const SYNC_FLUSH: [u8; 4] = [0, 0, 0xff, 0xff];

    pub(super) fn new() -> Self {
        Self {
            zlib: Decompress::new(true),
            pending: Vec::new(),
        }
    }

    fn stream(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>> {
        if frame.len() > Self::MAX_COMPRESSED - self.pending.len() {
            bail!("Gateway compressed payload exceeds 32 MiB");
        }
        self.pending.extend_from_slice(frame);
        if !self.pending.ends_with(&Self::SYNC_FLUSH) {
            return Ok(None);
        }
        let out = inflate(&mut self.zlib, &self.pending, false)?;
        self.pending.clear();
        Ok(Some(out))
    }

    pub(super) fn decode(
        &mut self,
        frame: &[u8],
        mode: CompressionMode,
        encoding: Encoding,
    ) -> Result<Option<Value>> {
        let bytes = match mode {
            CompressionMode::Stream => {
                let Some(bytes) = self.stream(frame)? else {
                    return Ok(None);
                };
                bytes
            }
            CompressionMode::Payload => {
                if frame.len() > Self::MAX_COMPRESSED {
                    bail!("Gateway compressed payload exceeds 32 MiB");
                }
                inflate(&mut Decompress::new(true), frame, true)?
            }
            CompressionMode::None => return Ok(Some(encoding.decode(frame)?)),
        };
        Ok(Some(encoding.decode(&bytes)?))
    }
}

fn inflate(zlib: &mut Decompress, mut input: &[u8], packet: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let (before_in, before_out) = (zlib.total_in(), zlib.total_out());
        let status = zlib.decompress(input, &mut buffer, FlushDecompress::Sync)?;
        let consumed = usize::try_from(zlib.total_in() - before_in)?;
        let produced = usize::try_from(zlib.total_out() - before_out)?;
        if produced > Inflater::MAX_DECOMPRESSED - out.len() {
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
        let mut inflater = Inflater::new();
        assert_eq!(inflater.stream(&hello).unwrap().unwrap(), br#"{"op":10}"#);
        let (first, second) = ack.split_at(ack.len() / 2);
        assert!(inflater.stream(first).unwrap().is_none());
        assert_eq!(inflater.stream(second).unwrap().unwrap(), br#"{"op":11}"#);
    }

    #[test]
    fn decodes_separate_zlib_packets_and_binary_json() {
        let mut decoder = Inflater::new();
        for seq in [1, 2] {
            let bytes = serde_json::json!({"s":seq, "body": "x".repeat(20 * 1024)}).to_string();
            let mut frame = Vec::with_capacity(128);
            Compress::new(Compression::default(), true)
                .compress_vec(bytes.as_bytes(), &mut frame, FlushCompress::Finish)
                .unwrap();
            let got = decoder
                .decode(&frame, CompressionMode::Payload, Encoding::Json)
                .unwrap()
                .unwrap();
            assert_eq!(got["s"], seq);
            assert!(
                decoder
                    .decode(
                        &frame[..frame.len() - 1],
                        CompressionMode::Payload,
                        Encoding::Json
                    )
                    .is_err()
            );
            assert_eq!(
                decoder
                    .decode(bytes.as_bytes(), CompressionMode::None, Encoding::Json)
                    .unwrap()
                    .unwrap(),
                got
            );
        }
    }
}

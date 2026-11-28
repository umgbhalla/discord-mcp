//! Gateway URL and payload negotiation for JSON sockets.
use super::encoding::Encoding;
use anyhow::{Result, bail};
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

/// Decodes one Gateway frame under the connection's compression mode.
pub(super) struct Inflater {
    stream: crate::gateway_zlib::ZlibStream,
}

impl Inflater {
    pub(super) fn new() -> Self {
        Self {
            stream: crate::gateway_zlib::ZlibStream::default(),
        }
    }

    pub(super) fn decode(
        &mut self,
        frame: &[u8],
        mode: CompressionMode,
        encoding: Encoding,
    ) -> Result<Option<Value>> {
        let bytes = match mode {
            CompressionMode::Stream => {
                let Some(bytes) = self.stream.push(frame)? else {
                    return Ok(None);
                };
                bytes
            }
            CompressionMode::Payload => crate::gateway_zlib::inflate_packet(frame)?,
            CompressionMode::None => return Ok(Some(encoding.decode(frame)?)),
        };
        Ok(Some(encoding.decode(&bytes)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};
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

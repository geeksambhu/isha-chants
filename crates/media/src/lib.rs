use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

pub struct MediaSigner(Vec<u8>);
impl MediaSigner {
    pub fn new(key: Vec<u8>) -> Result<Self> {
        ensure!(
            key.len() >= 32,
            "media key requires at least 32 random bytes"
        );
        Ok(Self(key))
    }
    fn mac(&self, track: &str, expires: i64) -> Result<Hmac<Sha256>> {
        ensure!(
            !track.is_empty()
                && track.len() <= 128
                && track
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid track ID"
        );
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0)?;
        mac.update(format!("isha-media-v1\n{track}\n{expires}").as_bytes());
        Ok(mac)
    }
    pub fn sign(&self, track: &str, expires: i64) -> Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.mac(track, expires)?.finalize().into_bytes()))
    }
    pub fn verify(&self, track: &str, expires: i64, signature: &str, now: i64) -> Result<()> {
        ensure!(expires > now, "expired media URL");
        self.mac(track, expires)?
            .verify_slice(&URL_SAFE_NO_PAD.decode(signature)?)?;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

/// Single byte range for disk seeking. Reject malformed/multiple ranges with
/// HTTP 416 and Content-Range: bytes */size. No header means full HTTP 200.
pub fn byte_range(header: &str, size: u64) -> Result<ByteRange> {
    ensure!(size > 0, "empty resource");
    let value = header
        .strip_prefix("bytes=")
        .ok_or_else(|| anyhow::anyhow!("unsupported range unit"))?;
    let (start, end) = value
        .split_once('-')
        .ok_or_else(|| anyhow::anyhow!("invalid byte range"))?;
    let number = |text: &str| -> Result<u64> {
        ensure!(
            !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()),
            "invalid range number"
        );
        Ok(text.parse()?)
    };
    if start.is_empty() {
        let suffix = number(end)?;
        ensure!(suffix > 0, "empty suffix");
        return Ok(ByteRange {
            start: size.saturating_sub(suffix),
            end: size - 1,
        });
    }
    let start = number(start)?;
    let end = if end.is_empty() {
        size - 1
    } else {
        number(end)?.min(size - 1)
    };
    ensure!(start < size && end >= start, "unsatisfiable range");
    Ok(ByteRange { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        assert_eq!(
            byte_range("bytes=0-9", 100).unwrap(),
            ByteRange { start: 0, end: 9 }
        );
        assert_eq!(
            byte_range("bytes=90-", 100).unwrap(),
            ByteRange { start: 90, end: 99 }
        );
        assert_eq!(
            byte_range("bytes=-10", 100).unwrap(),
            ByteRange { start: 90, end: 99 }
        );
        assert_eq!(
            byte_range("bytes=0-999", 100).unwrap(),
            ByteRange { start: 0, end: 99 }
        );
        for range in [
            "bytes=100-",
            "bytes=10-9",
            "bytes=-0",
            "bytes=0-1,3-4",
            "bytes=+1-2",
            "bytes=18446744073709551616-",
        ] {
            assert!(byte_range(range, 100).is_err());
        }
        assert!(byte_range("bytes=0-", 0).is_err());
    }
    #[test]
    fn expiration_and_tampering() {
        let signer = MediaSigner::new(vec![42; 32]).unwrap();
        let signature = signer.sign("track", 1000).unwrap();
        assert!(signer.verify("track", 1000, &signature, 999).is_ok());
        assert!(signer.verify("track", 1000, &signature, 1000).is_err());
        assert!(signer.verify("other", 1000, &signature, 999).is_err());
        assert!(signer.verify("track", 1001, &signature, 999).is_err());
        assert!(signer.sign("../secret", 1000).is_err());
    }
}

//! Frame construction: one signer per source session, one sequence per signer.
use crate::j04::{
    codec::b64url,
    envelope::{self, Envelope, MAX_PAYLOAD},
    key::Key,
};
use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};

#[derive(Debug)]
pub enum Error {
    Format(envelope::Error),
    Clock,
    Sequence,
    Io(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(e) => write!(f, "{e}"),
            Self::Clock => f.write_str("system clock is unusable"),
            Self::Sequence => f.write_str("sequence exhausted"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<envelope::Error> for Error {
    fn from(e: envelope::Error) -> Self {
        Self::Format(e)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

pub struct Signed {
    pub envelope: Envelope,
    pub bytes: Vec<u8>,
}

/// Holds the lab key, one random session id and the last used sequence number.
pub struct Signer {
    key: Key,
    kid: String,
    sid: String,
    seq: u64,
    ttl: u32,
}

impl Signer {
    pub fn new(key: Key, ttl: u32) -> io::Result<Self> {
        if !envelope::TTLS.contains(&ttl) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "validity period must be 2 or 5 seconds",
            ));
        }
        let kid = key.kid()?;
        Ok(Self {
            key,
            kid,
            sid: random_sid()?,
            seq: 0,
            ttl,
        })
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn sid(&self) -> &str {
        &self.sid
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn ttl(&self) -> u32 {
        self.ttl
    }

    pub fn key(&self) -> &Key {
        &self.key
    }

    /// Signs one snapshot. Reads the clock once and never touches a sensor.
    pub fn frame(&mut self, payload: &[u8]) -> Result<Signed, Error> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Clock)?
            .as_millis();
        self.frame_at(payload, now_ms)
    }

    /// Same as `frame`, with an explicit clock for deterministic tests.
    pub fn frame_at(&mut self, payload: &[u8], now_ms: u128) -> Result<Signed, Error> {
        if payload.len() > MAX_PAYLOAD {
            return Err(Error::Format(envelope::Error::PayloadTooLarge));
        }
        let iat = u64::try_from(now_ms / 1000).map_err(|_| Error::Clock)?;
        if iat == 0 {
            return Err(Error::Clock);
        }
        let exp = iat
            .checked_add(u64::from(self.ttl))
            .ok_or(Error::Clock)?;
        let seq = self.seq.checked_add(1).ok_or(Error::Sequence)?;
        let mut envelope = Envelope {
            v: envelope::VERSION,
            alg: envelope::ALG.into(),
            kid: self.kid.clone(),
            sid: self.sid.clone(),
            seq,
            iat,
            exp,
            payload: b64url(payload),
            sig: String::new(),
        };
        let input = envelope.signing_input()?;
        envelope.sig = b64url(&self.key.sign(&input)?);
        let bytes = envelope.encode()?;
        self.seq = seq;
        Ok(Signed { envelope, bytes })
    }
}

/// 16 random bytes from the OS RNG, Base64url, 22 characters.
fn random_sid() -> io::Result<String> {
    let mut raw = [0u8; 16];
    // SAFETY: the OS RNG writes 16 bytes into our buffer, no algorithm handle.
    let code = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            raw.as_mut_ptr(),
            raw.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if code < 0 {
        return Err(io::Error::other("session id unavailable"));
    }
    Ok(b64url(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::j04::key::LAB_KEY;

    #[test]
    fn sequence_session_and_validity_period() {
        let spki = key_reopen().spki().unwrap();
        for ttl in envelope::TTLS {
            let mut signer = Signer::new(key_reopen(), ttl).unwrap();
            assert_eq!(signer.sid().len(), 22);
            assert_eq!(signer.seq(), 0);
            let mut side = signer.sid().to_string();
            for expected in 1..=3u64 {
                let signed = signer.frame_at(b"{\"a\":1}", 1_765_630_000_750).unwrap();
                assert_eq!(signed.envelope.seq, expected);
                assert_eq!(signed.envelope.iat, 1_765_630_000);
                assert_eq!(signed.envelope.exp, 1_765_630_000 + u64::from(ttl));
                assert_eq!(signed.envelope.sid, side);
                side = signer.sid().to_string();
                assert_eq!(signed.envelope.payload, "eyJhIjoxfQ");
                let parsed = Envelope::parse(&signed.bytes).unwrap();
                assert_eq!(parsed, signed.envelope);
            }
            assert_eq!(signer.seq(), 3);
            assert_eq!(signer.kid().len(), 43);
            assert_eq!(signer.key().spki().unwrap(), spki);
        }
        assert!(Signer::new(key_reopen(), 3).is_err());
        assert!(Signer::new(key_reopen(), 0).is_err());
    }

    #[test]
    fn oversized_payload_is_rejected_before_signing() {
        let mut signer = Signer::new(key_reopen(), 2).unwrap();
        let result = signer.frame_at(&vec![b'x'; MAX_PAYLOAD + 1], 1_765_630_000_000);
        assert!(matches!(
            result,
            Err(Error::Format(envelope::Error::PayloadTooLarge))
        ));
        assert_eq!(signer.seq(), 0);
    }

    fn key_reopen() -> Key {
        Key::open_or_create(LAB_KEY).unwrap().0
    }
}

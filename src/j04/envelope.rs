//! Envelope and signing input of the frozen J04-C2 contract v1 with DELTA v1.1.
//!
//! Field order and byte limits are part of the contract. The encoder writes the
//! exact bytes; the parser accepts nothing else than the nine fields, in ASCII,
//! without escapes, with canonical decimal numbers. Error stages follow DELTA
//! §5.4: syntax and field format first, then version, algorithm and extra fields.
use crate::j04::codec::b64url_decode;
use std::fmt::Write as _;

pub const PREFIX: &str = "J04SIG1";
pub const ALG: &str = "ES256";
pub const VERSION: u64 = 1;
pub const KID_LEN: usize = 43;
pub const SID_MAX: usize = 43;
pub const SIG_LEN: usize = 64;
pub const MAX_PAYLOAD: usize = 4096;
/// Base64url of 4096 bytes is 5462 characters, so both limits fit together.
pub const MAX_PAYLOAD_B64: usize = 5462;
pub const MAX_INPUT: usize = 8192;
pub const MAX_FILE: usize = 16384;
/// Allowed validity periods in seconds (DELTA v1.1, test values 2 and 5).
pub const TTLS: [u32; 2] = [2, 5];
pub const FIELDS: [&str; 9] = [
    "v", "alg", "kid", "sid", "seq", "iat", "exp", "payload", "sig",
];
const MAX_FIELDS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    EnvelopeTooLarge,
    /// Not canonical ASCII JSON, BOM, or a field format error.
    BadEnvelope,
    BadVersion,
    BadAlg,
    ExtraField,
    BadSigLength,
    PayloadTooLarge,
    InputTooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::EnvelopeTooLarge => "envelope exceeds 16384 bytes",
            Self::BadEnvelope => "envelope is not canonical ASCII JSON without BOM",
            Self::BadVersion => "unsupported envelope version",
            Self::BadAlg => "unsupported algorithm",
            Self::ExtraField => "unknown or duplicate envelope field",
            Self::BadSigLength => "signature is not 64 bytes",
            Self::PayloadTooLarge => "payload exceeds 4096 bytes",
            Self::InputTooLarge => "signing input exceeds 8192 bytes",
        };
        f.write_str(text)
    }
}

impl std::error::Error for Error {}

/// ASCII Base64url alphabet, no padding. The empty string is allowed here.
pub fn is_b64url(text: &str) -> bool {
    text.bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub v: u64,
    pub alg: String,
    pub kid: String,
    pub sid: String,
    pub seq: u64,
    pub iat: u64,
    pub exp: u64,
    pub payload: String,
    pub sig: String,
}

impl Envelope {
    /// Header and field formats: what DELTA §5.4 calls `bad_envelope`.
    pub fn check_format(&self) -> Result<(), Error> {
        if self.kid.len() != KID_LEN || !is_b64url(&self.kid) {
            return Err(Error::BadEnvelope);
        }
        if self.sid.is_empty() || self.sid.len() > SID_MAX || !is_b64url(&self.sid) {
            return Err(Error::BadEnvelope);
        }
        if self.seq == 0 || !is_b64url(&self.payload) || !is_b64url(&self.sig) {
            return Err(Error::BadEnvelope);
        }
        Ok(())
    }

    /// Protocol version and algorithm, checked after the field formats.
    pub fn check_header(&self) -> Result<(), Error> {
        if self.v != VERSION {
            return Err(Error::BadVersion);
        }
        if self.alg != ALG {
            return Err(Error::BadAlg);
        }
        Ok(())
    }

    pub fn check_payload_size(&self) -> Result<(), Error> {
        if self.payload.len() > MAX_PAYLOAD_B64 {
            return Err(Error::PayloadTooLarge);
        }
        let raw = b64url_decode(&self.payload).ok_or(Error::BadEnvelope)?;
        if raw.len() > MAX_PAYLOAD {
            return Err(Error::PayloadTooLarge);
        }
        Ok(())
    }

    /// IEEE P1363: 64 bytes, r and s behind each other.
    pub fn check_signature(&self) -> Result<(), Error> {
        let sig = b64url_decode(&self.sig).ok_or(Error::BadEnvelope)?;
        if sig.len() != SIG_LEN {
            return Err(Error::BadSigLength);
        }
        Ok(())
    }

    /// All checks the writer needs before the bytes leave the process.
    pub fn validate(&self) -> Result<(), Error> {
        self.check_format()?;
        self.check_header()?;
        self.check_payload_size()?;
        self.check_signature()
    }

    /// Exact signing input: `J04SIG1` then the seven fields, LF separated, no
    /// trailing LF. Covers header and payload together.
    pub fn signing_input(&self) -> Result<Vec<u8>, Error> {
        self.check_format()?;
        self.check_payload_size()?;
        signing_input_fields(
            &self.kid,
            &self.sid,
            self.seq,
            self.iat,
            self.exp,
            &self.payload,
        )
    }

    /// Canonical envelope bytes, UTF-8 without BOM and without trailing LF.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        let mut out = String::with_capacity(256 + self.payload.len() + self.sig.len());
        write!(
            out,
            "{{\"v\":{},\"alg\":\"{}\",\"kid\":\"{}\",\"sid\":\"{}\",\"seq\":{},\"iat\":{},\"exp\":{},\"payload\":\"{}\",\"sig\":\"{}\"}}",
            self.v, self.alg, self.kid, self.sid, self.seq, self.iat, self.exp, self.payload, self.sig
        )
        .map_err(|_| Error::BadEnvelope)?;
        if out.len() > MAX_FILE {
            return Err(Error::EnvelopeTooLarge);
        }
        Ok(out.into_bytes())
    }

    /// Strict parser in the stage order of DELTA §5.4. The size, syntax, field
    /// formats, version, algorithm and extra fields are checked here; key,
    /// clock, signature and replay checks belong to the reader.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_FILE {
            return Err(Error::EnvelopeTooLarge);
        }
        // A BOM is valid UTF-8 but not ASCII, so it lands in `bad_envelope`.
        if !bytes.is_ascii() {
            return Err(Error::BadEnvelope);
        }
        let fields = object(bytes)?;
        let mut e = Self {
            v: 0,
            alg: String::new(),
            kid: String::new(),
            sid: String::new(),
            seq: 0,
            iat: 0,
            exp: 0,
            payload: String::new(),
            sig: String::new(),
        };
        let mut seen = 0u16;
        let mut extra = false;
        for (name, value) in fields {
            let Some(index) = FIELDS.iter().position(|field| *field == name) else {
                extra = true;
                continue;
            };
            if seen & (1 << index) != 0 {
                extra = true;
                continue;
            }
            seen |= 1 << index;
            match (name.as_str(), value) {
                ("v", Value::Num(n)) => e.v = n,
                ("seq", Value::Num(n)) => e.seq = n,
                ("iat", Value::Num(n)) => e.iat = n,
                ("exp", Value::Num(n)) => e.exp = n,
                ("alg", Value::Text(t)) => e.alg = t,
                ("kid", Value::Text(t)) => e.kid = t,
                ("sid", Value::Text(t)) => e.sid = t,
                ("payload", Value::Text(t)) => e.payload = t,
                ("sig", Value::Text(t)) => e.sig = t,
                _ => return Err(Error::BadEnvelope),
            }
        }
        if seen.count_ones() != FIELDS.len() as u32 {
            return Err(Error::BadEnvelope);
        }
        e.check_format()?;
        e.check_header()?;
        if extra {
            return Err(Error::ExtraField);
        }
        Ok(e)
    }
}

/// Signing input from the individual fields, for tests and verifiers.
pub fn signing_input_fields(
    kid: &str,
    sid: &str,
    seq: u64,
    iat: u64,
    exp: u64,
    payload: &str,
) -> Result<Vec<u8>, Error> {
    if kid.len() != KID_LEN || !is_b64url(kid) {
        return Err(Error::BadEnvelope);
    }
    if sid.is_empty() || sid.len() > SID_MAX || !is_b64url(sid) {
        return Err(Error::BadEnvelope);
    }
    if seq == 0 || !is_b64url(payload) {
        return Err(Error::BadEnvelope);
    }
    let mut out = Vec::with_capacity(160 + payload.len());
    out.extend_from_slice(PREFIX.as_bytes());
    for part in [ALG, kid, sid] {
        out.push(b'\n');
        out.extend_from_slice(part.as_bytes());
    }
    for n in [seq, iat, exp] {
        out.push(b'\n');
        out.extend_from_slice(n.to_string().as_bytes());
    }
    out.push(b'\n');
    out.extend_from_slice(payload.as_bytes());
    if out.len() > MAX_INPUT {
        return Err(Error::InputTooLarge);
    }
    Ok(out)
}

enum Value {
    Num(u64),
    Text(String),
}

fn object(bytes: &[u8]) -> Result<Vec<(String, Value)>, Error> {
    let mut p = Cursor { b: bytes, i: 0 };
    p.take(b'{')?;
    let mut fields = Vec::with_capacity(FIELDS.len());
    loop {
        let name = p.text()?.to_string();
        p.take(b':')?;
        let value = if p.peek() == Some(b'"') {
            Value::Text(p.text()?.to_string())
        } else {
            Value::Num(p.uint()?)
        };
        fields.push((name, value));
        if fields.len() > MAX_FIELDS {
            return Err(Error::BadEnvelope);
        }
        match p.next() {
            Some(b',') => {}
            Some(b'}') => break,
            _ => return Err(Error::BadEnvelope),
        }
    }
    if p.i != bytes.len() {
        return Err(Error::BadEnvelope);
    }
    Ok(fields)
}

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn take(&mut self, c: u8) -> Result<(), Error> {
        if self.peek() != Some(c) {
            return Err(Error::BadEnvelope);
        }
        self.i += 1;
        Ok(())
    }

    fn next(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }

    /// Quoted ASCII text without escapes.
    fn text(&mut self) -> Result<&'a str, Error> {
        self.take(b'"')?;
        let start = self.i;
        while let Some(c) = self.peek() {
            if c == b'"' {
                let raw = &self.b[start..self.i];
                self.i += 1;
                return std::str::from_utf8(raw).map_err(|_| Error::BadEnvelope);
            }
            if c < 0x20 || c == b'\\' {
                return Err(Error::BadEnvelope);
            }
            self.i += 1;
        }
        Err(Error::BadEnvelope)
    }

    /// Canonical unsigned decimal: no sign, no leading zero.
    fn uint(&mut self) -> Result<u64, Error> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let raw = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| Error::BadEnvelope)?;
        if raw.is_empty() || raw.len() > 20 || (raw.len() > 1 && raw.starts_with('0')) {
            return Err(Error::BadEnvelope);
        }
        raw.parse().map_err(|_| Error::BadEnvelope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::j04::codec::b64url;

    fn kid() -> String {
        "5WAkFW2Vgog5_ocUrj0aIP1_JBEMCSAtckksb0srBMI".into()
    }

    fn sample() -> Envelope {
        Envelope {
            v: VERSION,
            alg: ALG.into(),
            kid: kid(),
            sid: "c2Vzcy0wMDAx".into(),
            seq: 1,
            iat: 1_765_630_000,
            exp: 1_765_630_002,
            payload: "eyJhIjoxfQ".into(),
            sig: b64url(&[7u8; 64]),
        }
    }

    #[test]
    fn exact_bytes_and_round_trip() {
        let e = sample();
        let bytes = e.encode().unwrap();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            format!(
                "{{\"v\":1,\"alg\":\"ES256\",\"kid\":\"{}\",\"sid\":\"c2Vzcy0wMDAx\",\"seq\":1,\"iat\":1765630000,\"exp\":1765630002,\"payload\":\"eyJhIjoxfQ\",\"sig\":\"{}\"}}",
                kid(),
                b64url(&[7u8; 64])
            )
        );
        assert!(!bytes.ends_with(b"\n") && bytes.is_ascii() && !bytes.starts_with(&[0xef]));
        assert_eq!(Envelope::parse(&bytes), Ok(e));
    }

    #[test]
    fn signing_input_layout() {
        let input = sample().signing_input().unwrap();
        assert_eq!(
            input,
            format!(
                "J04SIG1\nES256\n{}\nc2Vzcy0wMDAx\n1\n1765630000\n1765630002\neyJhIjoxfQ",
                kid()
            )
            .into_bytes()
        );
        assert!(!input.ends_with(b"\n"));
    }

    #[test]
    fn parser_rejects_contract_violations() {
        let ok = String::from_utf8(sample().encode().unwrap()).unwrap();
        let cases = [
            (ok.replace("\"v\":1", "\"v\":2"), Error::BadVersion),
            (
                ok.replace("\"alg\":\"ES256\"", "\"alg\":\"ES384\""),
                Error::BadAlg,
            ),
            (ok.replace("\"seq\":1", "\"seq\":01"), Error::BadEnvelope),
            (ok.replace("\"seq\":1", "\"seq\":0"), Error::BadEnvelope),
            (ok.replace("\"seq\":1", "\"seq\":-1"), Error::BadEnvelope),
            (
                ok.replace("\"sid\":\"c2Vzcy0wMDAx\"", "\"sid\":\"\""),
                Error::BadEnvelope,
            ),
            (
                ok.replace(",\"sig\"", ",\"extra\":\"x\",\"sig\""),
                Error::ExtraField,
            ),
            (
                ok.replace("\"sig\":\"", "\"sig\":\"A\",\"again\":\""),
                Error::ExtraField,
            ),
            (
                ok.replace("\"payload\":\"eyJhIjoxfQ\"", "\"payload\":7"),
                Error::BadEnvelope,
            ),
            (format!("{ok}}}"), Error::BadEnvelope),
            (format!(" {}", ok), Error::BadEnvelope),
            (
                ok.replace("\"payload\":\"eyJhIjoxfQ\"", "\"payload\":\"eyJh\\\"x\""),
                Error::BadEnvelope,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(
                Envelope::parse(text.as_bytes()).unwrap_err(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn bom_and_line_endings_are_rejected() {
        let mut with_bom = vec![0xef, 0xbb, 0xbf];
        with_bom.extend_from_slice(&sample().encode().unwrap());
        assert_eq!(Envelope::parse(&with_bom), Err(Error::BadEnvelope));
        let text = String::from_utf8(sample().encode().unwrap()).unwrap();
        assert_eq!(
            Envelope::parse(text.replace('}', "\r\n}").as_bytes()),
            Err(Error::BadEnvelope)
        );
        assert_eq!(
            Envelope::parse(format!("\u{0}{text}").as_bytes()),
            Err(Error::BadEnvelope)
        );
    }

    #[test]
    fn payload_limit_accepts_4096_and_rejects_4097() {
        for (size, accepted) in [(4095usize, true), (4096, true), (4097, false)] {
            let mut e = sample();
            e.payload = b64url(&vec![b'A'; size]);
            assert_eq!(e.payload.len(), (size * 4).div_ceil(3), "encoding {size}");
            assert_eq!(e.payload.len() == MAX_PAYLOAD_B64, size == 4096);
            assert_eq!(e.validate().is_ok(), accepted, "size {size}");
            if accepted {
                let bytes = e.encode().unwrap();
                assert_eq!(Envelope::parse(&bytes), Ok(e));
            } else {
                assert_eq!(e.validate(), Err(Error::PayloadTooLarge));
            }
        }
    }

    #[test]
    fn signature_and_header_limits() {
        let mut long = sample();
        long.sig = b64url(&[1u8; SIG_LEN + 1]);
        assert_eq!(long.check_signature(), Err(Error::BadSigLength));
        assert_eq!(long.validate(), Err(Error::BadSigLength));
        let mut short = sample();
        short.sig = b64url(&[1u8; SIG_LEN - 1]);
        assert_eq!(short.check_signature(), Err(Error::BadSigLength));
        let mut bad_kid = sample();
        bad_kid.kid = "x".into();
        assert_eq!(bad_kid.check_format(), Err(Error::BadEnvelope));
        let mut bad_alg = sample();
        bad_alg.alg = "ES384".into();
        assert_eq!(bad_alg.check_header(), Err(Error::BadAlg));
        assert_eq!(
            signing_input_fields(&kid(), &"a".repeat(44), 1, 0, 2, "AA"),
            Err(Error::BadEnvelope)
        );
    }
}

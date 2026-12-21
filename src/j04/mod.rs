//! J04-C2 Phase 2A: ECDSA P-256 signing of Ferrum telemetry for J.A.R.V.I.S.
//!
//! Contract: `docs/j04/CONTRACT_v1.md` (frozen v1) plus `docs/j04/DELTA_v1.1.md`.
//! Test vectors: `tests/fixtures/j04-vectors.json`.
//!
//! Nothing in this module starts a thread, reads a sensor or writes a file on its
//! own. A frame is built and published only when the owner calls it, outside the
//! sensor hot path. The private key never leaves this process.
//!
//! `source` is the one file writer that runs in the production process. It also
//! acts only when the owner calls it, and it copies readings the engine already
//! published.
pub mod codec;
pub mod envelope;
pub mod export;
pub mod key;
pub mod signer;
pub mod source;

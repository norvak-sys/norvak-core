//! Restart after a killed process or a power loss: real ECDSA P-256 with a
//! volatile key, real files, synthetic sensor values. No profile key is used.
#[path = "../labs/j04/c3a.rs"]
mod c3a;
#[allow(dead_code)]
#[path = "../labs/j04/c3c.rs"]
mod c3c;
#[path = "../labs/j04/c3d.rs"]
mod c3d;
#[allow(dead_code)]
#[path = "../labs/j04/projection.rs"]
mod projection;
#[path = "../src/volatile.rs"]
mod volatile;

use c3c::Controller;
use c3d::*;
use ferrum_core::{
    data::Stamp,
    engine::{Sample, SamplingProfile as Profile, State},
    j04::export::TARGET,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WAIT: Duration = Duration::from_secs(10);
const TEMP: &str = ".j04-c3d.tmp";
const LOCK: &str = ".j04-c3d.writer";

#[derive(Clone)]
struct Real(Arc<Mutex<volatile::Pair>>);
impl Real {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(volatile::Pair::ephemeral().unwrap())))
    }
}
impl BoundKey for Real {
    fn fingerprint(&self) -> io::Result<[u8; 32]> {
        self.0.lock().unwrap().fingerprint()
    }
    fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
        self.0.lock().unwrap().sign(data)
    }
    fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
        self.0.lock().unwrap().verifies(data, signature)
    }
    fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
        self.0.lock().unwrap().attest(record)
    }
}
impl ExistingOnly for Real {
    fn open_existing(&mut self, _: &str) -> io::Result<Box<dyn BoundKey>> {
        Ok(Box::new(self.clone()))
    }
}

fn source() -> Option<Arc<Sample>> {
    let now = Instant::now();
    let stamp = Stamp {
        start: now,
        end: now,
        published: now,
        utc_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    };
    let mut s = Sample {
        session: 123,
        state: State::Available,
        ..Default::default()
    };
    s.graphics.stamp = Some(stamp);
    static COUNT: AtomicUsize = AtomicUsize::new(1);
    s.graphics.count = COUNT.fetch_add(1, Ordering::Relaxed) as u64;
    s.gpu_time = Some(now);
    s.gpu.temperature = Some(55);
    Some(Arc::new(s))
}
fn controller() -> (Controller, mpsc::Receiver<Profile>) {
    let (tx, rx) = mpsc::channel();
    let c = Controller::spawn(
        move |p| {
            let _ = tx.send(p);
        },
        Arc::new(source),
    )
    .unwrap();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Profile::Eco));
    (c, rx)
}
#[track_caller]
fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(Instant::now() < deadline, "timeout");
        thread::sleep(Duration::from_millis(5))
    }
}
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!(
                "rec-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn export(dir: &Path, key: &Real) -> Export {
    Export::new(
        dir.to_path_buf(),
        Approval {
            name: "test".into(),
            fingerprint: key.fingerprint().unwrap(),
        },
        [0; 16],
    )
    .unwrap()
}
fn published(dir: &Path) -> Option<Vec<u8>> {
    fs::read(dir.join(TARGET)).ok()
}
/// One complete run: publish at least one frame, stop, return report and bytes.
fn run_once(dir: &Path, key: &Real) -> (Report, Option<Vec<u8>>) {
    let (c, _rx) = controller();
    let mut e = export(dir, key);
    let before = published(dir);
    e.launch(&c, source, key.clone()).unwrap();
    let deadline = Instant::now() + WAIT;
    let report = loop {
        if let Some(r) = e.try_finish() {
            break r;
        }
        if published(dir) != before {
            e.request_stop();
        }
        assert!(Instant::now() < deadline, "timeout");
        thread::sleep(Duration::from_millis(5))
    };
    (report, published(dir))
}
/// A real signed frame, as an interrupted rename would leave it behind.
fn signed_frame(key: &Real) -> Vec<u8> {
    let dir = Dir::new();
    run_once(&dir.0, key).1.unwrap()
}

/// A genuine leftover: the writer's own temporary file object, as an
/// interruption just before the rename leaves it. A hard link taken at that
/// moment keeps the object; a directory in the way makes the rename fail, so the
/// writer's cleanup removes only its own name.
fn strand_temp(dir: &Dir, key: &Real) -> Vec<u8> {
    #[derive(Clone)]
    struct Snag(Real, PathBuf);
    impl ExistingOnly for Snag {
        fn open_existing(&mut self, _: &str) -> io::Result<Box<dyn BoundKey>> {
            Ok(Box::new(self.clone()))
        }
    }
    impl BoundKey for Snag {
        fn fingerprint(&self) -> io::Result<[u8; 32]> {
            self.0.fingerprint()
        }
        fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
            let dir = self.1.clone();
            ON_RENAME.with(|hook| {
                hook.set(Some(Box::new(move || {
                    fs::hard_link(dir.join(TEMP), dir.join("kept")).unwrap();
                    fs::create_dir(dir.join(TARGET)).unwrap();
                })))
            });
            self.0.sign(data)
        }
        fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
            self.0.verifies(data, signature)
        }
        fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
            self.0.attest(record)
        }
    }
    let (c, _rx) = controller();
    let mut e = export(&dir.0, key);
    e.launch(&c, source, Snag(key.clone(), dir.0.clone()))
        .unwrap();
    let r = until(|| e.try_finish());
    assert!(r.failure.is_some() && r.writes == 0);
    assert!(!dir.path(TEMP).exists() && !dir.path(LOCK).exists());
    fs::remove_dir(dir.path(TARGET)).unwrap();
    fs::rename(dir.path("kept"), dir.path(TEMP)).unwrap();
    fs::read(dir.path(TEMP)).unwrap()
}
/// The run must fail, say why, and leave the file as it was.
#[track_caller]
fn temp_stays(dir: &Dir, key: &Real, case: &str) {
    let before = fs::read(dir.path(TEMP)).unwrap();
    let (r, _) = run_once(&dir.0, key);
    assert_eq!(
        fs::read(dir.path(TEMP)).ok(),
        Some(before),
        "{case}: removed or changed"
    );
    assert_eq!((r.writes, r.recovered), (0, 0), "{case}");
    let why = r.failure.expect("fail closed").to_string();
    assert!(
        why.contains(TEMP) && why.contains("nicht nachweisbar"),
        "{case}: {why}"
    );
}

/// CA09-HF02: NTFS hands identical file IDs out again, so no identity recorded
/// earlier can prove which file this is. The limit case covers every reuse: the
/// very object the writer created, with its own content, still stays.
#[test]
fn even_our_own_leftover_is_left_to_the_owner() {
    let (dir, key) = (Dir::new(), Real::new());
    let old = strand_temp(&dir, &key);
    temp_stays(&dir, &key, "own object");
    assert!(published(&dir.0).is_none() && !dir.path(LOCK).exists());

    // The manual recovery path: move the file away, then export again.
    fs::rename(dir.path(TEMP), dir.path("moved aside")).unwrap();
    thread::sleep(Duration::from_millis(1100)); // the old frame is now older
    let (r, new) = run_once(&dir.0, &key);
    assert!(r.failure.is_none() && r.writes >= 1, "{:?}", r.failure);
    assert_ne!(new.unwrap(), old, "a stale snapshot must never reappear");
    assert_eq!(fs::read(dir.path("moved aside")).unwrap(), old);
}

/// CA09-HF01: content which anyone could have written proves nothing. These are
/// exactly what a foreign tool or a power loss leaves; neither may be removed.
#[test]
fn empty_and_zero_filled_files_are_never_removed() {
    let key = Real::new();
    let cases: [(&str, Vec<u8>); 4] = [
        (TEMP, vec![]),
        (TEMP, vec![0u8; 700]),
        (TEMP, vec![0u8; 16384]),
        (LOCK, vec![]),
    ];
    for (i, (name, content)) in cases.into_iter().enumerate() {
        let dir = Dir::new();
        fs::write(dir.path(name), &content).unwrap();
        // run_once ends a run which wrongly starts to publish, so the loss is shown.
        let (r, new) = run_once(&dir.0, &key);
        assert_eq!(
            fs::read(dir.path(name)).ok(),
            Some(content),
            "case {i}: removed"
        );
        assert_eq!((r.writes, r.recovered, new), (0, 0, None), "case {i}");
        let why = r.failure.expect("fail closed").to_string();
        assert!(
            why.contains(name) && why.contains("nicht nachweisbar"),
            "case {i}: {why}"
        );
    }
}

#[test]
fn anything_not_provably_ours_stays_and_blocks() {
    let key = Real::new();
    let own = signed_frame(&key);
    let other = signed_frame(&Real::new());
    let mut tampered = own.clone();
    let at = tampered
        .windows(11)
        .position(|w| w == b"\"payload\":\"")
        .unwrap()
        + 20;
    tampered[at] = if tampered[at] == b'A' { b'B' } else { b'A' };
    let cases: [(&str, Vec<u8>); 7] = [
        (TEMP, b"foreign".to_vec()),
        (TEMP, other),
        (TEMP, tampered),
        (TEMP, own[..own.len() - 2].to_vec()),
        (TEMP, vec![0u8; 16385]),
        (LOCK, b"foreign".to_vec()),
        (LOCK, own.clone()),
    ];
    for (i, (name, content)) in cases.into_iter().enumerate() {
        let dir = Dir::new();
        fs::write(dir.path(name), &content).unwrap();
        let (r, new) = run_once_failing(&dir.0, &key);
        assert!(r.failure.is_some(), "case {i}");
        assert_eq!((r.writes, r.recovered, new), (0, 0, None), "case {i}");
        assert_eq!(fs::read(dir.path(name)).unwrap(), content, "case {i}");
    }
}
fn run_once_failing(dir: &Path, key: &Real) -> (Report, Option<Vec<u8>>) {
    let (c, _rx) = controller();
    let mut e = export(dir, key);
    e.launch(&c, source, key.clone()).unwrap();
    let r = until(|| e.try_finish());
    (r, published(dir))
}

#[test]
fn hard_links_and_readonly_remnants_stay() {
    let key = Real::new();
    let dir = Dir::new();
    strand_temp(&dir, &key);
    fs::hard_link(dir.path(TEMP), dir.path("elsewhere")).unwrap();
    temp_stays(&dir, &key, "second name");
    assert!(dir.path("elsewhere").exists());

    let dir = Dir::new();
    strand_temp(&dir, &key);
    let mut p = fs::metadata(dir.path(TEMP)).unwrap().permissions();
    p.set_readonly(true);
    fs::set_permissions(dir.path(TEMP), p.clone()).unwrap();
    temp_stays(&dir, &key, "read only");
    #[allow(clippy::permissions_set_readonly_false)]
    p.set_readonly(false);
    fs::set_permissions(dir.path(TEMP), p).unwrap();
}

#[test]
fn second_writer_neither_takes_the_lock_nor_disturbs_the_first() {
    let (dir, key) = (Dir::new(), Real::new());
    let (c1, _r1) = controller();
    let mut first = export(&dir.0, &key);
    first.launch(&c1, source, key.clone()).unwrap();
    until(|| published(&dir.0));
    let (r, _) = run_once_failing(&dir.0, &key);
    assert!(r.failure.is_some() && r.writes == 0 && r.recovered == 0);
    let seen = published(&dir.0).unwrap();
    until(|| {
        if let Some(r) = first.try_finish() {
            panic!("first writer ended: {:?}", r.failure);
        }
        (published(&dir.0)? != seen).then_some(())
    });
    first.request_stop();
    let r = until(|| first.try_finish());
    assert!(r.failure.is_none(), "{:?}", r.failure);
}

/// What a power loss leaves: the lock of a running writer with its record. A
/// hard link taken while it runs keeps exactly that file object, which
/// delete-on-close then cannot remove.
fn strand_lock(dir: &Dir, key: &Real) {
    let (c, _rx) = controller();
    let mut e = export(&dir.0, key);
    e.launch(&c, source, key.clone()).unwrap();
    until(|| published(&dir.0));
    fs::hard_link(dir.path(LOCK), dir.path("kept")).unwrap();
    e.request_stop();
    let r = until(|| e.try_finish());
    assert!(r.failure.is_none(), "{:?}", r.failure);
    assert!(!dir.path(LOCK).exists());
    fs::rename(dir.path("kept"), dir.path(LOCK)).unwrap();
    fs::remove_file(dir.0.join(TARGET)).unwrap();
}

#[test]
fn own_lock_left_by_a_power_loss_is_recovered() {
    let (dir, key) = (Dir::new(), Real::new());
    strand_lock(&dir, &key);
    assert!(fs::read(dir.path(LOCK)).unwrap().starts_with(b"J04LOCK1\n"));
    let (r, new) = run_once(&dir.0, &key);
    assert!(r.failure.is_none(), "{:?}", r.failure);
    assert_eq!(r.recovered, 1);
    assert!(new.is_some() && !dir.path(LOCK).exists());
}

#[test]
fn a_lock_record_proves_only_its_own_file_and_key() {
    let key = Real::new();
    let source_dir = Dir::new();
    strand_lock(&source_dir, &key);
    let record = fs::read(source_dir.path(LOCK)).unwrap();
    let blocked = |dir: &Dir, key: &Real, content: &[u8], case: &str| {
        let (r, new) = run_once(&dir.0, key);
        assert_eq!(
            fs::read(dir.path(LOCK)).ok().as_deref(),
            Some(content),
            "{case}: removed"
        );
        assert_eq!((r.writes, r.recovered, new), (0, 0, None), "{case}");
        let why = r.failure.expect("fail closed").to_string();
        assert!(
            why.contains(LOCK) && why.contains("nicht nachweisbar"),
            "{case}: {why}"
        );
    };
    // A copy of a genuine record is another file object.
    let copy = Dir::new();
    fs::write(copy.path(LOCK), &record).unwrap();
    blocked(&copy, &key, &record, "copy");
    // Overwriting keeps the file object, so only the record decides.
    let mut tampered = record.clone();
    let last = tampered.len() - 10;
    tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
    for (case, content) in [
        ("tampered", tampered),
        ("truncated", record[..record.len() - 20].to_vec()),
        ("zeros", vec![0u8; record.len()]),
        ("emptied", vec![]),
    ] {
        fs::write(source_dir.path(LOCK), &content).unwrap();
        blocked(&source_dir, &key, &content, case);
    }
    let other = Dir::new();
    strand_lock(&other, &key);
    let kept = fs::read(other.path(LOCK)).unwrap();
    blocked(&other, &Real::new(), &kept, "other key");
}

#[test]
fn an_unproven_lock_blocks_and_keeps_the_leftover() {
    let (dir, key) = (Dir::new(), Real::new());
    let own = strand_temp(&dir, &key);
    fs::write(dir.path(LOCK), b"").unwrap();
    let (r, _) = run_once(&dir.0, &key);
    assert!(r.failure.is_some() && r.recovered == 0);
    assert_eq!(fs::read(dir.path(TEMP)).unwrap(), own);
}

#[test]
fn two_restarts_over_a_stale_lock_leave_exactly_one_writer() {
    for round in 0..5 {
        let (dir, key) = (Dir::new(), Real::new());
        strand_lock(&dir, &key);
        let (c1, _r1) = controller();
        let (c2, _r2) = controller();
        let mut writers = [export(&dir.0, &key), export(&dir.0, &key)];
        writers[0].launch(&c1, source, key.clone()).unwrap();
        writers[1].launch(&c2, source, key.clone()).unwrap();
        let (loser, report) =
            until(|| (0..2).find_map(|i| writers[i].try_finish().map(|r| (i, r))));
        assert!(
            report.failure.is_some() && report.writes == 0,
            "round {round}"
        );
        let winner = &mut writers[1 - loser];
        until(|| published(&dir.0));
        assert!(winner.try_finish().is_none(), "round {round}: both failed");
        winner.request_stop();
        let r = until(|| winner.try_finish());
        assert!(
            r.failure.is_none() && r.writes >= 1,
            "round {round}: {:?}",
            r.failure
        );
        assert!(!dir.path(LOCK).exists(), "round {round}");
    }
}

/// Run by hand against real leftovers, which are only read and copied:
/// J04_REMNANT=<.j04-c3d.tmp> J04_PUBKEY=<j04-pubkey.b64>
#[test]
#[ignore = "needs J04_REMNANT and J04_PUBKEY"]
fn a_given_remnant_is_judged_with_the_public_key_only() {
    let remnant = fs::read(std::env::var_os("J04_REMNANT").unwrap()).unwrap();
    let line = fs::read_to_string(std::env::var_os("J04_PUBKEY").unwrap()).unwrap();
    let url: String = line
        .trim()
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_");
    let public = Public::import(ferrum_core::j04::codec::b64url_decode(&url).unwrap());
    let dir = Dir::new();
    fs::write(dir.path(TEMP), &remnant).unwrap();
    let (c, _rx) = controller();
    let mut e = Export::new(
        dir.0.clone(),
        Approval {
            name: "public only".into(),
            fingerprint: public.fingerprint().unwrap(),
        },
        [0; 16],
    )
    .unwrap();
    e.launch(&c, source, public).unwrap();
    let r = until(|| e.try_finish());
    println!(
        "remnant {} bytes: recovered={} writes={} left={} end={:?}",
        remnant.len(),
        r.recovered,
        r.writes,
        dir.path(TEMP).exists(),
        r.failure.map(|x| x.to_string())
    );
    // Its signature is genuine; that still does not say who made this file.
    assert_eq!((r.recovered, r.writes), (0, 0));
    assert_eq!(fs::read(dir.path(TEMP)).unwrap(), remnant);
    assert!(published(&dir.0).is_none());
}

/// Verifies like the bound key and cannot sign anything.
#[derive(Clone)]
struct Public(Arc<Vec<u8>>);
impl Public {
    fn import(spki: Vec<u8>) -> Self {
        assert_eq!(
            (spki.len(), spki[26]),
            (91, 4),
            "P-256 SubjectPublicKeyInfo"
        );
        Self(Arc::new(spki))
    }
}
impl BoundKey for Public {
    fn fingerprint(&self) -> io::Result<[u8; 32]> {
        ferrum_core::j04::key::sha256(&self.0)
    }
    fn sign(&self, _: &[u8]) -> io::Result<[u8; 64]> {
        Err(io::Error::other("public key only"))
    }
    fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
        use windows_sys::Win32::Security::Cryptography::*;
        let hash = ferrum_core::j04::key::sha256(data)?;
        let mut blob = Vec::new();
        blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
        blob.extend_from_slice(&32u32.to_le_bytes());
        blob.extend_from_slice(&self.0[27..]);
        // SAFETY: handles are created, used and closed here; buffers are live.
        unsafe {
            let (mut alg, mut key) = (std::ptr::null_mut(), std::ptr::null_mut());
            assert!(
                BCryptOpenAlgorithmProvider(
                    &mut alg,
                    BCRYPT_ECDSA_P256_ALGORITHM,
                    std::ptr::null(),
                    0
                ) >= 0
            );
            assert!(
                BCryptImportKeyPair(
                    alg,
                    std::ptr::null_mut(),
                    BCRYPT_ECCPUBLIC_BLOB,
                    &mut key,
                    blob.as_ptr(),
                    blob.len() as u32,
                    0
                ) >= 0
            );
            let status = BCryptVerifySignature(
                key,
                std::ptr::null(),
                hash.as_ptr(),
                32,
                signature.as_ptr(),
                64,
                0,
            );
            BCryptDestroyKey(key);
            BCryptCloseAlgorithmProvider(alg, 0);
            Ok(status >= 0)
        }
    }
}
impl ExistingOnly for Public {
    fn open_existing(&mut self, _: &str) -> io::Result<Box<dyn BoundKey>> {
        Ok(Box::new(self.clone()))
    }
}

/// CA09-HF02 (B1): a genuine frame says who signed the bytes, not who made this
/// file. A copy in another file object must stay.
#[test]
fn a_byte_copy_of_our_own_frame_in_another_file_stays() {
    let key = Real::new();
    let own = signed_frame(&key);
    let dir = Dir::new();
    fs::write(dir.path(TEMP), &own).unwrap();
    let (r, _) = run_once(&dir.0, &key);
    assert_eq!(
        fs::read(dir.path(TEMP)).ok(),
        Some(own),
        "the copy was removed"
    );
    assert_eq!((r.writes, r.recovered), (0, 0));
    let why = r.failure.expect("fail closed").to_string();
    assert!(
        why.contains(TEMP) && why.contains("nicht nachweisbar"),
        "{why}"
    );
}

/// The lock is the only file ever removed. Proof and removal share one
/// exclusive handle: while it is checked, nobody can move or replace it.
#[test]
fn the_lock_cannot_be_swapped_between_proof_and_removal() {
    #[derive(Clone)]
    struct Swap(Real, PathBuf, Arc<Mutex<Vec<(bool, bool, bool)>>>);
    impl ExistingOnly for Swap {
        fn open_existing(&mut self, _: &str) -> io::Result<Box<dyn BoundKey>> {
            Ok(Box::new(self.clone()))
        }
    }
    impl BoundKey for Swap {
        fn fingerprint(&self) -> io::Result<[u8; 32]> {
            self.0.fingerprint()
        }
        fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
            self.0.sign(data)
        }
        fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
            self.0.attest(record)
        }
        fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
            if data.starts_with(b"J04LOCK1\n") {
                let lock = self.1.join(LOCK);
                self.2.lock().unwrap().push((
                    fs::rename(&lock, self.1.join("swapped")).is_ok(),
                    fs::remove_file(&lock).is_ok(),
                    fs::write(&lock, b"foreign").is_ok(),
                ));
            }
            self.0.verifies(data, signature)
        }
    }
    let (dir, key) = (Dir::new(), Real::new());
    strand_lock(&dir, &key);
    let tries = Arc::new(Mutex::new(Vec::new()));
    let (c, _rx) = controller();
    let mut e = export(&dir.0, &key);
    e.launch(&c, source, Swap(key.clone(), dir.0.clone(), tries.clone()))
        .unwrap();
    until(|| published(&dir.0));
    e.request_stop();
    let r = until(|| e.try_finish());
    assert!(r.failure.is_none() && r.recovered == 1, "{:?}", r.failure);
    assert_eq!(*tries.lock().unwrap(), [(false, false, false)]);
}

/// A junction needs no privilege; whatever it points to must stay.
#[test]
fn a_junction_under_a_reserved_name_is_left_alone() {
    for name in [TEMP, LOCK] {
        let (dir, key) = (Dir::new(), Real::new());
        fs::create_dir(dir.path("elsewhere")).unwrap();
        fs::write(dir.path("elsewhere").join("keep"), b"keep").unwrap();
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.path(name))
            .arg(dir.path("elsewhere"))
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let (r, new) = run_once(&dir.0, &key);
        assert!(r.failure.is_some() && new.is_none(), "{name}");
        assert_eq!((r.writes, r.recovered), (0, 0), "{name}");
        assert!(fs::symlink_metadata(dir.path(name)).is_ok(), "{name}");
        assert_eq!(
            fs::read(dir.path("elsewhere").join("keep")).unwrap(),
            b"keep"
        );
        fs::remove_dir(dir.path(name)).unwrap();
    }
}

/// Child of the next test. Blocks between the last check and the rename.
#[test]
#[ignore = "helper process, started by killed_writer_leaves_nothing_behind"]
fn stall_before_rename() {
    let Some(dir) = std::env::var_os("J04_STALL_DIR").map(PathBuf::from) else {
        return;
    };
    #[derive(Clone)]
    struct Stall(Real, PathBuf);
    impl ExistingOnly for Stall {
        fn open_existing(&mut self, _: &str) -> io::Result<Box<dyn BoundKey>> {
            Ok(Box::new(self.clone()))
        }
    }
    impl BoundKey for Stall {
        fn fingerprint(&self) -> io::Result<[u8; 32]> {
            self.0.fingerprint()
        }
        fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
            self.0.attest(record)
        }
        fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
            let marker = self.1.join("stalled");
            ON_ADMITTED.with(|hook| {
                hook.set(Some(Box::new(move || {
                    fs::write(marker, b"").unwrap();
                    thread::sleep(Duration::from_secs(60));
                })))
            });
            self.0.sign(data)
        }
    }
    let key = Real::new();
    let (c, _rx) = controller();
    let mut e = export(&dir, &key);
    e.launch(&c, source, Stall(key, dir.clone())).unwrap();
    thread::sleep(Duration::from_secs(60));
}

#[test]
fn killed_writer_leaves_nothing_behind() {
    let dir = Dir::new();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "stall_before_rename", "--ignored"])
        .env("J04_STALL_DIR", &dir.0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| dir.path("stalled").exists().then_some(()));
    assert!(dir.path(LOCK).exists(), "the child really is mid-publish");
    child.kill().unwrap(); // TerminateProcess: no destructor runs
    child.wait().unwrap();
    until(|| (!dir.path(TEMP).exists() && !dir.path(LOCK).exists()).then_some(()));
    assert!(published(&dir.0).is_none());
    let (r, new) = run_once(&dir.0, &Real::new());
    assert!(r.failure.is_none() && r.recovered == 0 && new.is_some());
}

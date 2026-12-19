//! The session token (ADR 0102) against the real receiver and its mock
//! SFTPGo, both built in DLA Collab, on loopback only. Ignored by default:
//! the mock, a receiver with ordinary sessions and one with short sessions
//! must be running first, and the tests are run one at a time (`--ignored
//! --test-threads=1`).
//!
//! The tests read `DLA_E2E_DOWNLOADS` and `DLA_E2E_SHORT_DOWNLOADS` (the two
//! downloads listeners, `127.0.0.1:<port>`), `DLA_E2E_SHORT_SECONDS`,
//! `DLA_E2E_BACKOFF_SECONDS`, `DLA_E2E_MOCK` (the mock SFTPGo) and
//! `DLA_E2E_DLSITE` (the folder the mock serves as `/dlsite`). Each test
//! talks to the receiver through a pass-through on loopback that writes down
//! each request and how it signed in, in one list with the store's saves.

use std::{
    fs,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use dla_application::{
    delivery::{DeliveryControl, DeliveryError, DeliveryTransfer},
    remembered_sign_in::{
        KeptSignIn, RememberedSignIn, RememberedSignInError, RememberedSignInService,
        RememberedSignInStore, RememberedStep, SessionToken, SignInArchive, SignInEnd,
    },
};
use dla_domain::delivery::{DeliveryArchive, DeliveryPhase, DeliveryProblem};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{DeliveryClient, Endpoint, FileTransfer};

/// The mock SFTPGo's own demo accounts and password.
const ACCOUNT: &str = "demo-a";
const OTHER: &str = "demo-b";
const PASSWORD: &str = "local-demo";

/// The tests share the receiver's accounts, so they run one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; see this file's header"))
}

fn seconds(name: &str) -> u64 {
    setting(name).parse().unwrap()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Requests and saves in order, with tokens named `t1`, `t2`, ... in the
/// order they were first seen.
#[derive(Default)]
struct Trace {
    lines: Vec<String>,
    tokens: Vec<String>,
}

type Shared = Arc<Mutex<Trace>>;

impl Trace {
    fn name(&mut self, token: &str) -> String {
        let index = match self.tokens.iter().position(|seen| seen == token) {
            Some(index) => index,
            None => {
                self.tokens.push(token.to_owned());
                self.tokens.len() - 1
            }
        };
        format!("t{}", index + 1)
    }
}

fn take(trace: &Shared) -> Vec<String> {
    std::mem::take(&mut trace.lock().unwrap().lines)
}

fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
}

/// One request head as a trace line: `GET /v1/list bearer t2`.
fn describe(head: &[u8], trace: &Shared) -> String {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let method = request.next().unwrap_or_default();
    let path = request
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    let signer = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| {
            let value = value.trim();
            if let Some(token) = value.strip_prefix("Bearer ") {
                format!("bearer {}", trace.lock().unwrap().name(token))
            } else if let Some(basic) = value.strip_prefix("Basic ") {
                let decoded = STANDARD.decode(basic).unwrap_or_default();
                let account = String::from_utf8_lossy(&decoded)
                    .split(':')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                format!("basic {account}")
            } else {
                "other".to_owned()
            }
        })
        .unwrap_or_else(|| "nothing".to_owned());
    format!("{method} {path} {signer}")
}

/// A pass-through on loopback in front of `target`. Answers the base address
/// a client uses.
fn recorder(target: &str, trace: &Shared) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let target = target.to_owned();
    let trace = Arc::clone(trace);
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let Ok(server) = TcpStream::connect(&target) else {
                continue;
            };
            let (mut from_client, mut to_server) =
                (client.try_clone().unwrap(), server.try_clone().unwrap());
            let (mut from_server, mut to_client) = (server, client);
            thread::spawn(move || {
                std::io::copy(&mut from_server, &mut to_client).ok();
                to_client.shutdown(Shutdown::Both).ok();
            });
            let trace = Arc::clone(&trace);
            thread::spawn(move || {
                let mut pending = Vec::new();
                let mut buffer = [0u8; 16 * 1024];
                loop {
                    let read = match from_client.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => read,
                    };
                    // The launcher's requests carry no body.
                    pending.extend_from_slice(&buffer[..read]);
                    while let Some(end) = find(&pending, b"\r\n\r\n") {
                        let head: Vec<u8> = pending.drain(..end + 4).collect();
                        let line = describe(&head, &trace);
                        trace.lock().unwrap().lines.push(line);
                    }
                    if to_server.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                }
                to_server.shutdown(Shutdown::Write).ok();
            });
        }
    });
    format!("http://127.0.0.1:{port}/v1")
}

/// Sends one of the mock SFTPGo's controls, such as `outage/start`.
fn mock(control: &str) {
    let mut stream = TcpStream::connect(setting("DLA_E2E_MOCK")).unwrap();
    write!(
        stream,
        "POST /mock/{control} HTTP/1.1\r\nHost: mock\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 204"), "{control}: {answer}");
}

/// Undoes a mock control when the test ends, also when it fails.
struct Undo(&'static str);

impl Drop for Undo {
    fn drop(&mut self) {
        mock(self.0);
    }
}

/// The store in memory: the entries it was given, and whether saving fails.
struct MemoryStore {
    trace: Shared,
    fail_save: Mutex<bool>,
    kept: Mutex<Option<(String, String, u64, u32)>>,
    written: Mutex<Vec<String>>,
}

impl MemoryStore {
    fn new(trace: &Shared) -> Arc<Self> {
        Arc::new(Self {
            trace: Arc::clone(trace),
            fail_save: Mutex::new(false),
            kept: Mutex::new(None),
            written: Mutex::new(Vec::new()),
        })
    }

    fn token(&self) -> Option<String> {
        self.kept
            .lock()
            .unwrap()
            .as_ref()
            .map(|kept| kept.1.clone())
    }

    fn name(&self) -> Option<String> {
        self.token()
            .map(|token| self.trace.lock().unwrap().name(&token))
    }

    fn ends_at(&self) -> Option<u64> {
        self.kept.lock().unwrap().as_ref().map(|kept| kept.2)
    }

    fn swaps(&self) -> Option<u32> {
        self.kept.lock().unwrap().as_ref().map(|kept| kept.3)
    }
}

impl RememberedSignInStore for MemoryStore {
    fn available(&self) -> bool {
        true
    }

    fn save(&self, sign_in: &RememberedSignIn) -> Result<(), RememberedSignInError> {
        if *self.fail_save.lock().unwrap() {
            return Err(RememberedSignInError::Failed("disk full".to_owned()));
        }
        let session = &sign_in.session;
        let mut trace = self.trace.lock().unwrap();
        let name = trace.name(&session.token);
        trace.lines.push(format!("save {name}"));
        drop(trace);
        self.written.lock().unwrap().push(format!(
            "{}\n{}\n{}\n{}",
            session.ends_at,
            sign_in.swaps,
            session.account,
            session.token.as_str()
        ));
        *self.kept.lock().unwrap() = Some((
            session.account.clone(),
            session.token.as_str().to_owned(),
            session.ends_at,
            sign_in.swaps,
        ));
        Ok(())
    }

    fn load(&self) -> Result<Option<RememberedSignIn>, RememberedSignInError> {
        Ok(self
            .kept
            .lock()
            .unwrap()
            .clone()
            .map(|(account, token, ends_at, swaps)| RememberedSignIn {
                session: SessionToken {
                    account,
                    token: Zeroizing::new(token),
                    ends_at,
                },
                swaps,
            }))
    }

    fn forget(&self) -> Result<(), RememberedSignInError> {
        *self.kept.lock().unwrap() = None;
        Ok(())
    }
}

/// One launcher run, wired as the launcher wires it.
struct Launcher {
    client: Arc<DeliveryClient>,
    service: Arc<RememberedSignInService>,
}

impl Launcher {
    fn start(base: &str, store: &Arc<MemoryStore>) -> Self {
        let client = Arc::new(DeliveryClient::new(Endpoint::self_test(base).unwrap()).unwrap());
        let service = Arc::new(RememberedSignInService::new(
            Arc::clone(store) as Arc<dyn RememberedSignInStore>,
            Arc::clone(&client) as Arc<dyn SignInArchive>,
        ));
        service.probe();
        let ended = Arc::downgrade(&service);
        client.on_session_ended(Arc::new(move |_account: &str| {
            if let Some(service) = ended.upgrade() {
                service.ended_by_archive().unwrap();
            }
        }));
        Self { client, service }
    }

    fn sign_in(&self, account: &str, stay: bool) -> KeptSignIn {
        self.service
            .sign_in(account, Zeroizing::new(PASSWORD.to_owned()), stay, now())
            .unwrap()
    }

    fn list(&self) -> Result<(), DeliveryProblem> {
        self.client.list("/dlsite").map(drop).map_err(problem)
    }
}

fn problem(error: DeliveryError) -> DeliveryProblem {
    match error {
        DeliveryError::Problem { problem, .. } => problem,
        other => panic!("not a problem: {other:?}"),
    }
}

/// A receiver, a trace of what reaches it, and the base address in front of
/// it.
struct Rig {
    trace: Shared,
    base: String,
}

impl Rig {
    fn new(listener: &str) -> Self {
        let trace = Shared::default();
        let base = recorder(&setting(listener), &trace);
        Self { trace, base }
    }

    fn ordinary() -> Self {
        Self::new("DLA_E2E_DOWNLOADS")
    }

    fn launcher(&self, store: &Arc<MemoryStore>) -> Launcher {
        Launcher::start(&self.base, store)
    }

    fn store(&self) -> Arc<MemoryStore> {
        MemoryStore::new(&self.trace)
    }

    /// A launcher signed in with "Stay signed in" ticked, and its store.
    fn signed_in(&self, account: &str) -> (Launcher, Arc<MemoryStore>) {
        let store = self.store();
        let launcher = self.launcher(&store);
        assert_eq!(launcher.sign_in(account, true), KeptSignIn::Kept);
        (launcher, store)
    }

    fn take(&self) -> Vec<String> {
        take(&self.trace)
    }
}

struct Go;

impl DeliveryControl for Go {
    fn check(&self) -> Result<(), DeliveryError> {
        Ok(())
    }
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_ticked_sign_in_keeps_only_a_token_that_lists_and_downloads() {
    let _one = one_at_a_time();
    let folder = std::path::Path::new(&setting("DLA_E2E_DLSITE")).join("2026-10");
    fs::create_dir_all(&folder).unwrap();
    let data: Vec<u8> = (0..2_000_000u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    fs::write(folder.join("sample.zip"), &data).unwrap();
    let rig = Rig::ordinary();

    let (launcher, store) = rig.signed_in(ACCOUNT);
    launcher.list().unwrap();
    let transfer = FileTransfer::with_range_bytes(Arc::clone(&launcher.client), 700_000);
    let target = tempfile::tempdir().unwrap();
    transfer
        .fetch(
            &DeliveryArchive {
                file_name: "sample.zip".to_owned(),
                size: data.len() as u64,
                sha256: hex::encode(Sha256::digest(&data)),
                remote_path: Some("/dlsite/2026-10/sample.zip".to_owned()),
                complete: false,
            },
            &target.path().to_string_lossy(),
            &Go,
            &mut |_: DeliveryPhase, _| {},
        )
        .unwrap();

    assert_eq!(fs::read(target.path().join("sample.zip")).unwrap(), data);
    assert_eq!(
        rig.take(),
        [
            "GET /v1 basic demo-a",
            "POST /v1/session basic demo-a",
            "save t1",
            "GET /v1/list bearer t1",
            "GET /v1/file bearer t1",
            "GET /v1/file bearer t1",
            "GET /v1/file bearer t1",
        ]
    );
    let written = store.written.lock().unwrap().clone();
    assert_eq!(written.len(), 1);
    assert!(!written[0].contains(PASSWORD));
    assert!(written[0].starts_with(&store.ends_at().unwrap().to_string()));
    let ends_at = store.ends_at().unwrap();
    assert!(ends_at > now() + 13 * 24 * 60 * 60 && ends_at <= now() + 14 * 24 * 60 * 60);
    assert_eq!(launcher.service.remembered_until(ACCOUNT), Some(ends_at));
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_restart_swaps_before_anything_else_and_keeps_the_end() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (first, store) = rig.signed_in(ACCOUNT);
    let ends_at = store.ends_at().unwrap();
    drop(first);
    rig.take();

    let launcher = rig.launcher(&store);
    assert_eq!(launcher.service.step(now()), RememberedStep::SignedIn);
    launcher.list().unwrap();

    assert_eq!(
        rig.take(),
        [
            "POST /v1/session/swap bearer t1",
            "save t2",
            "GET /v1/session bearer t2",
            "GET /v1/list bearer t2",
        ]
    );
    assert_eq!(store.ends_at(), Some(ends_at));
    assert_eq!(store.swaps(), Some(1));
    assert_eq!(launcher.service.remembered_until(ACCOUNT), Some(ends_at));
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_lost_swap_reply_costs_nothing_at_the_next_start() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (other, _other_store) = rig.signed_in(ACCOUNT);
    let (first, store) = rig.signed_in(ACCOUNT);
    drop(first);
    let kept = store.token().unwrap();

    // A start whose swap reply never arrived: the archive issued a token
    // that nobody kept.
    let lost = rig.launcher(&store);
    lost.client.swap(&kept).unwrap();
    drop(lost);
    rig.take();
    let launcher = rig.launcher(&store);
    assert_eq!(launcher.service.step(now()), RememberedStep::SignedIn);
    launcher.list().unwrap();

    let lines = rig.take();
    assert_eq!(lines[0], "POST /v1/session/swap bearer t2");
    assert_eq!(lines[1], format!("save {}", store.name().unwrap()));
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(other.list(), Ok(()));
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_new_token_the_store_cannot_keep_is_not_used_and_the_next_start_works() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (first, store) = rig.signed_in(ACCOUNT);
    drop(first);
    rig.take();

    *store.fail_save.lock().unwrap() = true;
    let unsaved = rig.launcher(&store);
    assert_eq!(unsaved.service.step(now()), RememberedStep::SignedIn);
    unsaved.list().unwrap();
    assert_eq!(
        rig.take(),
        [
            "POST /v1/session/swap bearer t1",
            "GET /v1/session bearer t1",
            "GET /v1/list bearer t1",
        ]
    );
    drop(unsaved);

    *store.fail_save.lock().unwrap() = false;
    let launcher = rig.launcher(&store);
    assert_eq!(launcher.service.step(now()), RememberedStep::SignedIn);
    launcher.list().unwrap();
    let lines = rig.take();
    assert_eq!(lines[0], "POST /v1/session/swap bearer t1");
    let saved = store.name().unwrap();
    assert_eq!(
        lines[1..],
        [
            format!("save {saved}"),
            format!("GET /v1/session bearer {saved}"),
            format!("GET /v1/list bearer {saved}"),
        ]
    );
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_paused_account_keeps_the_token_until_it_is_accepted_again() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (running, store) = rig.signed_in(OTHER);
    mock("accounts/demo-b/disable");
    let enable = Undo("accounts/demo-b/enable");

    // The receiver may still hold the account's SFTPGo token from the
    // sign-in for some minutes; the first request that SFTPGo refuses ends
    // that.
    let first = running
        .client
        .check_token(&store.token().unwrap())
        .map_err(problem);
    eprintln!("observed: GET /v1/session right after the pause answered {first:?}");
    assert_eq!(running.list(), Err(DeliveryProblem::AccountRefused));
    assert_eq!(running.client.signed_in_as().as_deref(), Some(OTHER));
    drop(running);

    let launcher = rig.launcher(&store);
    assert_eq!(launcher.service.step(now()), RememberedStep::Waiting);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert!(store.token().is_some());
    assert!(!launcher.service.notice());

    drop(enable);
    thread::sleep(Duration::from_millis(
        seconds("DLA_E2E_BACKOFF_SECONDS") * 1000 + 500,
    ));
    rig.take();
    assert_eq!(launcher.service.step(now() + 121), RememberedStep::SignedIn);
    launcher.list().unwrap();
    let saved = store.name().unwrap();
    assert_eq!(
        rig.take(),
        [
            format!("GET /v1/session bearer {saved}"),
            format!("GET /v1/list bearer {saved}"),
        ]
    );
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn an_outage_keeps_the_token() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (first, store) = rig.signed_in(ACCOUNT);
    drop(first);
    mock("outage/start");
    let end = Undo("outage/end");

    let launcher = rig.launcher(&store);
    let step = launcher.service.step(now());
    eprintln!("observed: a start during the outage answered {step:?}");
    match step {
        RememberedStep::Waiting => assert_eq!(launcher.client.signed_in_as(), None),
        RememberedStep::SignedIn => {
            assert_eq!(launcher.list(), Err(DeliveryProblem::Unavailable));
            assert_eq!(launcher.client.signed_in_as().as_deref(), Some(ACCOUNT));
        }
        other => panic!("a start during an outage: {other:?}"),
    }
    assert!(store.token().is_some());
    assert!(!launcher.service.notice());

    drop(end);
    if step == RememberedStep::Waiting {
        assert_eq!(launcher.service.step(now() + 121), RememberedStep::SignedIn);
    }
    assert_eq!(launcher.list(), Ok(()));
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn signing_out_ends_the_session_on_the_archive() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (launcher, store) = rig.signed_in(ACCOUNT);
    let token = store.token().unwrap();
    rig.take();

    launcher.service.sign_out(now()).unwrap();
    assert_eq!(store.token(), None);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(launcher.service.end_due(now()), 0);

    assert_eq!(rig.take(), ["DELETE /v1/session bearer t1"]);
    assert_eq!(
        launcher.client.check_token(&token).map_err(problem),
        Err(DeliveryProblem::SignInEnded)
    );
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn signing_out_of_all_devices_with_a_token_ends_the_other_devices() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (other, other_store) = rig.signed_in(ACCOUNT);
    let (launcher, store) = rig.signed_in(ACCOUNT);
    let mine = store.name().unwrap();
    rig.take();

    launcher.service.sign_out_everywhere().unwrap();

    assert_eq!(rig.take(), [format!("DELETE /v1/sessions bearer {mine}")]);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(store.token(), None);
    assert_eq!(other.list(), Err(DeliveryProblem::SignInEnded));
    assert_eq!(other_store.token(), None);
    assert!(other.service.notice());
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn signing_out_of_all_devices_with_the_password_ends_the_other_devices() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (other, other_store) = rig.signed_in(ACCOUNT);
    let store = rig.store();
    let launcher = rig.launcher(&store);
    assert_eq!(launcher.sign_in(ACCOUNT, false), KeptSignIn::NotAsked);
    assert!(launcher.service.can_sign_out_everywhere());
    rig.take();

    launcher.service.sign_out_everywhere().unwrap();

    assert_eq!(rig.take(), ["DELETE /v1/sessions basic demo-a"]);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(other.list(), Err(DeliveryProblem::SignInEnded));
    assert_eq!(other_store.token(), None);
    assert!(other.service.notice());
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn the_end_of_a_session_signs_out_with_the_notice() {
    let _one = one_at_a_time();
    let rig = Rig::new("DLA_E2E_SHORT_DOWNLOADS");
    let lifetime = seconds("DLA_E2E_SHORT_SECONDS");
    let (running, _store) = rig.signed_in(ACCOUNT);
    let (closed, closed_store) = rig.signed_in(ACCOUNT);
    drop(closed);
    let ends_at = closed_store.ends_at().unwrap();
    assert!(ends_at <= now() + lifetime + 1, "ends {ends_at}");
    while now() <= ends_at {
        thread::sleep(Duration::from_millis(250));
    }

    assert_eq!(running.list(), Err(DeliveryProblem::SignInEnded));
    assert!(running.service.notice());
    assert_eq!(running.client.signed_in_as(), None);

    rig.take();
    let launcher = rig.launcher(&closed_store);
    assert_eq!(
        launcher.service.step(now()),
        RememberedStep::Ended {
            end: SignInEnd::Over,
            sign_out: false
        }
    );
    assert!(launcher.service.notice());
    assert_eq!(closed_store.token(), None);
    assert_eq!(
        rig.take(),
        Vec::<String>::new(),
        "a token past its end is not sent"
    );
}

#[test]
#[ignore = "needs the real receiver; see this file's header"]
fn a_retired_token_sent_within_the_grace_minute_ends_nothing() {
    let _one = one_at_a_time();
    let rig = Rig::ordinary();
    let (other, _other_store) = rig.signed_in(ACCOUNT);
    let (first, store) = rig.signed_in(ACCOUNT);
    drop(first);
    let retired = store.token().unwrap();
    let launcher = rig.launcher(&store);
    assert_eq!(launcher.service.step(now()), RememberedStep::SignedIn);
    launcher.list().unwrap();

    assert_eq!(
        launcher.client.check_token(&retired).map_err(problem),
        Err(DeliveryProblem::SignInEnded)
    );

    assert_eq!(launcher.list(), Ok(()));
    assert_eq!(other.list(), Ok(()));
    assert_eq!(launcher.client.signed_in_as().as_deref(), Some(ACCOUNT));
}

//! Signing in and staying signed in against a stand-in for the receiver that
//! keeps sessions the way its contract says: a token per sign-in, swapped at
//! every start; the first use of a new token retires the one before it; a
//! retired token sent again ends every session of the account; swapping the
//! old token again replaces a new one never used, whose reply may have been
//! lost.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use dla_application::{
    delivery::DeliveryError,
    remembered_sign_in::{
        KeptSignIn, RememberedSignIn, RememberedSignInError, RememberedSignInService,
        RememberedSignInStore, RememberedStep, SessionToken, SignInArchive, SignInEnd,
    },
};
use dla_domain::delivery::DeliveryProblem;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::{DeliveryClient, Endpoint, OverlayClient};

const NOW: u64 = 1_800_000_000;
const TWO_WEEKS: u64 = 14 * 24 * 60 * 60;
const ACCOUNT: &str = "member";
const PASSWORD: &str = "correct-horse-7319";

struct Token {
    value: String,
    used: bool,
    retired: bool,
}

struct Session {
    account: String,
    ends_at: u64,
    tokens: Vec<Token>,
}

/// What the stand-in answers, and every request and save in order.
struct Receiver {
    sessions_on: bool,
    sessions: Vec<Session>,
    issued: u32,
    /// The archive's own account check refuses the account.
    refused: bool,
    unavailable: bool,
    throttled: bool,
    /// Every connection closes unanswered.
    offline: bool,
    /// The next request to this path is carried out, then left unanswered.
    lose_reply: Option<&'static str>,
    /// How often a retired token ended every session of its account.
    ended_everything: usize,
    log: Vec<String>,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            sessions_on: true,
            sessions: Vec::new(),
            issued: 0,
            refused: false,
            unavailable: false,
            throttled: false,
            offline: false,
            lose_reply: None,
            ended_everything: 0,
            log: Vec::new(),
        }
    }
}

/// A token's short name in the log, such as `t3`.
fn short(token: &str) -> String {
    let number = token
        .split('.')
        .nth(1)
        .and_then(|number| number.parse::<u32>().ok())
        .unwrap_or(0);
    format!("t{number}")
}

fn rfc3339(at: u64) -> String {
    OffsetDateTime::from_unix_timestamp(at as i64)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
}

enum Signer {
    Basic(bool),
    Bearer(String),
    Nothing,
}

type Answer = (u16, String);

fn refusal(status: u16, reason: &str) -> Answer {
    (
        status,
        format!(r#"{{"error":"refused","reason":"{reason}"}}"#),
    )
}

impl Receiver {
    fn mint(&mut self) -> String {
        self.issued += 1;
        let number = self.issued;
        format!("dla1.{number:022}.{number:043}")
    }

    fn issued(&self, account: &str, token: &str, ends_at: u64, status: u16) -> Answer {
        (
            status,
            format!(
                r#"{{"token":"{token}","username":"{account}","expires_at":"{}"}}"#,
                rfc3339(ends_at)
            ),
        )
    }

    /// Checks a token, retiring the ones before it at its first use.
    fn use_token(&mut self, raw: &str) -> Result<usize, Answer> {
        if self.throttled {
            return Err(refusal(429, "throttled"));
        }
        let Some((at, index)) = self.sessions.iter().enumerate().find_map(|(at, session)| {
            session
                .tokens
                .iter()
                .position(|token| token.value == raw)
                .map(|index| (at, index))
        }) else {
            return Err(refusal(401, "token"));
        };
        if self.sessions[at].ends_at <= NOW {
            self.sessions.remove(at);
            return Err(refusal(401, "token"));
        }
        if self.sessions[at].tokens[index].retired {
            let account = self.sessions[at].account.clone();
            self.sessions.retain(|session| session.account != account);
            self.ended_everything += 1;
            return Err(refusal(401, "token"));
        }
        let session = &mut self.sessions[at];
        if !session.tokens[index].used {
            for (other, token) in session.tokens.iter_mut().enumerate() {
                if other == index {
                    token.used = true;
                } else {
                    token.retired = true;
                }
            }
        }
        Ok(at)
    }

    /// A token checked, then its account checked by the archive.
    fn authorize(&mut self, raw: &str) -> Result<usize, Answer> {
        if self.unavailable {
            return Err(refusal(503, "unavailable"));
        }
        let at = self.use_token(raw)?;
        if self.refused {
            return Err(refusal(503, "refused"));
        }
        Ok(at)
    }

    fn signed_in(&mut self, signer: &Signer) -> Result<String, Answer> {
        match signer {
            Signer::Basic(true) => Ok(ACCOUNT.to_owned()),
            Signer::Bearer(raw) if self.sessions_on => {
                let at = self.authorize(raw)?;
                Ok(self.sessions[at].account.clone())
            }
            _ => Err(refusal(401, "credentials")),
        }
    }

    fn answer(&mut self, method: &str, endpoint: &str, signer: &Signer) -> Answer {
        let about = |sessions: bool| {
            (
                200,
                format!(
                    r#"{{"protocol":1,"root":"/","extra":[],"max_downloads":2,"sessions":{sessions}}}"#
                ),
            )
        };
        let session_path = endpoint.starts_with("/v1/session");
        if session_path && !self.sessions_on {
            return refusal(405, "unsupported");
        }
        match (method, endpoint) {
            ("GET", "/v1") => match self.signed_in(signer) {
                Ok(_) => about(self.sessions_on),
                Err(answer) => answer,
            },
            ("POST", "/v1/session") => match signer {
                Signer::Basic(true) if self.unavailable => refusal(503, "unavailable"),
                Signer::Basic(true) if self.refused => refusal(503, "refused"),
                Signer::Basic(true) => {
                    let token = self.mint();
                    let ends_at = NOW + TWO_WEEKS;
                    self.sessions.push(Session {
                        account: ACCOUNT.to_owned(),
                        ends_at,
                        tokens: vec![Token {
                            value: token.clone(),
                            used: false,
                            retired: false,
                        }],
                    });
                    self.issued(ACCOUNT, &token, ends_at, 201)
                }
                _ => refusal(401, "credentials"),
            },
            ("POST", "/v1/session/swap") => {
                let Signer::Bearer(raw) = signer else {
                    return refusal(401, "token_required");
                };
                if self.unavailable {
                    return refusal(503, "unavailable");
                }
                let at = match self.use_token(raw) {
                    Ok(at) => at,
                    Err(answer) => return answer,
                };
                let next = self.mint();
                let session = &mut self.sessions[at];
                let index = session
                    .tokens
                    .iter()
                    .position(|token| token.value == *raw)
                    .unwrap();
                session.tokens.truncate(index + 1);
                session.tokens.push(Token {
                    value: next.clone(),
                    used: false,
                    retired: false,
                });
                let (account, ends_at) = (session.account.clone(), session.ends_at);
                self.issued(&account, &next, ends_at, 200)
            }
            ("GET", "/v1/session") => {
                let Signer::Bearer(raw) = signer else {
                    return refusal(401, "token_required");
                };
                match self.authorize(raw) {
                    Ok(at) => (
                        200,
                        format!(
                            r#"{{"username":"{}","expires_at":"{}"}}"#,
                            self.sessions[at].account,
                            rfc3339(self.sessions[at].ends_at)
                        ),
                    ),
                    Err(answer) => answer,
                }
            }
            ("DELETE", "/v1/session") => {
                let Signer::Bearer(raw) = signer else {
                    return refusal(401, "token_required");
                };
                match self.use_token(raw) {
                    Ok(at) => {
                        self.sessions.remove(at);
                        (200, r#"{"message":"Signed out."}"#.to_owned())
                    }
                    Err(answer) => answer,
                }
            }
            ("DELETE", "/v1/sessions") => {
                let account = match signer {
                    Signer::Basic(true) => ACCOUNT.to_owned(),
                    Signer::Bearer(raw) => match self.use_token(raw) {
                        Ok(at) => self.sessions[at].account.clone(),
                        Err(answer) => return answer,
                    },
                    _ => return refusal(401, "credentials"),
                };
                self.sessions.retain(|session| session.account != account);
                (200, r#"{"message":"Signed out everywhere."}"#.to_owned())
            }
            ("GET", "/v1/list") => match self.signed_in(signer) {
                Ok(_) => (200, r#"{"path":"/dlsite","entries":[]}"#.to_owned()),
                Err(answer) => answer,
            },
            ("GET", "/v1/file") => match self.signed_in(signer) {
                Ok(_) => (200, "index".to_owned()),
                Err(answer) => answer,
            },
            _ => refusal(404, "not_found"),
        }
    }
}

fn serve(mut stream: TcpStream, receiver: &Mutex<Receiver>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() {
            return;
        }
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let endpoint = target
        .split_once('?')
        .map_or(target.as_str(), |(path, _)| path);
    let authorization = headers.get("authorization").cloned().unwrap_or_default();
    let (signer, shown) = if let Some(raw) = authorization.strip_prefix("Bearer ") {
        (Signer::Bearer(raw.to_owned()), short(raw))
    } else if let Some(pair) = authorization.strip_prefix("Basic ") {
        let right = STANDARD
            .decode(pair)
            .is_ok_and(|pair| pair == format!("{ACCOUNT}:{PASSWORD}").as_bytes());
        (Signer::Basic(right), "basic".to_owned())
    } else {
        (Signer::Nothing, "nothing".to_owned())
    };
    let mut receiver = receiver.lock().unwrap();
    if receiver.offline {
        return;
    }
    receiver.log.push(format!("{method} {endpoint} {shown}"));
    let (status, body) = receiver.answer(&method, endpoint, &signer);
    if receiver.lose_reply == Some(endpoint_name(endpoint)) {
        receiver.lose_reply = None;
        return;
    }
    drop(receiver);
    let head = format!(
        "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn endpoint_name(endpoint: &str) -> &'static str {
    match endpoint {
        "/v1/session/swap" => "/v1/session/swap",
        "/v1/session" => "/v1/session",
        "/v1/sessions" => "/v1/sessions",
        _ => "",
    }
}

#[derive(Clone)]
struct Rig {
    receiver: Arc<Mutex<Receiver>>,
    base: String,
}

impl Rig {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let receiver = Arc::new(Mutex::new(Receiver::default()));
        let shared = Arc::clone(&receiver);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let receiver = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &receiver));
            }
        });
        Self { receiver, base }
    }

    fn with<T>(&self, change: impl FnOnce(&mut Receiver) -> T) -> T {
        change(&mut self.receiver.lock().unwrap())
    }

    /// The log since the last look.
    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.receiver.lock().unwrap().log)
    }

    fn sessions(&self) -> usize {
        self.with(|receiver| receiver.sessions.len())
    }
}

/// A stand-in for the system's password store, never the real one. Its
/// saves go into the receiver's log, so their order shows.
struct MemoryStore {
    rig: Rig,
    fail_save: Mutex<bool>,
    kept: Mutex<Option<(String, String, u64, u32)>>,
    written: Mutex<Vec<String>>,
}

impl MemoryStore {
    fn new(rig: &Rig) -> Arc<Self> {
        Arc::new(Self {
            rig: rig.clone(),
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
            .map(|kept| short(&kept.1))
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
        self.rig
            .with(|receiver| receiver.log.push(format!("save {}", short(&session.token))));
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

/// One launcher run: its client, its sign-in service, and the client's hook
/// for a session the archive ended, wired as the launcher wires them.
struct Launcher {
    client: Arc<DeliveryClient>,
    service: Arc<RememberedSignInService>,
}

impl Launcher {
    fn start(rig: &Rig, store: &Arc<MemoryStore>) -> Self {
        let client =
            Arc::new(DeliveryClient::new(Endpoint::self_test(&rig.base).unwrap()).unwrap());
        let service = Arc::new(RememberedSignInService::new(
            Arc::clone(store) as Arc<dyn RememberedSignInStore>,
            Arc::clone(&client) as Arc<dyn SignInArchive>,
        ));
        service.probe();
        let ended = Arc::downgrade(&service);
        client.on_session_ended(Arc::new(move |_account: &str| {
            if let Some(service) = ended.upgrade() {
                assert!(service.ended_by_archive().unwrap());
            }
        }));
        Self { client, service }
    }

    fn sign_in(&self, stay: bool) -> KeptSignIn {
        self.service
            .sign_in(ACCOUNT, Zeroizing::new(PASSWORD.to_owned()), stay, NOW)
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

/// A launcher signed in with "Stay signed in" ticked, and its store.
fn signed_in(rig: &Rig) -> (Launcher, Arc<MemoryStore>) {
    let store = MemoryStore::new(rig);
    let launcher = Launcher::start(rig, &store);
    assert_eq!(launcher.sign_in(true), KeptSignIn::Kept);
    rig.take_log();
    (launcher, store)
}

#[test]
fn ticking_stay_signed_in_keeps_only_a_token_and_signs_in_with_it() {
    let rig = Rig::start();
    let store = MemoryStore::new(&rig);
    let launcher = Launcher::start(&rig, &store);

    assert_eq!(launcher.sign_in(true), KeptSignIn::Kept);
    launcher.list().unwrap();

    assert_eq!(
        rig.take_log(),
        [
            "GET /v1 basic",
            "POST /v1/session basic",
            "save t1",
            "GET /v1/list t1"
        ]
    );
    assert_eq!(launcher.client.signed_in_as().as_deref(), Some(ACCOUNT));
    assert_eq!(
        launcher.service.remembered_until(ACCOUNT),
        Some(NOW + TWO_WEEKS)
    );
    assert!(launcher.service.can_sign_out_everywhere());
    let written = store.written.lock().unwrap().clone();
    assert_eq!(written.len(), 1);
    assert!(written.iter().all(|entry| !entry.contains(PASSWORD)));
}

#[test]
fn without_the_tick_the_password_signs_in_for_this_run_only() {
    let rig = Rig::start();
    let store = MemoryStore::new(&rig);
    let launcher = Launcher::start(&rig, &store);

    assert_eq!(launcher.sign_in(false), KeptSignIn::NotAsked);
    launcher.list().unwrap();

    assert_eq!(rig.take_log(), ["GET /v1 basic", "GET /v1/list basic"]);
    assert_eq!(store.token(), None);
    assert_eq!(launcher.service.remembered_until(ACCOUNT), None);
}

#[test]
fn each_start_swaps_the_token_and_keeps_the_new_one_before_using_it() {
    let rig = Rig::start();
    let (first, store) = signed_in(&rig);
    drop(first);

    for (old, new) in [("t1", "t2"), ("t2", "t3")] {
        let launcher = Launcher::start(&rig, &store);
        assert_eq!(launcher.service.step(NOW), RememberedStep::SignedIn);
        launcher.list().unwrap();

        assert_eq!(
            rig.take_log(),
            [
                format!("POST /v1/session/swap {old}"),
                format!("save {new}"),
                format!("GET /v1/session {new}"),
                format!("GET /v1/list {new}"),
            ]
        );
    }
    assert_eq!(rig.with(|receiver| receiver.ended_everything), 0);
    assert_eq!(
        store.kept.lock().unwrap().as_ref().map(|kept| kept.3),
        Some(2)
    );
}

#[test]
fn a_lost_swap_reply_is_swapped_again_with_the_old_token() {
    let rig = Rig::start();
    let (first, store) = signed_in(&rig);
    drop(first);
    rig.with(|receiver| receiver.lose_reply = Some("/v1/session/swap"));

    let launcher = Launcher::start(&rig, &store);
    assert_eq!(launcher.service.step(NOW), RememberedStep::Waiting);
    assert_eq!(store.token().as_deref(), Some("t1"));
    assert_eq!(launcher.client.signed_in_as(), None);

    assert_eq!(launcher.service.step(NOW + 120), RememberedStep::SignedIn);
    launcher.list().unwrap();

    assert_eq!(
        rig.take_log(),
        [
            "POST /v1/session/swap t1",
            "POST /v1/session/swap t1",
            "save t3",
            "GET /v1/session t3",
            "GET /v1/list t3"
        ]
    );
    assert_eq!(rig.with(|receiver| receiver.ended_everything), 0);
    assert_eq!(rig.sessions(), 1);
}

#[test]
fn a_new_token_the_store_cannot_keep_is_never_sent() {
    let rig = Rig::start();
    let (first, store) = signed_in(&rig);
    drop(first);
    *store.fail_save.lock().unwrap() = true;

    let launcher = Launcher::start(&rig, &store);
    assert_eq!(launcher.service.step(NOW), RememberedStep::SignedIn);
    launcher.list().unwrap();
    assert_eq!(
        rig.take_log(),
        [
            "POST /v1/session/swap t1",
            "GET /v1/session t1",
            "GET /v1/list t1"
        ]
    );
    drop(launcher);

    *store.fail_save.lock().unwrap() = false;
    let launcher = Launcher::start(&rig, &store);
    assert_eq!(launcher.service.step(NOW), RememberedStep::SignedIn);
    assert_eq!(
        rig.take_log(),
        ["POST /v1/session/swap t1", "save t3", "GET /v1/session t3"]
    );
    assert_eq!(rig.with(|receiver| receiver.ended_everything), 0);
}

#[test]
fn a_session_the_archive_ended_is_forgotten_and_told() {
    let rig = Rig::start();
    let (launcher, store) = signed_in(&rig);
    rig.with(|receiver| receiver.sessions.clear());

    assert_eq!(launcher.list(), Err(DeliveryProblem::SignInEnded));

    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(store.token(), None);
    assert!(launcher.service.notice());
    assert_eq!(launcher.list(), Err(DeliveryProblem::SignInRequired));

    let (first, store) = signed_in(&rig);
    drop(first);
    rig.with(|receiver| receiver.sessions.clear());
    let launcher = Launcher::start(&rig, &store);
    assert_eq!(
        launcher.service.step(NOW),
        RememberedStep::Ended {
            end: SignInEnd::Archive,
            sign_out: false
        }
    );
    assert_eq!(store.token(), None);
    assert!(launcher.service.notice());
}

#[test]
fn a_sign_in_typed_while_an_end_is_on_its_way_stays() {
    let rig = Rig::start();
    let (launcher, store) = signed_in(&rig);
    let service = Arc::downgrade(&launcher.service);
    launcher
        .client
        .on_session_ended(Arc::new(move |_account: &str| {
            let service = service.upgrade().unwrap();
            // The member signs in between the client letting go of the ended
            // token and the launcher hearing of it.
            let password = Zeroizing::new(PASSWORD.to_owned());
            service.sign_in(ACCOUNT, password, true, NOW).unwrap();
            assert!(!service.ended_by_archive().unwrap());
        }));
    rig.with(|receiver| receiver.sessions.clear());

    assert_eq!(launcher.list(), Err(DeliveryProblem::SignInEnded));

    assert_eq!(launcher.client.signed_in_as().as_deref(), Some(ACCOUNT));
    assert_eq!(store.token().as_deref(), Some("t2"));
    assert!(!launcher.service.notice());
    assert_eq!(launcher.list(), Ok(()));
}

#[test]
fn overlays_use_the_same_token_and_its_end_signs_out() {
    let rig = Rig::start();
    let overlays = Rig::start();
    let (launcher, store) = signed_in(&rig);
    let client = OverlayClient::new(
        Endpoint::self_test(&overlays.base).unwrap(),
        Arc::clone(&launcher.client),
    )
    .unwrap();
    overlays.with(|receiver| {
        let token = rig.with(|archive| archive.sessions[0].tokens[0].value.clone());
        receiver.sessions.push(Session {
            account: ACCOUNT.to_owned(),
            ends_at: NOW + TWO_WEEKS,
            tokens: vec![Token {
                value: token,
                used: false,
                retired: false,
            }],
        });
    });

    assert_eq!(
        client.read("/overlays/dlsite/index.json", 5).unwrap(),
        b"index"
    );
    assert_eq!(overlays.take_log(), ["GET /v1/file t1"]);

    overlays.with(|receiver| receiver.sessions.clear());
    assert_eq!(
        client
            .read("/overlays/dlsite/index.json", 5)
            .map_err(problem),
        Err(DeliveryProblem::SignInEnded)
    );
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(store.token(), None);
    assert!(launcher.service.notice());
}

#[test]
fn a_refused_account_keeps_the_sign_in_until_it_is_accepted_again() {
    let rig = Rig::start();
    let (first, store) = signed_in(&rig);
    drop(first);
    rig.with(|receiver| receiver.refused = true);

    let launcher = Launcher::start(&rig, &store);
    assert_eq!(launcher.service.step(NOW), RememberedStep::Waiting);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(store.token().as_deref(), Some("t2"));
    assert!(!launcher.service.notice());

    rig.with(|receiver| receiver.refused = false);
    assert_eq!(launcher.service.step(NOW + 120), RememberedStep::SignedIn);
    assert_eq!(
        rig.take_log(),
        [
            "POST /v1/session/swap t1",
            "save t2",
            "GET /v1/session t2",
            "GET /v1/session t2"
        ]
    );

    rig.with(|receiver| receiver.refused = true);
    assert_eq!(launcher.list(), Err(DeliveryProblem::AccountRefused));
    assert_eq!(launcher.client.signed_in_as().as_deref(), Some(ACCOUNT));
    assert_eq!(store.token().as_deref(), Some("t2"));
    rig.with(|receiver| receiver.refused = false);
    launcher.list().unwrap();
    assert_eq!(rig.with(|receiver| receiver.ended_everything), 0);
}

#[test]
fn no_service_too_many_tries_or_no_connection_keep_the_token() {
    fn set(receiver: &mut Receiver, name: &str, on: bool) {
        match name {
            "unavailable" => receiver.unavailable = on,
            "throttled" => receiver.throttled = on,
            _ => receiver.offline = on,
        }
    }
    for name in ["unavailable", "throttled", "offline"] {
        let rig = Rig::start();
        let (first, store) = signed_in(&rig);
        drop(first);
        rig.with(|receiver| set(receiver, name, true));

        let launcher = Launcher::start(&rig, &store);
        assert_eq!(
            launcher.service.step(NOW),
            RememberedStep::Waiting,
            "{name}"
        );
        assert_eq!(launcher.client.signed_in_as(), None, "{name}");
        assert!(store.token().is_some(), "{name}");

        rig.with(|receiver| set(receiver, name, false));
        assert_eq!(
            launcher.service.step(NOW + 120),
            RememberedStep::SignedIn,
            "{name}"
        );
        assert_eq!(rig.with(|receiver| receiver.ended_everything), 0, "{name}");
    }
}

#[test]
fn signing_out_offline_signs_out_at_once_and_ends_the_session_once_back() {
    let rig = Rig::start();
    let (launcher, store) = signed_in(&rig);
    rig.with(|receiver| receiver.offline = true);

    launcher.service.sign_out(NOW).unwrap();

    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(store.token(), None);
    assert_eq!(launcher.service.end_due(NOW), 1);
    assert_eq!(rig.sessions(), 1);

    rig.with(|receiver| receiver.offline = false);
    assert_eq!(launcher.service.end_due(NOW + 120), 0);
    assert_eq!(rig.sessions(), 0);
    assert_eq!(rig.take_log(), ["DELETE /v1/session t1"]);
}

#[test]
fn signing_out_of_all_devices_with_a_token() {
    let rig = Rig::start();
    let (here, store) = signed_in(&rig);
    let (elsewhere, other_store) = signed_in(&rig);
    assert_eq!(rig.sessions(), 2);

    rig.with(|receiver| receiver.offline = true);
    assert_eq!(
        here.service.sign_out_everywhere().map_err(problem),
        Err(DeliveryProblem::Unreachable)
    );
    assert_eq!(here.client.signed_in_as().as_deref(), Some(ACCOUNT));
    assert!(store.token().is_some());
    assert_eq!(rig.sessions(), 2);

    rig.with(|receiver| receiver.offline = false);
    here.service.sign_out_everywhere().unwrap();
    assert_eq!(rig.take_log(), ["DELETE /v1/sessions t1"]);
    assert_eq!(rig.sessions(), 0);
    assert_eq!(here.client.signed_in_as(), None);
    assert_eq!(store.token(), None);
    assert!(!here.service.notice());

    assert_eq!(elsewhere.list(), Err(DeliveryProblem::SignInEnded));
    assert_eq!(other_store.token(), None);
    assert!(elsewhere.service.notice());
}

#[test]
fn signing_out_of_all_devices_with_the_password() {
    let rig = Rig::start();
    let (elsewhere, _) = signed_in(&rig);
    let launcher = Launcher::start(&rig, &MemoryStore::new(&rig));
    assert_eq!(launcher.sign_in(false), KeptSignIn::NotAsked);
    assert!(launcher.service.can_sign_out_everywhere());
    rig.take_log();

    launcher.service.sign_out_everywhere().unwrap();

    assert_eq!(rig.take_log(), ["DELETE /v1/sessions basic"]);
    assert_eq!(rig.sessions(), 0);
    assert_eq!(launcher.client.signed_in_as(), None);
    assert_eq!(elsewhere.list(), Err(DeliveryProblem::SignInEnded));
}

#[test]
fn a_receiver_without_tokens_signs_in_for_the_run_and_keeps_nothing() {
    let rig = Rig::start();
    rig.with(|receiver| receiver.sessions_on = false);
    let store = MemoryStore::new(&rig);
    let launcher = Launcher::start(&rig, &store);
    assert!(launcher.service.can_remember());

    assert_eq!(launcher.sign_in(true), KeptSignIn::NoTokens);
    launcher.list().unwrap();

    assert_eq!(rig.take_log(), ["GET /v1 basic", "GET /v1/list basic"]);
    assert_eq!(store.token(), None);
    assert!(store.written.lock().unwrap().is_empty());
    assert!(!launcher.service.can_remember());
    assert!(!launcher.service.can_sign_out_everywhere());
    assert_eq!(launcher.service.remembered_until(ACCOUNT), None);
}

#[test]
fn a_retired_token_sent_again_ends_every_session_as_the_contract_says() {
    let rig = Rig::start();
    let (first, store) = signed_in(&rig);
    drop(first);
    let launcher = Launcher::start(&rig, &store);
    assert_eq!(launcher.service.step(NOW), RememberedStep::SignedIn);

    let stale = DeliveryClient::new(Endpoint::self_test(&rig.base).unwrap()).unwrap();
    let old = rig.with(|receiver| receiver.sessions[0].tokens[0].value.clone());
    assert_eq!(
        stale.check_token(&old).map_err(problem),
        Err(DeliveryProblem::SignInEnded)
    );
    assert_eq!(rig.with(|receiver| receiver.ended_everything), 1);
    assert_eq!(launcher.list(), Err(DeliveryProblem::SignInEnded));
}

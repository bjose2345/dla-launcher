use std::{
    fmt,
    io::Read,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use dla_application::{
    delivery::DeliveryError,
    remembered_sign_in::{SessionToken, SignInArchive, Signer},
};
use dla_domain::delivery::DeliveryProblem;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::{
    Agent, Body,
    config::Config,
    http::{Response, Uri},
    tls::{Certificate, RootCerts, TlsConfig, TlsProvider},
    unversioned::{
        resolver::{ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use zeroize::Zeroizing;

/// The receiver's read-only downloads listener on its private address. The
/// connection itself goes to the local cloudflared forward.
pub const PRIVATE_DOWNLOADS: &str = "https://172.30.250.2:5009/v1";
pub const PRIVATE_OVERLAYS: &str = "https://172.30.250.2:5010/v1";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
// A slow but healthy link must still fit one range (about 55 KB/s).
const RANGE_TIMEOUT: Duration = Duration::from_secs(600);
/// Ending a session waits this long at most; it is tried again later.
const END_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_JSON_BYTES: u64 = 16 << 20;
const MAX_TOKEN_BYTES: usize = 200;

/// Where to open the TCP connection instead of the server's own address,
/// such as the local `cloudflared access tcp` listener. TLS is still verified
/// for the server's address. `None` means the forward is not ready yet.
pub type Dial = Arc<dyn Fn() -> Option<SocketAddr> + Send + Sync>;

#[derive(Clone)]
enum Target {
    Private {
        ca_pem: Arc<[u8]>,
        base: &'static str,
    },
    SelfTest {
        base: String,
    },
}

/// The downloads service: the private listener, trusted only through the
/// DLA upload CA, or a plain-HTTP loopback stand-in for the self-test.
#[derive(Clone)]
pub struct Endpoint {
    target: Target,
    dial: Option<Dial>,
}

impl Endpoint {
    pub fn private(ca_pem: Arc<[u8]>) -> Self {
        Self {
            target: Target::Private {
                ca_pem,
                base: PRIVATE_DOWNLOADS,
            },
            dial: None,
        }
    }

    pub fn overlays(ca_pem: Arc<[u8]>) -> Self {
        Self {
            target: Target::Private {
                ca_pem,
                base: PRIVATE_OVERLAYS,
            },
            dial: None,
        }
    }

    pub fn self_test(base: &str) -> Result<Self, DeliveryError> {
        let invalid = || {
            DeliveryError::problem(
                DeliveryProblem::Unavailable,
                "the self-test downloads address must be plain HTTP on loopback at /v1",
            )
        };
        let uri: Uri = base.parse().map_err(|_| invalid())?;
        let loopback = uri
            .host()
            .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
            .and_then(|host| host.parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        if uri.scheme_str() != Some("http")
            || !loopback
            || uri.path() != "/v1"
            || uri.query().is_some()
        {
            return Err(invalid());
        }
        Ok(Self {
            target: Target::SelfTest {
                base: base.to_owned(),
            },
            dial: None,
        })
    }

    pub fn through(mut self, dial: Dial) -> Self {
        self.dial = Some(dial);
        self
    }

    pub fn is_self_test(&self) -> bool {
        matches!(self.target, Target::SelfTest { .. })
    }

    pub(crate) fn base(&self) -> &str {
        match &self.target {
            Target::Private { base, .. } => base,
            Target::SelfTest { base } => base,
        }
    }

    pub(crate) fn agent(&self, body_timeout: Duration) -> Result<Agent, DeliveryError> {
        self.agent_with(CONNECT_TIMEOUT, RESPONSE_TIMEOUT, body_timeout)
    }

    /// For ending sessions, which must not keep the member waiting.
    fn quick_agent(&self) -> Result<Agent, DeliveryError> {
        self.agent_with(END_TIMEOUT, END_TIMEOUT, END_TIMEOUT)
    }

    fn agent_with(
        &self,
        connect: Duration,
        response: Duration,
        body_timeout: Duration,
    ) -> Result<Agent, DeliveryError> {
        let tls = match &self.target {
            Target::Private { ca_pem, .. } => {
                let ca = Certificate::from_pem(ca_pem).map_err(|_| {
                    DeliveryError::problem(
                        DeliveryProblem::Unavailable,
                        "the DLA upload CA is invalid",
                    )
                })?;
                TlsConfig::builder()
                    .provider(TlsProvider::Rustls)
                    .root_certs(RootCerts::new_with_certs(&[ca]))
                    .build()
            }
            Target::SelfTest { .. } => TlsConfig::default(),
        };
        let config = Agent::config_builder()
            .https_only(!self.is_self_test())
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_connect(Some(connect))
            .timeout_recv_response(Some(response))
            .timeout_recv_body(Some(body_timeout))
            .user_agent(concat!("dla-launcher/", env!("CARGO_PKG_VERSION")))
            .build();
        Ok(match &self.dial {
            Some(dial) => Agent::with_parts(
                config,
                DefaultConnector::default(),
                DialResolver(Arc::clone(dial)),
            ),
            None => config.into(),
        })
    }
}

struct DialResolver(Dial);

impl fmt::Debug for DialResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DialResolver")
    }
}

impl Resolver for DialResolver {
    fn resolve(
        &self,
        _uri: &Uri,
        _config: &Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let address = (self.0)().ok_or(ureq::Error::HostNotFound)?;
        let mut addresses = self.empty();
        addresses.push(address);
        Ok(addresses)
    }
}

/// Runs before a sign-in request, such as to open the cloudflared forward.
pub type Connect = Arc<dyn Fn() -> Result<(), DeliveryError> + Send + Sync>;

/// Told the account whose session the archive ended while a request used it.
pub type SessionEnded = Arc<dyn Fn(&str) + Send + Sync>;

fn basic(account: &str, password: &str) -> Zeroizing<String> {
    let pair = Zeroizing::new(format!("{account}:{password}"));
    Zeroizing::new(format!("Basic {}", STANDARD.encode(pair.as_bytes())))
}

fn bearer(token: &str) -> Zeroizing<String> {
    Zeroizing::new(format!("Bearer {token}"))
}

fn authorization(signer: &Signer) -> Zeroizing<String> {
    match signer {
        Signer::Password { account, password } => basic(account, password),
        Signer::Token(session) => bearer(&session.token),
    }
}

/// One entry of a folder listing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub directory: bool,
    pub modified: String,
}

#[derive(Deserialize)]
struct Listing {
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct About {
    #[serde(default)]
    sessions: bool,
}

#[derive(Deserialize)]
struct Issued {
    token: String,
    username: String,
    expires_at: String,
}

#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    reason: String,
    #[serde(default)]
    error: String,
}

/// One answered range of a file.
pub struct RangeReply {
    /// The whole file's size, from Content-Range.
    pub total: u64,
    pub last_modified: Option<String>,
    pub body: Body,
}

enum Method {
    Get,
    Post,
    Delete,
}

/// The downloads service, signed in. It is the one holder of what signs its
/// requests in: the typed password, kept only in memory, or a session token.
pub struct DeliveryClient {
    endpoint: Endpoint,
    json: Agent,
    files: Agent,
    quick: Agent,
    signer: Mutex<Option<Signer>>,
    connect: Option<Connect>,
    ended: Mutex<Option<SessionEnded>>,
}

impl DeliveryClient {
    pub fn new(endpoint: Endpoint) -> Result<Self, DeliveryError> {
        Ok(Self {
            json: endpoint.agent(RESPONSE_TIMEOUT)?,
            files: endpoint.agent(RANGE_TIMEOUT)?,
            quick: endpoint.quick_agent()?,
            endpoint,
            signer: Mutex::new(None),
            connect: None,
            ended: Mutex::new(None),
        })
    }

    /// Runs `connect` before every sign-in request.
    pub fn connecting_with(mut self, connect: Connect) -> Self {
        self.connect = Some(connect);
        self
    }

    /// Calls `ended` when the archive answers that the session a request
    /// used has ended. The client has stopped using it by then.
    pub fn on_session_ended(&self, ended: SessionEnded) {
        *self.ended.lock().expect("session hook lock") = Some(ended);
    }

    /// Checks a typed password and signs later requests in with it, for
    /// this run only.
    pub fn sign_in(
        &self,
        username: &str,
        password: Zeroizing<String>,
    ) -> Result<(), DeliveryError> {
        let account = username.trim();
        self.check_password(account, &password)?;
        self.hold(Signer::Password {
            account: account.to_owned(),
            password,
        });
        Ok(())
    }

    pub fn signed_in_as(&self) -> Option<String> {
        self.held_account()
    }

    pub(crate) fn authorization(&self) -> Result<Zeroizing<String>, DeliveryError> {
        self.signer
            .lock()
            .expect("signer lock")
            .as_ref()
            .map(authorization)
            .ok_or_else(|| {
                DeliveryError::problem(DeliveryProblem::SignInRequired, "sign in to DLA first")
            })
    }

    /// The answer to a request signed in with `used`. When the archive says
    /// its session ended, the client stops using it and says so once.
    pub(crate) fn accepted(
        &self,
        used: &str,
        response: Response<Body>,
    ) -> Result<Response<Body>, DeliveryError> {
        expect_success(response).inspect_err(|error| {
            if matches!(
                error,
                DeliveryError::Problem {
                    problem: DeliveryProblem::SignInEnded,
                    ..
                }
            ) {
                self.session_ended(used);
            }
        })
    }

    fn session_ended(&self, used: &str) {
        let account = {
            let mut signer = self.signer.lock().expect("signer lock");
            let current = signer.as_ref().is_some_and(|held| {
                matches!(held, Signer::Token(_)) && *authorization(held) == *used
            });
            current
                .then(|| signer.take())
                .flatten()
                .map(|held| held.account().to_owned())
        };
        let hook = self.ended.lock().expect("session hook lock").clone();
        if let (Some(account), Some(hook)) = (account, hook) {
            hook(&account);
        }
    }

    fn connect(&self) -> Result<(), DeliveryError> {
        self.connect.as_ref().map_or(Ok(()), |connect| connect())
    }

    fn issued(&self, response: Response<Body>) -> Result<SessionToken, DeliveryError> {
        let mut response = expect_success(response)?;
        let issued: Issued = read_json(&mut response)?;
        let Issued {
            token,
            username,
            expires_at,
        } = issued;
        let token = Zeroizing::new(token);
        let ends_at = OffsetDateTime::parse(&expires_at, &Rfc3339)
            .ok()
            .and_then(|at| u64::try_from(at.unix_timestamp()).ok())
            .filter(|at| *at > 0);
        let valid_token = !token.is_empty()
            && token.len() <= MAX_TOKEN_BYTES
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
        match ends_at {
            Some(ends_at)
                if valid_token
                    && !username.trim().is_empty()
                    && !username.contains(['\n', '\r']) =>
            {
                Ok(SessionToken {
                    account: username,
                    token,
                    ends_at,
                })
            }
            _ => Err(DeliveryError::problem(
                DeliveryProblem::Unavailable,
                "the downloads service sent an invalid sign-in",
            )),
        }
    }

    pub fn list(&self, path: &str) -> Result<Vec<Entry>, DeliveryError> {
        let (response, used) = self.signed_in(&self.json, "/list", path, &[])?;
        let mut response = self.accepted(&used, response)?;
        let listing: Listing = read_json(&mut response)?;
        Ok(listing.entries)
    }

    /// Reads a small file whole, such as a `_manifest.json`.
    pub fn read_small(&self, path: &str, limit: u64) -> Result<Vec<u8>, DeliveryError> {
        let (response, used) = self.signed_in(&self.json, "/file", path, &[])?;
        let mut response = self.accepted(&used, response)?;
        let mut data = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(limit + 1)
            .read_to_end(&mut data)
            .map_err(unreachable)?;
        if data.len() as u64 > limit {
            return Err(DeliveryError::problem(
                DeliveryProblem::Unavailable,
                format!("{path} is larger than expected"),
            ));
        }
        Ok(data)
    }

    /// Requests `length` bytes of a file from `offset`. `if_range` is the
    /// Last-Modified of the first answer, so a file replaced meanwhile is
    /// refused rather than mixed.
    pub fn range(
        &self,
        path: &str,
        offset: u64,
        length: u64,
        if_range: Option<&str>,
    ) -> Result<RangeReply, DeliveryError> {
        let range = format!("bytes={}-{}", offset, offset + length - 1);
        let mut headers = vec![("Range", range)];
        if let Some(value) = if_range {
            headers.push(("If-Range", value.to_owned()));
        }
        let (response, used) = self.signed_in(&self.files, "/file", path, &headers)?;
        if response.status().as_u16() == 200 && if_range.is_some() {
            return Err(DeliveryError::problem(
                DeliveryProblem::Unavailable,
                "the archive changed on the server during the download",
            ));
        }
        let response = self.accepted(&used, response)?;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let total = header("Content-Range")
            .and_then(|value| content_range(&value, offset))
            .ok_or_else(|| {
                DeliveryError::problem(
                    DeliveryProblem::Unavailable,
                    "the server sent an unexpected range",
                )
            })?;
        let last_modified = header("Last-Modified");
        Ok(RangeReply {
            total,
            last_modified,
            body: response.into_body(),
        })
    }

    fn signed_in(
        &self,
        agent: &Agent,
        endpoint: &str,
        path: &str,
        headers: &[(&str, String)],
    ) -> Result<(Response<Body>, Zeroizing<String>), DeliveryError> {
        let authorization = self.authorization()?;
        let query = format!(
            "{endpoint}?path={}",
            utf8_percent_encode(path, NON_ALPHANUMERIC)
        );
        let response = self.send(agent, Method::Get, &query, headers, &authorization)?;
        Ok((response, authorization))
    }

    fn send(
        &self,
        agent: &Agent,
        method: Method,
        endpoint: &str,
        headers: &[(&str, String)],
        authorization: &str,
    ) -> Result<Response<Body>, DeliveryError> {
        let uri = format!("{}{endpoint}", self.endpoint.base());
        let answer = match method {
            Method::Get => {
                let mut request = agent.get(uri).header("Authorization", authorization);
                for (name, value) in headers {
                    request = request.header(*name, value);
                }
                request.call()
            }
            Method::Delete => agent
                .delete(uri)
                .header("Authorization", authorization)
                .call(),
            Method::Post => agent
                .post(uri)
                .header("Authorization", authorization)
                .send_empty(),
        };
        answer.map_err(unreachable)
    }
}

impl SignInArchive for DeliveryClient {
    fn check_password(&self, account: &str, password: &str) -> Result<bool, DeliveryError> {
        self.connect()?;
        let response = self.send(&self.json, Method::Get, "", &[], &basic(account, password))?;
        let mut response = expect_success(response)?;
        // A receiver before session tokens answers without the field.
        Ok(read_json::<About>(&mut response).is_ok_and(|about| about.sessions))
    }

    fn open_session(&self, account: &str, password: &str) -> Result<SessionToken, DeliveryError> {
        self.connect()?;
        let response = self.send(
            &self.json,
            Method::Post,
            "/session",
            &[],
            &basic(account, password),
        )?;
        self.issued(response)
    }

    fn swap(&self, token: &str) -> Result<SessionToken, DeliveryError> {
        self.connect()?;
        let response = self.send(
            &self.json,
            Method::Post,
            "/session/swap",
            &[],
            &bearer(token),
        )?;
        self.issued(response)
    }

    fn check_token(&self, token: &str) -> Result<(), DeliveryError> {
        self.connect()?;
        let response = self.send(&self.json, Method::Get, "/session", &[], &bearer(token))?;
        expect_success(response).map(drop)
    }

    fn end_session(&self, token: &str) -> Result<(), DeliveryError> {
        self.connect()?;
        let response = self.send(&self.quick, Method::Delete, "/session", &[], &bearer(token))?;
        expect_success(response).map(drop)
    }

    fn end_every_session(&self) -> Result<(), DeliveryError> {
        let authorization = self.authorization()?;
        self.connect()?;
        // Not the quick agent: with a password the archive asks SFTPGo first.
        let response = self.send(&self.json, Method::Delete, "/sessions", &[], &authorization)?;
        self.accepted(&authorization, response).map(drop)
    }

    fn hold(&self, signer: Signer) {
        *self.signer.lock().expect("signer lock") = Some(signer);
    }

    fn release(&self) -> Option<Signer> {
        self.signer.lock().expect("signer lock").take()
    }

    fn held_account(&self) -> Option<String> {
        self.signer
            .lock()
            .expect("signer lock")
            .as_ref()
            .map(|signer| signer.account().to_owned())
    }
}

pub(crate) fn unreachable(error: impl fmt::Display) -> DeliveryError {
    DeliveryError::problem(DeliveryProblem::Unreachable, error.to_string())
}

fn read_json<T: serde::de::DeserializeOwned>(
    response: &mut Response<Body>,
) -> Result<T, DeliveryError> {
    let mut data = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON_BYTES)
        .read_to_end(&mut data)
        .map_err(unreachable)?;
    serde_json::from_slice(&data).map_err(|_| {
        DeliveryError::problem(
            DeliveryProblem::Unavailable,
            "the downloads service sent an invalid answer",
        )
    })
}

/// Turns a refusal from the downloads service into its stable problem.
pub(crate) fn expect_success(
    mut response: Response<Body>,
) -> Result<Response<Body>, DeliveryError> {
    let status = response.status().as_u16();
    if matches!(status, 200 | 201 | 206) {
        return Ok(response);
    }
    let refusal: Refusal = read_json(&mut response).unwrap_or(Refusal {
        reason: String::new(),
        error: String::new(),
    });
    let problem = match (status, refusal.reason.as_str()) {
        (401, "token") => DeliveryProblem::SignInEnded,
        (401, _) => DeliveryProblem::Credentials,
        (429, "busy") => DeliveryProblem::Busy,
        (429, _) => DeliveryProblem::TooManyAttempts,
        (403, "allowance") => DeliveryProblem::Allowance,
        (403, "forbidden") => DeliveryProblem::Forbidden,
        (400 | 403 | 404, _) => DeliveryProblem::NotInArchive,
        (502 | 504, _) => DeliveryProblem::Unreachable,
        (503, "refused") => DeliveryProblem::AccountRefused,
        _ => DeliveryProblem::Unavailable,
    };
    let detail = if refusal.error.is_empty() {
        format!("the downloads service answered {status}")
    } else {
        refusal.error
    };
    Err(DeliveryError::problem(problem, detail))
}

/// The total size from `bytes start-end/total`, if it starts at `offset`.
fn content_range(value: &str, offset: u64) -> Option<u64> {
    let range = value.strip_prefix("bytes ")?;
    let (span, total) = range.split_once('/')?;
    let (start, _) = span.split_once('-')?;
    (start.parse::<u64>().ok()? == offset).then_some(())?;
    total.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_content_ranges() {
        assert_eq!(content_range("bytes 100-199/1000", 100), Some(1000));
        assert_eq!(content_range("bytes 100-199/1000", 0), None);
        assert_eq!(content_range("bytes */1000", 0), None);
        assert_eq!(content_range("items 0-1/2", 0), None);
    }

    #[test]
    fn the_self_test_address_is_loopback_http_only() {
        assert!(Endpoint::self_test("http://127.0.0.1:9092/v1").is_ok());
        assert!(Endpoint::self_test("http://[::1]:9092/v1").is_ok());
        for refused in [
            "https://127.0.0.1:9092/v1",
            "http://10.0.0.1:9092/v1",
            "http://example.org/v1",
            "http://127.0.0.1:9092/dav",
            "http://127.0.0.1:9092/v1?x=1",
        ] {
            assert!(Endpoint::self_test(refused).is_err(), "{refused}");
        }
    }
}

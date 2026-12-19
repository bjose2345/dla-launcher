//! Signing in to the archive, and staying signed in on this computer
//! (ADR 0101, ADR 0102).
//!
//! The member types the password once. Without "Stay signed in" it signs
//! the launcher's requests in only while it runs. With it, the archive
//! exchanges the password for a session token that ends two weeks after the
//! password was typed, and the system's password store keeps the token, the
//! account and that end, never the password.
//!
//! One token is in use at a time, held by the archive port. At every start
//! the kept token is swapped for a new one, and the new one is kept before
//! it is first used: a token sent again after its successor was used ends
//! every session of the account. When the new one cannot be kept, this run
//! goes on with the old one and the new one is never sent. The archive
//! ending the session forgets it at once; a refusal of the account, an
//! unavailable service or no connection keep it and try again later.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use dla_domain::delivery::DeliveryProblem;
use serde::Serialize;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::delivery::DeliveryError;

/// Seconds from one try to the next while the archive or the password store
/// cannot be reached: two minutes, then five, fifteen, and thirty from then
/// on.
const RETRY_AFTER: [u64; 4] = [2 * 60, 5 * 60, 15 * 60, 30 * 60];

/// A session token the archive issued for an account.
pub struct SessionToken {
    /// The account as the archive names it.
    pub account: String,
    pub token: Zeroizing<String>,
    /// Unix seconds when the archive ends the session, two weeks after the
    /// password was typed. Swapping the token keeps it.
    pub ends_at: u64,
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionToken")
            .field("ends_at", &self.ends_at)
            .finish_non_exhaustive()
    }
}

/// The sign-in the system's password store keeps.
#[derive(Debug)]
pub struct RememberedSignIn {
    pub session: SessionToken,
    /// How often the token was swapped since the password was typed, so the
    /// newest of several copies in the store can be told apart.
    pub swaps: u32,
}

/// What signs the launcher's requests in.
pub enum Signer {
    /// The typed password, kept only in memory while the launcher runs.
    Password {
        account: String,
        password: Zeroizing<String>,
    },
    Token(SessionToken),
}

impl Signer {
    pub fn account(&self) -> &str {
        match self {
            Self::Password { account, .. } => account,
            Self::Token(session) => &session.account,
        }
    }
}

impl fmt::Debug for Signer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Password { .. } => "Signer::Password",
            Self::Token(_) => "Signer::Token",
        })
    }
}

/// Why the password store did not do what was asked. No variant ever holds
/// the secret.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RememberedSignInError {
    /// No password store can be used on this computer, such as no Secret
    /// Service in the session.
    #[error("no system password store can be used")]
    Unavailable,
    /// The store is locked, and opening it would ask the member.
    #[error("the system password store is locked")]
    Locked,
    #[error("the system password store failed: {0}")]
    Failed(String),
}

/// The system's password store, holding at most one remembered sign-in.
pub trait RememberedSignInStore: Send + Sync {
    /// Whether a sign-in can be kept now without asking the member anything,
    /// such as to open a locked store. Answers within seconds.
    fn available(&self) -> bool;
    /// Keeps `sign_in` in place of any other. Once this returns `Ok`, the
    /// next load answers it.
    fn save(&self, sign_in: &RememberedSignIn) -> Result<(), RememberedSignInError>;
    fn load(&self) -> Result<Option<RememberedSignIn>, RememberedSignInError>;
    /// Deletes the remembered sign-in. Once this returns `Ok`, it is never
    /// loaded again, even when the store could not delete it yet.
    fn forget(&self) -> Result<(), RememberedSignInError>;
}

/// The archive as the launcher signs in to it, and the one holder of what
/// signs its requests in: downloads, listings, the launcher's own update and
/// the overlays service all take it from there.
pub trait SignInArchive: Send + Sync {
    /// Checks a typed password. Answers whether the archive offers session
    /// tokens.
    fn check_password(&self, account: &str, password: &str) -> Result<bool, DeliveryError>;
    /// Exchanges a typed password for a session token.
    fn open_session(&self, account: &str, password: &str) -> Result<SessionToken, DeliveryError>;
    /// A new token for the same session and end.
    fn swap(&self, token: &str) -> Result<SessionToken, DeliveryError>;
    /// Whether the archive accepts the token's account now.
    fn check_token(&self, token: &str) -> Result<(), DeliveryError>;
    /// Ends the token's session.
    fn end_session(&self, token: &str) -> Result<(), DeliveryError>;
    /// Ends every session of the account the launcher is signed in as, with
    /// what signs it in: its token, or its typed password.
    fn end_every_session(&self) -> Result<(), DeliveryError>;
    /// Signs the launcher's requests in with `signer` from now on.
    fn hold(&self, signer: Signer);
    /// Stops signing requests in, answering what signed them in.
    fn release(&self) -> Option<Signer>;
    fn held_account(&self) -> Option<String>;
}

/// Why a remembered sign-in ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignInEnd {
    /// The archive ended the session: signed out, expired, or ended from
    /// another device.
    Archive,
    /// Its end has passed on this computer's clock.
    Over,
}

/// What one step of [`RememberedSignInService::step`] did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RememberedStep {
    Idle,
    /// Signed in with the remembered sign-in.
    SignedIn,
    /// The archive or the store could not be reached, or the archive does
    /// not accept the account now; tried again later.
    Waiting,
    /// The remembered sign-in ended and is forgotten. With `sign_out`, the
    /// launcher was signed in with it and is signed out now.
    Ended {
        end: SignInEnd,
        sign_out: bool,
    },
}

/// A kept sign-in that has not signed the launcher in yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingSignIn {
    /// The first try at start has not answered yet, so whether a sign-in is
    /// kept is not known.
    Restoring,
    /// The store keeps one that the archive could not take; it is tried
    /// again later.
    Retrying,
}

/// What became of "Stay signed in" at a typed sign-in.
#[derive(Debug, Eq, PartialEq)]
pub enum KeptSignIn {
    Kept,
    /// The box was not ticked, or the store cannot keep anything.
    NotAsked,
    /// The archive offers no session tokens; the password is never kept in
    /// their place.
    NoTokens,
    /// The archive did not open a session.
    NotOpened(DeliveryProblem),
    NotSaved(RememberedSignInError),
    /// Nothing was asked to be kept, and an older remembered sign-in could
    /// not be forgotten.
    NotForgotten(RememberedSignInError),
}

/// Tokens of sessions the member left, still to be ended on the archive.
struct Ending {
    token: Zeroizing<String>,
    ends_at: u64,
    due: u64,
    failures: usize,
}

pub struct RememberedSignInService {
    store: Arc<dyn RememberedSignInStore>,
    archive: Arc<dyn SignInArchive>,
    /// Store calls and changes of the holder run one at a time.
    calls: Mutex<()>,
    state: Mutex<State>,
}

struct State {
    available: bool,
    /// Whether the archive offers session tokens, as it last answered.
    offers_tokens: Option<bool>,
    /// The account and end of the sign-in the store keeps, as far as this
    /// run knows; never its token.
    remembered: Option<Remembered>,
    /// When the remembered sign-in is to be tried next.
    due: Option<Due>,
    /// The store keeps a token this run was given, so it needs no swap.
    fresh: bool,
    /// The remembered sign-in ended and the member has not seen it yet.
    notice: bool,
    /// Counts the member's own sign-ins and sign-outs and every end, so a
    /// try that ran meanwhile changes nothing.
    turn: u64,
    ending: Vec<Ending>,
}

#[derive(Clone)]
struct Remembered {
    account: String,
    ends_at: u64,
}

#[derive(Clone, Copy)]
struct Due {
    at: u64,
    failures: usize,
    /// The last try found a kept sign-in, and only the archive did not take
    /// it.
    kept: bool,
}

fn retry_after(failures: usize) -> u64 {
    RETRY_AFTER[failures.min(RETRY_AFTER.len() - 1)]
}

fn problem(error: &DeliveryError) -> Option<DeliveryProblem> {
    match error {
        DeliveryError::Problem { problem, .. } => Some(*problem),
        _ => None,
    }
}

fn ended(error: &DeliveryError) -> bool {
    problem(error) == Some(DeliveryProblem::SignInEnded)
}

/// An end that did not reach the archive and is worth another try.
fn try_again(error: &DeliveryError) -> bool {
    matches!(
        problem(error),
        Some(
            DeliveryProblem::Unreachable
                | DeliveryProblem::Unavailable
                | DeliveryProblem::TooManyAttempts
        )
    )
}

impl RememberedSignInService {
    /// The first [`Self::step`] signs in with what the store keeps.
    pub fn new(store: Arc<dyn RememberedSignInStore>, archive: Arc<dyn SignInArchive>) -> Self {
        Self {
            store,
            archive,
            calls: Mutex::new(()),
            state: Mutex::new(State {
                available: false,
                offers_tokens: None,
                remembered: None,
                due: Some(Due {
                    at: 0,
                    failures: 0,
                    kept: false,
                }),
                fresh: false,
                notice: false,
                turn: 0,
                ending: Vec::new(),
            }),
        }
    }

    fn calls(&self) -> MutexGuard<'_, ()> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks the store whether it can keep a sign-in now.
    pub fn probe(&self) -> bool {
        let _calls = self.calls();
        let available = self.store.available();
        self.state().available = available;
        available
    }

    /// Whether the store could keep a sign-in when the launcher last asked.
    pub fn store_ready(&self) -> bool {
        self.state().available
    }

    /// Whether the sign-in window may offer "Stay signed in": the store can
    /// keep a sign-in, and the archive was not seen without session tokens.
    pub fn can_remember(&self) -> bool {
        let state = self.state();
        state.available && state.offers_tokens != Some(false)
    }

    /// Whether "Sign out of all devices" can be offered: signed in, to an
    /// archive that offers session tokens.
    pub fn can_sign_out_everywhere(&self) -> bool {
        self.state().offers_tokens == Some(true) && self.archive.held_account().is_some()
    }

    /// The remembered sign-in ended and the member has not seen it yet.
    pub fn notice(&self) -> bool {
        self.state().notice
    }

    pub fn dismiss_notice(&self) {
        self.state().notice = false;
    }

    /// When [`Self::step`] or [`Self::end_due`] has something to do next, in
    /// Unix seconds.
    pub fn next_step_at(&self) -> Option<u64> {
        let state = self.state();
        let over = state
            .remembered
            .as_ref()
            .map(|remembered| remembered.ends_at);
        over.into_iter()
            .chain(state.due.map(|due| due.at))
            .chain(state.ending.iter().map(|ending| ending.due))
            .min()
    }

    /// Whether a kept sign-in may still sign the launcher in by itself while
    /// it is not signed in: never its account, token or end.
    pub fn pending(&self) -> Option<PendingSignIn> {
        if self.archive.held_account().is_some() {
            return None;
        }
        match self.state().due {
            Some(Due { failures: 0, .. }) => Some(PendingSignIn::Restoring),
            Some(Due { kept: true, .. }) => Some(PendingSignIn::Retrying),
            _ => None,
        }
    }

    /// When the remembered sign-in of `account` ends, in Unix seconds, while
    /// `account` has one.
    pub fn remembered_until(&self, account: &str) -> Option<u64> {
        self.state()
            .remembered
            .as_ref()
            .filter(|remembered| remembered.account == account)
            .map(|remembered| remembered.ends_at)
    }

    /// Signs in with what the member typed. With `stay`, and an archive that
    /// offers session tokens, the password is exchanged for a token that the
    /// store keeps in place of any other, and the password is dropped;
    /// otherwise the password signs in for this run only and any remembered
    /// sign-in is forgotten. A session left behind is ended on the archive.
    pub fn sign_in(
        &self,
        account: &str,
        password: Zeroizing<String>,
        stay: bool,
        now: u64,
    ) -> Result<KeptSignIn, DeliveryError> {
        let account = account.trim();
        let offers_tokens = self.archive.check_password(account, &password)?;
        self.state().offers_tokens = Some(offers_tokens);
        let asked = stay && self.can_remember();
        let opened = asked.then(|| self.archive.open_session(account, &password));

        let _calls = self.calls();
        let left = self.leave(now);
        self.end_all(left, now);
        let kept = match opened {
            None if stay && !offers_tokens => KeptSignIn::NoTokens,
            None => KeptSignIn::NotAsked,
            Some(Err(error)) => {
                KeptSignIn::NotOpened(problem(&error).unwrap_or(DeliveryProblem::Unavailable))
            }
            Some(Ok(session)) => {
                let sign_in = RememberedSignIn { session, swaps: 0 };
                match self.store.save(&sign_in) {
                    Ok(()) => {
                        let mut state = self.state();
                        state.available = true;
                        state.fresh = true;
                        state.remembered = Some(Remembered {
                            account: sign_in.session.account.clone(),
                            ends_at: sign_in.session.ends_at,
                        });
                        drop(state);
                        self.archive.hold(Signer::Token(sign_in.session));
                        return Ok(KeptSignIn::Kept);
                    }
                    Err(error) => {
                        if matches!(
                            error,
                            RememberedSignInError::Unavailable | RememberedSignInError::Locked
                        ) {
                            self.state().available = false;
                        }
                        // Never used, so ending it costs the archive nothing.
                        self.end_later(sign_in.session.token, sign_in.session.ends_at, now);
                        KeptSignIn::NotSaved(error)
                    }
                }
            }
        };
        let kept = match self.store.forget() {
            Err(error) if kept == KeptSignIn::NotAsked => KeptSignIn::NotForgotten(error),
            _ => kept,
        };
        self.archive.hold(Signer::Password {
            account: account.to_owned(),
            password,
        });
        Ok(kept)
    }

    /// Everything the member leaves at a sign-in or sign-out: the turn moves
    /// on, and the tokens of the sessions held or kept are answered, to be
    /// ended. The caller holds the store.
    fn leave(&self, now: u64) -> Vec<SessionToken> {
        {
            let mut state = self.state();
            state.turn += 1;
            state.due = None;
            state.notice = false;
            state.remembered = None;
            state.fresh = false;
        }
        let mut left = Vec::new();
        if let Some(Signer::Token(session)) = self.archive.release() {
            left.push(session);
        }
        if let Ok(Some(kept)) = self.store.load()
            && !left
                .iter()
                .any(|session| session.token == kept.session.token)
        {
            left.push(kept.session);
        }
        left.retain(|session| session.ends_at > now);
        left
    }

    fn end_all(&self, left: Vec<SessionToken>, now: u64) {
        for session in left {
            self.end_later(session.token, session.ends_at, now);
        }
    }

    fn end_later(&self, token: Zeroizing<String>, ends_at: u64, now: u64) {
        self.state().ending.push(Ending {
            token,
            ends_at,
            due: now,
            failures: 0,
        });
    }

    /// The member signed out: the remembered sign-in is forgotten at once,
    /// and its session is ended on the archive by [`Self::end_due`], again
    /// later while there is no connection.
    pub fn sign_out(&self, now: u64) -> Result<(), RememberedSignInError> {
        let _calls = self.calls();
        let left = self.leave(now);
        self.end_all(left, now);
        self.store.forget()
    }

    /// Ends every session of the account on the archive, then signs out
    /// here. Without an answer from the archive nothing changes.
    pub fn sign_out_everywhere(&self) -> Result<(), DeliveryError> {
        if self.archive.held_account().is_none() {
            return Err(DeliveryError::problem(
                DeliveryProblem::SignInRequired,
                "sign in to DLA first",
            ));
        }
        self.archive.end_every_session()?;
        let _calls = self.calls();
        {
            let mut state = self.state();
            state.turn += 1;
            state.due = None;
            state.notice = false;
            state.remembered = None;
            state.fresh = false;
        }
        self.archive.release();
        // Every session of the account is over, so nothing is left to end.
        let _ = self.store.forget();
        Ok(())
    }

    /// The archive ended the session the launcher was signed in with, as a
    /// request in use found, and the archive port has let go of it: the
    /// remembered sign-in is forgotten and the member is told once. A
    /// sign-in or sign-out the member made in between wins, and then nothing
    /// changes. Answers whether the sign-in ended here; an error means it
    /// ended but the store could not forget it.
    pub fn ended_by_archive(&self) -> Result<bool, RememberedSignInError> {
        let _calls = self.calls();
        if self.archive.held_account().is_some() {
            return Ok(false);
        }
        {
            let mut state = self.state();
            if state.remembered.is_none() {
                return Ok(false);
            }
            state.turn += 1;
            state.remembered = None;
            state.fresh = false;
            state.due = None;
            state.notice = true;
        }
        self.store.forget().map(|()| true)
    }

    /// The archive refused what the launcher was signed in with, such as a
    /// password changed meanwhile: the launcher is signed out here. A kept
    /// sign-in stays for the next start.
    pub fn sign_in_refused(&self) {
        let _calls = self.calls();
        if self.archive.release().is_some() {
            self.state().turn += 1;
        }
    }

    /// One step of the work in the background: at start it swaps the kept
    /// token, keeps the new one and signs in with it, tries again when that
    /// is due, and ends the remembered sign-in once its end has passed.
    pub fn step(&self, now: u64) -> RememberedStep {
        let calls = self.calls();
        let (turn, over, due) = {
            let state = self.state();
            (
                state.turn,
                state
                    .remembered
                    .clone()
                    .filter(|remembered| remembered.ends_at <= now),
                state.due.filter(|due| due.at <= now),
            )
        };
        let held = self.archive.held_account();
        if let Some(over) = over {
            return self.end(
                SignInEnd::Over,
                held.as_deref() == Some(over.account.as_str()),
            );
        }
        let Some(due) = due else {
            return RememberedStep::Idle;
        };
        if held.is_some() {
            self.state().due = None;
            return RememberedStep::Idle;
        }
        let kept = match self.store.load() {
            Ok(Some(kept)) => kept,
            Ok(None) => {
                let mut state = self.state();
                state.due = None;
                state.remembered = None;
                state.fresh = false;
                return RememberedStep::Idle;
            }
            Err(RememberedSignInError::Unavailable) => {
                let mut state = self.state();
                state.due = None;
                state.available = false;
                return RememberedStep::Idle;
            }
            Err(RememberedSignInError::Locked) => {
                self.state().available = false;
                return self.wait(now, due, false);
            }
            Err(RememberedSignInError::Failed(_)) => return self.wait(now, due, false),
        };
        if kept.session.ends_at <= now {
            return self.end(SignInEnd::Over, false);
        }
        let fresh = self.state().fresh;
        // The member's own sign-in must not wait for the archive's answers.
        drop(calls);
        let session = if fresh {
            kept.session
        } else {
            let swapped = self.archive.swap(&kept.session.token);
            let _calls = self.calls();
            if self.state().turn != turn {
                return RememberedStep::Idle;
            }
            match swapped {
                Ok(next) => {
                    let next = RememberedSignIn {
                        session: next,
                        swaps: kept.swaps.saturating_add(1),
                    };
                    // The new token is used only once it is kept; until then
                    // the archive accepts the old one, and the next start
                    // swaps the old one again.
                    match self.store.save(&next) {
                        Ok(()) => {
                            self.state().fresh = true;
                            next.session
                        }
                        Err(_) => kept.session,
                    }
                }
                Err(error) if ended(&error) => return self.end(SignInEnd::Archive, false),
                Err(_) => return self.wait(now, due, true),
            }
        };
        let answer = self.archive.check_token(&session.token);
        let _calls = self.calls();
        if self.state().turn != turn {
            return RememberedStep::Idle;
        }
        match answer {
            Ok(()) => {
                {
                    let mut state = self.state();
                    state.due = None;
                    state.available = true;
                    state.offers_tokens = Some(true);
                    state.remembered = Some(Remembered {
                        account: session.account.clone(),
                        ends_at: session.ends_at,
                    });
                }
                self.archive.hold(Signer::Token(session));
                RememberedStep::SignedIn
            }
            Err(error) if ended(&error) => self.end(SignInEnd::Archive, false),
            Err(_) => self.wait(now, due, true),
        }
    }

    /// Ends on the archive the sessions the member left whose try is due.
    /// Answers how many are still to be ended.
    pub fn end_due(&self, now: u64) -> usize {
        let due: Vec<Ending> = {
            let mut state = self.state();
            state.ending.retain(|ending| ending.ends_at > now);
            let (due, later) = std::mem::take(&mut state.ending)
                .into_iter()
                .partition(|ending| ending.due <= now);
            state.ending = later;
            due
        };
        let mut again = Vec::new();
        for mut ending in due {
            match self.archive.end_session(&ending.token) {
                Err(error) if try_again(&error) => {
                    ending.due = now + retry_after(ending.failures);
                    ending.failures += 1;
                    again.push(ending);
                }
                _ => {}
            }
        }
        let mut state = self.state();
        state.ending.extend(again);
        state.ending.len()
    }

    /// Forgets the remembered sign-in for `end`. The caller holds the store.
    fn end(&self, end: SignInEnd, sign_out: bool) -> RememberedStep {
        {
            let mut state = self.state();
            state.turn += 1;
            state.remembered = None;
            state.fresh = false;
            state.due = None;
            state.notice = true;
        }
        if sign_out {
            self.archive.release();
        }
        let _ = self.store.forget();
        RememberedStep::Ended { end, sign_out }
    }

    fn wait(&self, now: u64, due: Due, kept: bool) -> RememberedStep {
        self.state().due = Some(Due {
            at: now + retry_after(due.failures),
            failures: due.failures + 1,
            kept,
        });
        RememberedStep::Waiting
    }
}

#[cfg(test)]
mod tests;

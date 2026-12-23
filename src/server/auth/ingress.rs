//! Who is calling: the one rule every native transport asks.
//!
//! HTTP asks it for each request. A connection that stays open asks it when it
//! opens and again for each request, so a revoked or expired login stops working
//! at the next call. Only a credential refused at the opening is not asked about
//! again: the first request gets that refusal, and the connection closes.
//! [`Server`](crate::server::Server) and
//! [`ServerCore`](crate::server::core::ServerCore) hold the last line: with a
//! provider that requires login, a call that arrives without an identity is
//! refused, whichever way it came in.
//!
//! Who is let in and who is refused is logged with target `mcp.auth`: refusals
//! at `info`, the rest at `debug`. An event never carries a credential, a
//! subject, or the provider's own error text, which may quote one.

// Why: this is a `pub(crate) mod`, so `pub(crate)` on its items is correct but
// clippy's nursery `redundant_pub_crate` flags it. Same resolution as
// `tool_gate.rs`.
#![allow(clippy::redundant_pub_crate)]

use super::traits::{AuthContext, AuthProvider};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

/// What a caller without an identity is told when login is required.
pub(crate) const CREDENTIALS_REQUIRED: &str = "Authentication failed: credentials are required";

/// What a caller the provider refuses is told. The provider's own reason may
/// quote the credential, so it goes nowhere.
const REJECTED: &str = "Authentication failed: the credentials were rejected";

/// How long the provider has to say who is on the other end of a connection:
/// when it opens, and when the login of a peer without a credential has ended.
pub(crate) const PROVIDER_DEADLINE: Duration = Duration::from_secs(10);

/// How long a connection lasts that opened with a login already past its end:
/// the provider let it in on its own clock leeway, and is asked again after.
const RECHECK_AFTER: Duration = Duration::from_secs(60);

/// The subject of whoever started the process, when the owner trusts them.
///
/// The same name `tasks/*` already gives a caller without an identity.
const LOCAL_OWNER: &str = "local";

/// The one value of a request's `Authorization` header, if it has the header.
///
/// `Err` when there are two, or the one is not readable text: neither is a
/// request without a credential.
#[cfg(any(feature = "websocket", feature = "streamable-http"))]
pub(crate) fn only_value<'a, E>(
    mut values: impl Iterator<Item = Result<&'a str, E>>,
) -> Result<Option<&'a str>, String> {
    let (first, second) = (values.next(), values.next());
    if let (Ok(value), None) = (first.transpose(), second) {
        return Ok(value);
    }
    refused("the Authorization header is repeated or unreadable");
    Err(REJECTED.to_string())
}

/// The identity behind an `Authorization` value.
///
/// `Ok(None)` is an anonymous caller the provider lets in. `Err` is the reason
/// the caller is refused; a credential the provider rejects is never anonymous.
pub(crate) async fn identify(
    provider: &dyn AuthProvider,
    authorization: Option<&str>,
) -> Result<Option<AuthContext>, String> {
    match provider.validate_request(authorization).await {
        Ok(None) if provider.is_required() => {
            refused("credentials are required");
            Err(CREDENTIALS_REQUIRED.to_string())
        },
        Ok(caller) => {
            admitted("auth provider", caller.as_ref());
            Ok(caller)
        },
        Err(_) => {
            refused("the provider rejected the credentials");
            Err(REJECTED.to_string())
        },
    }
}

/// Whether a call that arrived with `caller` must be refused for want of login.
pub(crate) fn lacks_identity(
    provider: Option<&Arc<dyn AuthProvider>>,
    caller: Option<&AuthContext>,
) -> bool {
    let lacks = caller.is_none() && provider.is_some_and(|p| p.is_required());
    if lacks {
        refused("the call reached the server without an identity");
    }
    lacks
}

/// Record that a caller was let in, and as what.
pub(crate) fn admitted(source: &'static str, caller: Option<&AuthContext>) {
    let decision = if caller.is_some() {
        "identified"
    } else {
        "anonymous"
    };
    tracing::debug!(target: "mcp.auth", check = "identity", decision, source);
}

/// Record that a caller was refused, and why.
pub(crate) fn refused(reason: &'static str) {
    tracing::info!(target: "mcp.auth", check = "identity", decision = "refused", reason);
}

/// [`identify`], for a connection that stays open.
///
/// Where login is optional, a peer without a credential is anonymous, and the
/// provider is not asked: it may answer a missing header with an error, or late.
async fn ask(
    provider: &dyn AuthProvider,
    credential: Option<&str>,
) -> Result<Option<AuthContext>, String> {
    if credential.is_none() && !provider.is_required() {
        admitted("auth provider", None);
        return Ok(None);
    }
    identify(provider, credential).await
}

/// [`ask`], where the provider has `limit` to answer. One that takes longer has
/// let nobody in.
pub(crate) async fn ask_in_time(
    provider: &dyn AuthProvider,
    credential: Option<&str>,
    limit: Duration,
) -> Result<Option<AuthContext>, String> {
    let answer = tokio::time::timeout(limit, ask(provider, credential)).await;
    answer.unwrap_or_else(|_| {
        refused("the provider did not answer in time");
        Err(REJECTED.to_string())
    })
}

/// Who is on the other end of a connection that stays open.
pub(crate) enum Peer {
    /// The server has no provider, so there is nobody to ask.
    Unasked,
    /// Whoever started this process, on its own stdin and stdout, trusted by
    /// [`ServerBuilder::trust_local`](crate::server::ServerBuilder::trust_local).
    Owner,
    /// Someone the provider let in with this credential.
    Caller {
        provider: Arc<dyn AuthProvider>,
        credential: String,
    },
    /// Turned away with the credential it showed, for this reason.
    Refused(String),
    /// Someone who showed no credential, as on stdio.
    Nameless {
        provider: Arc<dyn AuthProvider>,
        /// Until when the provider's last answer lets this peer in where login
        /// is required, in Unix seconds; 0 when it does not.
        until: AtomicU64,
    },
}

impl Peer {
    /// Settle who is on the other end, before anything flows either way.
    ///
    /// Also returns when the login that keeps the connection open ends, in Unix
    /// seconds, if it does.
    pub(crate) async fn open(
        provider: Option<Arc<dyn AuthProvider>>,
        credential: Option<String>,
    ) -> (Self, Option<u64>) {
        let Some(provider) = provider else {
            return (Self::Unasked, None);
        };
        let shown = credential.as_deref();
        let answer = ask_in_time(provider.as_ref(), shown, PROVIDER_DEADLINE).await;
        let Some(credential) = credential else {
            let until = AtomicU64::new(let_in_until(&answer));
            return (Self::Nameless { provider, until }, None);
        };
        match answer {
            Ok(caller) => {
                let ends = caller.and_then(|caller| caller.expires_at);
                (
                    Self::Caller {
                        provider,
                        credential,
                    },
                    ends,
                )
            },
            Err(reason) => (Self::Refused(reason), None),
        }
    }

    /// The identity for one request, or the reason it is refused.
    pub(crate) async fn identity(&self) -> Result<Option<AuthContext>, String> {
        match self {
            Self::Unasked => Ok(None),
            Self::Owner => {
                let owner = Some(AuthContext::new(LOCAL_OWNER));
                admitted("trust_local", owner.as_ref());
                Ok(owner)
            },
            Self::Caller {
                provider,
                credential,
            } => ask(provider.as_ref(), Some(credential)).await,
            Self::Refused(reason) => Err(reason.clone()),
            Self::Nameless { provider, until } => {
                let answer = ask(provider.as_ref(), None).await;
                until.store(let_in_until(&answer), Ordering::Relaxed);
                answer
            },
        }
    }

    /// Whether this peer is turned away: it is sent answers only, refusals among
    /// them, and nothing it sends but its requests is acted on.
    ///
    /// A peer without a credential is asked for once more when its login has ended
    /// by the system clock: the provider may have a new one for it, also in the
    /// middle of a call.
    pub(crate) async fn is_refused(&self) -> bool {
        match self {
            Self::Unasked | Self::Owner | Self::Caller { .. } => false,
            Self::Refused(_) => true,
            Self::Nameless { provider, until } => {
                let ends = until.load(Ordering::Relaxed);
                if !provider.is_required() || lets_in_at(ends, SystemTime::now()) {
                    return false;
                }
                if ends != 0 {
                    let answer = ask_in_time(provider.as_ref(), None, PROVIDER_DEADLINE).await;
                    let next = let_in_until(&answer);
                    // A request may have been asked about meanwhile: that answer is newer.
                    let _ =
                        until.compare_exchange(ends, next, Ordering::Relaxed, Ordering::Relaxed);
                }
                until.load(Ordering::Relaxed) == 0
            },
        }
    }

    /// Whether the first refusal ends the connection.
    ///
    /// On a new one the provider may know a credential that it refused. A peer
    /// without one can only ask again, and has no new connection on stdio.
    pub(crate) const fn ends_on_refusal(&self) -> bool {
        !matches!(self, Self::Nameless { .. })
    }
}

/// Until when `answer` lets a peer in where login is required, in Unix seconds.
fn let_in_until(answer: &Result<Option<AuthContext>, String>) -> u64 {
    let Ok(Some(caller)) = answer else {
        return 0;
    };
    let Some(ends) = caller.expires_at else {
        return u64::MAX;
    };
    let now = SystemTime::now();
    let since_1970 = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    since_1970.saturating_add(time_left(ends, now)).as_secs()
}

/// Whether an answer that lets a peer in until `until` ([`let_in_until`]) still
/// does so at `now`.
fn lets_in_at(until: u64, now: SystemTime) -> bool {
    // As in `time_left`: with no clock to trust, a login that ends has ended.
    until == u64::MAX
        || now
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|now| until > now.as_secs())
}

/// Resolves when a login that ends at `ends` (Unix seconds) is over; never, for
/// one that does not end.
///
/// A login already past `ends` when this is asked was let in by the provider
/// all the same, and gets a minute before the provider is asked again.
pub(crate) async fn login_over(ends: Option<u64>) {
    match ends {
        Some(ends) => over_by(ends, SystemTime::now, RECHECK_AFTER).await,
        None => std::future::pending().await,
    }
}

/// [`login_over`], with a look at `clock` every `look`: a timer stands still while
/// the machine sleeps, and does not follow a clock that is set.
async fn over_by(ends: u64, clock: impl Fn() -> SystemTime, look: Duration) {
    let (begun, left) = (Instant::now(), time_left(ends, clock()));
    loop {
        let rest = left.saturating_sub(begun.elapsed());
        tokio::time::sleep(rest.min(look)).await;
        if rest <= look || !lets_in_at(ends, clock()) {
            return;
        }
    }
}

/// How long a connection that opens at `now` lasts on a login that ends at `ends`:
/// [`RECHECK_AFTER`] when that is past.
pub(crate) fn time_left(ends: u64, now: SystemTime) -> Duration {
    let Ok(now) = now.duration_since(UNIX_EPOCH) else {
        // With no clock to trust, a login that ends has ended.
        return Duration::ZERO;
    };
    let ends = Duration::from_secs(ends);
    ends.checked_sub(now)
        .filter(|left| !left.is_zero())
        .unwrap_or(RECHECK_AFTER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::sync::atomic::AtomicBool;

    /// Quotes what it was given when it has no `ends` to let it in with.
    struct Login {
        ends: Option<u64>,
    }

    #[async_trait::async_trait]
    impl AuthProvider for Login {
        async fn validate_request(
            &self,
            header: Option<&str>,
        ) -> crate::error::Result<Option<AuthContext>> {
            let Some(ends) = self.ends else {
                let message = format!("cannot read {}", header.unwrap_or("nothing"));
                return Err(crate::Error::authentication(message));
            };
            let mut caller = AuthContext::new("alice");
            caller.expires_at = Some(ends);
            Ok(Some(caller))
        }
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// Whether `over` resolves within a moment.
    async fn is_over(over: impl Future<Output = ()>) -> bool {
        let moment = Duration::from_millis(100);
        tokio::time::timeout(moment, over).await.is_ok()
    }

    #[tokio::test]
    async fn a_refusal_says_nothing_of_the_provider_s_reason() {
        let answer = identify(&Login { ends: None }, Some("Bearer s3cr3t")).await;
        assert_eq!(
            answer.unwrap_err(),
            "Authentication failed: the credentials were rejected"
        );
    }

    #[tokio::test]
    async fn the_provider_alone_says_who_is_let_in() {
        let login = Login {
            ends: Some(now() - 120),
        };
        let caller = identify(&login, Some("Bearer a")).await;
        assert!(caller.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_login_already_past_its_end_gets_a_minute() {
        let now_is = SystemTime::now();
        let secs = now_is.duration_since(UNIX_EPOCH).unwrap().as_secs();
        for past in [1, 120, 100_000] {
            let left = time_left(secs - past, now_is);
            assert_eq!(left, Duration::from_secs(60), "{past}");
        }
        assert!(!is_over(login_over(Some(secs - 120))).await);
    }

    #[tokio::test]
    async fn an_identity_within_the_clock_leeway_stays() {
        let ends = Some(now() - 5);
        let caller = identify(&Login { ends }, Some("Bearer a")).await;
        assert!(caller.unwrap().is_some());
        assert!(!is_over(login_over(ends)).await);
    }

    #[tokio::test]
    async fn a_login_ends_by_the_clock_also_when_the_timer_stood_still() {
        let look = Duration::from_millis(20);
        let (now_is, ends) = (AtomicU64::new(1_000), 1_000 + 3_600);
        let clock = || UNIX_EPOCH + Duration::from_secs(now_is.load(Ordering::SeqCst));
        assert!(!is_over(over_by(ends, clock, look)).await);
        // The machine sleeps for two hours in the middle of it.
        let slept = async {
            tokio::time::sleep(look).await;
            now_is.fetch_add(7_200, Ordering::SeqCst);
        };
        let over = async { tokio::join!(over_by(ends, clock, look), slept) };
        let over = tokio::time::timeout(Duration::from_secs(10), over).await;
        assert!(over.is_ok(), "still open an hour after the login's end");
    }

    #[tokio::test]
    async fn a_clock_set_back_does_not_make_a_login_longer() {
        let now_is = AtomicU64::new(1_000);
        let clock = || UNIX_EPOCH + Duration::from_secs(now_is.fetch_min(10, Ordering::SeqCst));
        let over = over_by(1_001, clock, Duration::from_millis(20));
        let over = tokio::time::timeout(Duration::from_secs(10), over).await;
        assert!(over.is_ok(), "still open");
    }

    #[test]
    fn a_clock_before_1970_ends_a_login() {
        let before = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(time_left(2_000_000_000, before), Duration::ZERO);
        assert!(!lets_in_at(2_000_000_000, before));
        assert!(lets_in_at(u64::MAX, before));
        let noon = UNIX_EPOCH + Duration::from_secs(1_000);
        assert!(lets_in_at(1_001, noon));
        assert!(!lets_in_at(1_000, noon));
        assert!(!lets_in_at(0, UNIX_EPOCH));
    }

    /// Answers a missing header with an error, as a provider of tokens does.
    struct Tokens {
        required: bool,
    }

    #[async_trait::async_trait]
    impl AuthProvider for Tokens {
        async fn validate_request(
            &self,
            header: Option<&str>,
        ) -> crate::error::Result<Option<AuthContext>> {
            match header {
                Some("Bearer a") => Ok(Some(AuthContext::new("alice"))),
                _ => Err(crate::Error::authentication("no")),
            }
        }

        fn is_required(&self) -> bool {
            self.required
        }
    }

    async fn peer(required: bool, credential: Option<&str>) -> Peer {
        let provider: Arc<dyn AuthProvider> = Arc::new(Tokens { required });
        Peer::open(Some(provider), credential.map(String::from))
            .await
            .0
    }

    #[tokio::test]
    async fn no_credential_is_anonymous_where_login_is_optional() {
        let peer = peer(false, None).await;
        assert!(!peer.is_refused().await);
        assert!(peer.identity().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_credential_that_is_rejected_is_refused_where_login_is_optional() {
        let peer = peer(false, Some("Bearer b")).await;
        assert!(peer.is_refused().await);
        assert!(peer.identity().await.is_err());
    }

    #[tokio::test]
    async fn no_credential_is_refused_where_login_is_required() {
        let peer = peer(true, None).await;
        assert!(peer.is_refused().await);
        assert!(peer.identity().await.is_err());
    }

    #[tokio::test]
    async fn only_a_peer_that_showed_a_credential_is_hung_up_on() {
        for required in [true, false] {
            assert!(!peer(required, None).await.ends_on_refusal(), "{required}");
            for credential in ["Bearer a", "Bearer b"] {
                let peer = peer(required, Some(credential)).await;
                assert!(peer.ends_on_refusal(), "{required} {credential}");
            }
        }
    }

    /// Knows who is there without a credential, except while it is `away`.
    struct Keychain {
        away: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl AuthProvider for Keychain {
        async fn validate_request(
            &self,
            _: Option<&str>,
        ) -> crate::error::Result<Option<AuthContext>> {
            if self.away.load(Ordering::SeqCst) {
                return Err(crate::Error::internal("away"));
            }
            Ok(Some(AuthContext::new("alice")))
        }
    }

    #[tokio::test]
    async fn a_peer_without_a_credential_is_asked_for_each_time() {
        for away_at_first in [true, false] {
            let away = Arc::new(AtomicBool::new(away_at_first));
            let provider = Arc::new(Keychain { away: away.clone() });
            let (peer, ends) = Peer::open(Some(provider), None).await;
            assert!(ends.is_none());
            assert_eq!(peer.is_refused().await, away_at_first);
            for is_away in [false, true, false] {
                away.store(is_away, Ordering::SeqCst);
                assert_eq!(peer.identity().await.is_err(), is_away);
                assert_eq!(peer.is_refused().await, is_away);
            }
        }
    }

    #[tokio::test]
    async fn a_login_without_a_credential_is_asked_for_again_when_it_ends() {
        let ends = Some(now() + 600);
        let (peer, _) = Peer::open(Some(Arc::new(Login { ends })), None).await;
        for _ in 0..2 {
            assert!(!peer.is_refused().await);
            let Peer::Nameless { until, .. } = &peer else {
                unreachable!("no credential was shown")
            };
            let left = until.load(Ordering::SeqCst) - now();
            assert!((590..=670).contains(&left), "{left}");
            until.store(now(), Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_peer_without_a_credential_is_turned_away_when_its_login_is_not_renewed() {
        let away = Arc::new(AtomicBool::new(false));
        let provider = Arc::new(Keychain { away: away.clone() });
        let (peer, _) = Peer::open(Some(provider), None).await;
        let Peer::Nameless { until, .. } = &peer else {
            unreachable!("no credential was shown")
        };
        until.store(now(), Ordering::SeqCst);
        away.store(true, Ordering::SeqCst);
        assert!(peer.is_refused().await);
        away.store(false, Ordering::SeqCst);
        assert!(peer.is_refused().await, "only its next request asks again");
        assert!(peer.identity().await.is_ok());
        assert!(!peer.is_refused().await);
    }

    /// Never answers.
    struct Stuck {
        required: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl AuthProvider for Stuck {
        async fn validate_request(
            &self,
            _: Option<&str>,
        ) -> crate::error::Result<Option<AuthContext>> {
            std::future::pending().await
        }

        fn is_required(&self) -> bool {
            self.required.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn without_a_credential_nobody_waits_for_an_optional_login() {
        let moment = Duration::from_secs(1);
        let required = Arc::new(AtomicBool::new(false));
        let provider = Arc::new(Stuck {
            required: required.clone(),
        });
        let opened = tokio::time::timeout(moment, Peer::open(Some(provider), None));
        let (peer, _) = opened.await.expect("the provider was asked");
        let identity = tokio::time::timeout(moment, peer.identity()).await;
        assert!(identity.expect("the provider was asked").unwrap().is_none());
        assert!(!peer.is_refused().await);

        // From now on the provider wants a login.
        required.store(true, Ordering::SeqCst);
        assert!(peer.is_refused().await);
        assert!(tokio::time::timeout(moment, peer.identity()).await.is_err());
    }
}

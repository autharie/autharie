use autharie_telemetry::{Peer, TracedSend};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, warn};

use crate::{AuthError, Claims, Identity, domain::ports::AuthRepository};

#[derive(Debug, Serialize, Deserialize)]
pub struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Jwk {
    kid: String,
    n: String,
    e: String,
}

/// The audience FerrisKey gives every access token of a realm, derived from an
/// issuer shaped `<base>/realms/<realm>`.
pub fn realm_audience(issuer: &str) -> Option<String> {
    let realm = issuer.trim_end_matches('/').rsplit_once("/realms/")?.1;

    (!realm.is_empty() && !realm.contains('/')).then(|| format!("{realm}-realm"))
}

/// How long a fetched key set is trusted before it is fetched again.
///
/// Signing keys rotate on the order of days, so a minute is conservative. What
/// it buys is that a burst of requests costs one round trip rather than one
/// each -- and a brief identity-provider outage stops taking every
/// authenticated request down with it.
const JWKS_TTL: Duration = Duration::from_secs(300);

/// How long an old key set still serves when the provider cannot give a new
/// one, so that a restart of the provider refuses nobody.
const JWKS_MAX_STALE: Duration = Duration::from_secs(60 * 60);

/// The least time between two fetches that were not due: after one that
/// failed, and for tokens that name an unknown key. Without it every request
/// would wait for a provider that is down, and anybody could make this API call
/// it at will.
const JWKS_PAUSE: Duration = Duration::from_secs(10);

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

struct CachedJwks {
    jwks: Arc<Jwks>,
    fetched_at: Instant,
}

#[derive(Default)]
struct Refreshes {
    failed_at: Option<Instant>,
    forced_at: Option<Instant>,
}

fn within(since: Option<Instant>, pause: Duration) -> bool {
    since.is_some_and(|since| since.elapsed() < pause)
}

#[derive(Clone)]
pub struct FerrisKeyRepository {
    pub http: Arc<Client>,
    pub issuer: String,
    /// Values of `iss` this API accepts. FerrisKey derives `iss` from the host a
    /// token was requested on, so where the API reaches the realm and where
    /// clients do can differ (a compose network name versus `localhost`); the
    /// key set is fetched from `issuer`, tokens are matched against these.
    pub token_issuers: Vec<String>,
    /// Audiences this API accepts; a token must carry at least one.
    pub audiences: Vec<String>,
    /// Shared across clones on purpose: the repository is cloned per request by
    /// the middleware, and a cache that is not shared is not a cache.
    jwks: Arc<RwLock<Option<CachedJwks>>>,
    /// Held while a key set is fetched, so that one request fetches it for all.
    /// It is not the lock above: requests keep reading the current set.
    refreshes: Arc<Mutex<Refreshes>>,
}

impl FerrisKeyRepository {
    /// An empty `audiences` falls back to the realm audience FerrisKey puts in
    /// every access token it issues (`<realm>-realm`), which is what the
    /// console, service accounts and the CLI carry when no resource indicator
    /// narrows it.
    pub fn new(issuer: impl Into<String>, audiences: Vec<String>) -> Self {
        let issuer = issuer.into().trim_end_matches('/').to_string();
        let audiences = if audiences.is_empty() {
            realm_audience(&issuer).into_iter().collect()
        } else {
            audiences
        };

        Self {
            http: Arc::new(
                Client::builder()
                    .timeout(REQUEST_TIMEOUT)
                    .connect_timeout(CONNECT_TIMEOUT)
                    .build()
                    .unwrap_or_default(),
            ),
            token_issuers: vec![issuer.clone()],
            issuer,
            audiences,
            jwks: Arc::new(RwLock::new(None)),
            refreshes: Arc::new(Mutex::new(Refreshes::default())),
        }
    }

    /// Accepts these `iss` values as well as the issuer the key set is
    /// fetched from.
    pub fn with_token_issuers(mut self, token_issuers: Vec<String>) -> Self {
        for issuer in token_issuers {
            let issuer = issuer.trim().trim_end_matches('/').to_string();
            if !issuer.is_empty() && !self.token_issuers.contains(&issuer) {
                self.token_issuers.push(issuer);
            }
        }
        self
    }

    /// Returns the key set, fetching it only when there is no fresh copy.
    ///
    /// Before this, every authenticated request made an HTTP call to the
    /// identity provider and logged a line about it. That is a round trip on
    /// the hot path, a log entry per request, and a hard dependency: a
    /// momentary blip at the provider failed every request in flight rather
    /// than being ridden out.
    ///
    /// `force` skips the cache. It is used when a token names a key the cached
    /// set does not contain, which is what a rotation looks like from here --
    /// so a rotation costs one extra fetch rather than an outage until the TTL
    /// expires.
    async fn jwks(&self, force: bool) -> Result<Arc<Jwks>, AuthError> {
        if !force && let Some(jwks) = self.cached(JWKS_TTL).await {
            return Ok(jwks);
        }

        let asked_at = Instant::now();
        let mut refreshes = match self.refreshes.try_lock() {
            Ok(refreshes) => refreshes,
            Err(_) => {
                if !force && let Some(jwks) = self.cached(JWKS_MAX_STALE).await {
                    return Ok(jwks);
                }
                self.refreshes.lock().await
            }
        };

        // Another request may have fetched it while this one waited.
        let recent = if force { asked_at.elapsed() } else { JWKS_TTL };
        if let Some(jwks) = self.cached(recent).await {
            return Ok(jwks);
        }

        let paused = within(refreshes.failed_at, JWKS_PAUSE)
            || (force && within(refreshes.forced_at, JWKS_PAUSE));
        let fetched = if paused {
            Err(AuthError::Network {
                message: "the key set was asked for moments ago".to_string(),
            })
        } else {
            if force {
                refreshes.forced_at = Some(Instant::now());
            }
            self.fetch_jwks().await
        };

        match fetched {
            Ok(jwks) => {
                debug!("fetched jwks with {} keys", jwks.keys.len());
                let jwks = Arc::new(jwks);
                *self.jwks.write().await = Some(CachedJwks {
                    jwks: Arc::clone(&jwks),
                    fetched_at: Instant::now(),
                });
                refreshes.failed_at = None;
                Ok(jwks)
            }
            Err(error) => {
                if !paused {
                    refreshes.failed_at = Some(Instant::now());
                }
                self.cached(JWKS_MAX_STALE).await.ok_or(error)
            }
        }
    }

    async fn cached(&self, max_age: Duration) -> Option<Arc<Jwks>> {
        self.jwks
            .read()
            .await
            .as_ref()
            .filter(|cached| cached.fetched_at.elapsed() < max_age)
            .map(|cached| Arc::clone(&cached.jwks))
    }

    async fn fetch_jwks(&self) -> Result<Jwks, AuthError> {
        let url = format!("{}/protocol/openid-connect/certs", self.issuer);

        let resp = self
            .http
            .get(url)
            .send_traced(Peer::Internal)
            .await
            .map_err(|e| {
                warn!("failed to fetch jwks: {}", e);
                AuthError::Network {
                    message: e.to_string(),
                }
            })?;

        if resp.status().is_client_error() || resp.status().is_server_error() {
            warn!("failed to fetch jwks: {}", resp.status());
            return Err(AuthError::Network {
                message: format!("failed to fetch jwks: {}", resp.status()),
            });
        }

        let bytes = resp.bytes().await.map_err(|e| {
            warn!("failed to read jwks response body: {}", e);
            AuthError::Network {
                message: e.to_string(),
            }
        })?;

        let jwks: Jwks = serde_json::from_slice(&bytes).map_err(|e| AuthError::Network {
            message: e.to_string(),
        })?;

        Ok(jwks)
    }
}

impl AuthRepository for FerrisKeyRepository {
    async fn identify(&self, token: &str) -> Result<Identity, AuthError> {
        let claims = self.validate_token(token).await?;

        Ok(Identity::from(claims))
    }

    async fn validate_token(&self, token: &str) -> Result<Claims, AuthError> {
        let header = decode_header(token).map_err(|e| {
            warn!("failed to decode token header: {}", e);
            AuthError::InvalidToken {
                message: e.to_string(),
            }
        })?;

        let kid = header.kid.ok_or_else(|| {
            warn!("token is missing kid header");
            AuthError::InvalidToken {
                message: "missing kind".into(),
            }
        })?;

        let mut jwks = self.jwks(false).await?;

        // A key the cached set does not know is what a rotation looks like from
        // here. Re-fetch once before giving up, so a rotation costs one request
        // rather than every request failing until the TTL expires.
        if !jwks.keys.iter().any(|k| k.kid == kid) {
            jwks = self.jwks(true).await?;
        }

        let key = jwks
            .keys
            .iter()
            .find(|k| k.kid == kid)
            .ok_or_else(|| AuthError::KeyNotFound { key: kid.clone() })?;

        let decoding_key = DecodingKey::from_rsa_components(&key.n, &key.e).map_err(|e| {
            warn!("failed to build decoding key from jwk: {}", e);
            AuthError::Internal {
                message: e.to_string(),
            }
        })?;

        let mut validation = Validation::new(Algorithm::RS256);

        validation.set_issuer(&self.token_issuers);
        validation.set_audience(&self.audiences);
        validation.set_required_spec_claims(&["iss", "aud"]);
        validation.validate_exp = false;

        let data = decode::<Claims>(token, &decoding_key, &validation).map_err(|e| {
            warn!("failed to decode token: {}", e);
            AuthError::InvalidToken {
                message: e.to_string(),
            }
        })?;

        let claims = data.claims;

        let now = Utc::now().timestamp();

        if claims.exp.unwrap_or(0) < now {
            warn!("token is expired");
            return Err(AuthError::Expired);
        }

        Ok(claims)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use chrono::Utc;
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};

    use crate::{Audience, AuthError, Claims, Subject, domain::ports::AuthRepository};

    use reqwest::Client;

    use super::{FerrisKeyRepository, JWKS_MAX_STALE, JWKS_TTL, realm_audience};

    const TEST_PRIVATE_KEY_PEM: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQDHF23PRKIxgKZC
8b8NihRuCh/PTx8bdX+x5Mp6WR44eVFNirC/j9mhmtK5vezS3CokPgpl0g1CVfBp
iZR1OEZs+Y0cFFJBZTWxuDiUz3jAQIqQlN7WH6dNsOu14FJS799Tv4yAC/wtx7ig
yLpncaQYJE5CkSOAGd+P7YBT2ONtOs0dR0+bdTbDkpu1MlIEsVMojzJFVuGGKtJp
cgLrYVZKACNop5y84tQUJx7vLW2JfdEZleFJ6k4g9DNnl/Y6njLTsKVtCKakORf3
wiqbk80IQxN7labaVQlXd1GooBC+7mBxwyXbFW35eM31GgQBPVaqBOHpBLu60knW
t7hC0x/xAgMBAAECggEAHjaCfg1K1dtRn+Ai37GgJxDXQfUeYeLjZYI0bfu/N8/F
VFCjQPbaDom5x+E4IsmxhX16w3fsdjAng0STKHTJTzlRvjyhPPZYfydXQtH3X6mL
vaQx6umz0Hj0VE3+AEMRr5pmfnoTI3lnHdNIYnFe9yDvVW/EJOkIQcXHjzHfVZBt
ofFGHL8NjJ008VEVwDtscaCq+ibfoEghvI9GMffd/HqZAYd9qhrz+wiT8ZQAFbp5
kTlP6YBUJ+mo2K7OkNdGPivgaxQhijwqc9d53eFMrmnETxliAHN1Alniud16o1j8
TpaIwF0Y+y6trmHrKXWaQkVRbPfYT2QTSmpTeLe1jwKBgQDzEevZNdjBJWvjvqaX
5n5F3ZPQD67XKghgokkNa+uKrIvHrzG4HDXrR7R24SHBxTmHGgw2k3WRfaFBnoHN
n7BoJNK+M8ddP3b0ea2kFpPAkWuWmOxv0VQykt721vfkHohBu5ra5eoXXd4Efnj5
PqX50JCVPT+k5Xl4R9dpbniziwKBgQDRrp4QZoiX3GXEmddqIn5ZwMrY/ia9Z8M0
da3I/+PCUFw23HEP0T6LskS8g64dG63hhrCy0BZN+WrJQu/m82cAJaRsQCbzilIt
K6/3NtXlu4SmXotGxEpn26X03j0YO1osKLFgd2FiT/0KiIQYj1/Ipyst3YghCIjR
zYm1KKx58wKBgBAV4oa4UoTNpisnJb0tqrOS60I8l3RzuqQyeSUjPC4sJv/q7x5g
94x/bUjksygwlhMDvUUrUv9y0eYWyD5EUBdEQJIHuSzJk2SwXLZcLCD1Pqpzqkno
D2tdXtX0+eilwJyg/ql3x5sOQjAH8peD9tXmYHsP15NhAD3eeznl7qTrAoGBAIXj
8pqWXnJaEcHQWnUzQWseaGjXIPWg5E0DN805WL4jgj6l1Kw8+KtLUgjuLKf5nLZ9
wybrKNLxiPaq/3WBxyuY3b0h2b15fa/KTbqWEU94xeNWS6kMflaDMx2BK5HllFbO
RTVMBas5WGL5eSAVrRv7Yt8OrnYpdPRDQsOjDT9xAoGBAMq7pYVEJBWoyFYWDnSY
LoQgUrpiRssRjaCMHOpEBxjtOTv3TzeyzHWD7+r2+y/qToJXcdA8jEyhaSeUa7mr
9e2VtIC/6Ouhmfb0+mwgwO/zQHR0sd/ruyNc7v4FBgYfZ/XqvYtzzTZzhNmvX9gQ
HUim3t4M1KMtX1QmMKKCg4i4
-----END PRIVATE KEY-----"#;

    const TEST_KID: &str = "test-kid";
    const TEST_N: &str = "xxdtz0SiMYCmQvG_DYoUbgofz08fG3V_seTKelkeOHlRTYqwv4_ZoZrSub3s0twqJD4KZdINQlXwaYmUdThGbPmNHBRSQWU1sbg4lM94wECKkJTe1h-nTbDrteBSUu_fU7-MgAv8Lce4oMi6Z3GkGCROQpEjgBnfj-2AU9jjbTrNHUdPm3U2w5KbtTJSBLFTKI8yRVbhhirSaXIC62FWSgAjaKecvOLUFCce7y1tiX3RGZXhSepOIPQzZ5f2Op4y07ClbQimpDkX98Iqm5PNCEMTe5Wm2lUJV3dRqKAQvu5gccMl2xVt-XjN9RoEAT1WqgTh6QS7utJJ1re4QtMf8Q";
    const TEST_E: &str = "AQAB";

    fn build_token_with_header(header_json: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(header_json.as_bytes());
        let payload = URL_SAFE_NO_PAD.encode(br#"{"sub":"u"}"#);

        // Signature content is irrelevant for tests that fail before signature validation.
        format!("{header}.{payload}.sig")
    }

    fn start_server_with_response(status: &str, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind tcp listener");
        let addr = listener.local_addr().expect("failed to read local addr");
        let status = status.to_string();
        let body = body.to_string();

        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0_u8; 2048];
                let _ = stream.read(&mut buf);

                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        format!("http://{}", addr)
    }

    /// A JWKS endpoint that keeps serving, and counts how many times it was
    /// asked.
    ///
    /// `start_server_with_response` above accepts exactly one connection, which
    /// was enough while every validation fetched. Proving that a *second*
    /// validation does not fetch needs a server that would have answered it.
    fn start_counting_jwks_server(body: &str) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind tcp listener");
        let addr = listener.local_addr().expect("failed to read local addr");
        let body = body.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);

        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0_u8; 2048];
                let _ = stream.read(&mut buf);
                counter.fetch_add(1, Ordering::SeqCst);

                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        (format!("http://{}", addr), hits)
    }

    /// The behaviour the cache exists for.
    ///
    /// Every authenticated request used to make an HTTP call to the identity
    /// provider and log a line about it -- a round trip on the hot path, a log
    /// entry per request, and every request failing whenever the provider
    /// blinked.
    #[tokio::test]
    async fn a_second_validation_does_not_fetch_the_key_set_again() {
        let jwks = build_jwks_json(TEST_KID, "invalid-n", "AQAB");
        let (url, hits) = start_counting_jwks_server(&jwks);
        let repository = FerrisKeyRepository::new(url, vec![]);
        let token = build_signed_token(Utc::now().timestamp() + 3600, None);

        // Both fail (the modulus is not a real key) -- irrelevant here. What
        // matters is how many times the endpoint was asked.
        let _ = repository.identify(&token).await;
        let _ = repository.identify(&token).await;

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "the key set is fetched once"
        );
    }

    /// A token naming a key the cached set does not contain is what a rotation
    /// looks like from here. One extra fetch is the right cost; failing every
    /// request until the TTL expires is not.
    #[tokio::test]
    async fn an_unknown_key_id_refetches_once_before_giving_up() {
        let jwks = build_jwks_json("some-other-kid", "invalid-n", "AQAB");
        let (url, hits) = start_counting_jwks_server(&jwks);
        let repository = FerrisKeyRepository::new(url, vec![]);
        let token = build_signed_token(Utc::now().timestamp() + 3600, None);

        let error = repository
            .identify(&token)
            .await
            .expect_err("the key set does not contain the token's kid");

        assert!(matches!(error, AuthError::KeyNotFound { .. }));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "cached set, then one refetch in case the keys rotated"
        );
    }

    impl FerrisKeyRepository {
        async fn age_the_key_set(&self, by: Duration) {
            let mut slot = self.jwks.write().await;
            let cached = slot.as_mut().expect("a cached key set");
            cached.fetched_at = cached.fetched_at.checked_sub(by).expect("an instant");
        }
    }

    fn token_naming(kid: &str) -> String {
        build_token_with_header(&format!(r#"{{"alg":"RS256","kid":"{kid}"}}"#))
    }

    #[tokio::test]
    async fn tokens_with_unknown_keys_do_not_fetch_the_key_set_each_time() {
        let jwks = build_jwks_json(TEST_KID, TEST_N, TEST_E);
        let (url, hits) = start_counting_jwks_server(&jwks);
        let repository = FerrisKeyRepository::new(url, vec![]);

        for kid in 0..20 {
            let refused = repository.identify(&token_naming(&kid.to_string())).await;
            assert!(matches!(refused, Err(AuthError::KeyNotFound { .. })));
        }

        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_old_key_set_serves_while_the_provider_is_down() {
        // It answers once, then refuses every connection.
        let issuer =
            start_server_with_response("200 OK", &build_jwks_json(TEST_KID, TEST_N, TEST_E));
        let repository = repository_for(&issuer);
        let token = token_from(&issuer, TEST_AUDIENCE, None);
        repository.identify(&token).await.expect("identified");

        repository.age_the_key_set(JWKS_TTL).await;
        repository
            .identify(&token)
            .await
            .expect("identified with the old key set");

        repository.age_the_key_set(JWKS_MAX_STALE).await;
        assert!(repository.identify(&token).await.is_err(), "too old");
    }

    #[tokio::test]
    async fn requests_do_not_each_wait_for_a_provider_that_hangs() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
        let issuer = format!("http://{}", listener.local_addr().expect("an address"));
        let mut repository = repository_for(&issuer);
        repository.http = Arc::new(
            Client::builder()
                .timeout(Duration::from_millis(200))
                .build()
                .expect("a client"),
        );
        let token = token_from(&issuer, TEST_AUDIENCE, None);
        let started = Instant::now();

        for _ in 0..20 {
            assert!(repository.identify(&token).await.is_err());
        }

        assert!(started.elapsed() < Duration::from_secs(2));
    }

    fn jwks_server() -> String {
        start_counting_jwks_server(&build_jwks_json(TEST_KID, TEST_N, TEST_E)).0
    }

    fn repository_for(issuer: &str) -> FerrisKeyRepository {
        FerrisKeyRepository::new(issuer, vec![TEST_AUDIENCE.to_string()])
    }

    fn token_from(iss: &str, aud: &str, client_id: Option<String>) -> String {
        build_token(
            iss,
            aud,
            Utc::now().timestamp() + 120,
            client_id,
            "openid profile email",
        )
    }

    fn build_jwks_json(kid: &str, n: &str, e: &str) -> String {
        format!(r#"{{"keys":[{{"kid":"{kid}","n":"{n}","e":"{e}"}}]}}"#)
    }

    const TEST_AUDIENCE: &str = "autharie-realm";

    fn build_signed_token(exp: i64, client_id: Option<String>) -> String {
        build_token(
            "https://auth.ferriscord.com",
            TEST_AUDIENCE,
            exp,
            client_id,
            "openid profile email",
        )
    }

    fn build_token(
        iss: &str,
        aud: &str,
        exp: i64,
        client_id: Option<String>,
        scope: &str,
    ) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(TEST_KID.to_string());

        let claims = Claims {
            sub: Subject("user-123".to_string()),
            iss: iss.to_string(),
            aud: Some(Audience::Single(aud.to_string())),
            exp: Some(exp),
            email: Some("john.doe@example.com".to_string()),
            email_verified: Some(true),
            name: Some("John Doe".to_string()),
            preferred_username: Some("johndoe".to_string()),
            given_name: Some("John".to_string()),
            family_name: Some("Doe".to_string()),
            scope: scope.to_string(),
            client_id,
            realm_access: None,
            act: None,
            extra: serde_json::Map::new(),
        };

        let key = EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY_PEM.as_bytes())
            .expect("failed to build rsa encoding key");

        encode(&header, &claims, &key).expect("failed to encode jwt")
    }

    #[test]
    fn new_keeps_explicit_audiences_and_trims_the_issuer() {
        let repo = FerrisKeyRepository::new(
            "https://auth.ferriscord.com/realms/autharie/",
            vec!["autharie-api".to_string(), "autharie-realm".to_string()],
        );

        assert_eq!(repo.issuer, "https://auth.ferriscord.com/realms/autharie");
        assert_eq!(repo.audiences, ["autharie-api", "autharie-realm"]);
    }

    #[test]
    fn new_defaults_the_audience_to_the_realm_audience() {
        let repo = FerrisKeyRepository::new("https://id.example/realms/autharie", vec![]);

        assert_eq!(repo.audiences, ["autharie-realm"]);
    }

    #[test]
    fn no_audience_is_derived_from_an_issuer_that_names_no_realm() {
        assert_eq!(realm_audience("https://id.example"), None);
        assert_eq!(realm_audience("https://id.example/realms/"), None);
        assert_eq!(realm_audience("https://id.example/realms/a/b"), None);
    }

    #[tokio::test]
    async fn test_validate_token_returns_invalid_token_for_bad_format() {
        let repo = FerrisKeyRepository::new("http://localhost:65530", vec![]);

        let err = repo
            .validate_token("not-a-jwt")
            .await
            .expect_err("expected invalid token error");

        assert!(matches!(err, AuthError::InvalidToken { .. }));
    }

    #[tokio::test]
    async fn test_validate_token_returns_invalid_token_when_kid_is_missing() {
        let repo = FerrisKeyRepository::new("http://localhost:65530", vec![]);
        let token = build_token_with_header(r#"{"alg":"RS256","typ":"JWT"}"#);

        let err = repo
            .validate_token(&token)
            .await
            .expect_err("expected invalid token error");

        match err {
            AuthError::InvalidToken { message } => assert!(message.contains("missing kind")),
            other => panic!("expected invalid token error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_validate_token_returns_network_error_when_jwks_fails() {
        let repo = FerrisKeyRepository::new("http://no-such-issuer.invalid", vec![]);
        let token = build_token_with_header(r#"{"alg":"RS256","typ":"JWT","kid":"test-kid"}"#);

        let err = repo
            .validate_token(&token)
            .await
            .expect_err("expected network error");

        match err {
            AuthError::Network { .. } => {}
            other => panic!("expected network error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_fetch_jwks_returns_network_error_for_http_status_error() {
        let issuer = start_server_with_response("500 Internal Server Error", r#"{"keys":[]}"#);
        let repo = FerrisKeyRepository::new(issuer, vec![]);

        let err = repo.fetch_jwks().await.expect_err("expected network error");

        match err {
            AuthError::Network { message } => {
                assert!(message.contains("failed to fetch jwks: 500 Internal Server Error"));
            }
            other => panic!("expected network error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_fetch_jwks_returns_network_error_for_invalid_json() {
        let issuer = start_server_with_response("200 OK", "not-json");
        let repo = FerrisKeyRepository::new(issuer, vec![]);

        let err = repo.fetch_jwks().await.expect_err("expected network error");

        assert!(matches!(err, AuthError::Network { .. }));
    }

    #[tokio::test]
    async fn test_validate_token_returns_key_not_found_when_kid_not_in_jwks() {
        // A serving endpoint rather than a one-shot one: an unknown kid now
        // refetches once, in case the keys rotated, before giving up. A server
        // that answers once would fail this on the retry rather than on the
        // behaviour under test.
        let (issuer, _hits) =
            start_counting_jwks_server(&build_jwks_json("other-kid", TEST_N, TEST_E));
        let repo = FerrisKeyRepository::new(issuer, vec![]);
        let token = build_token_with_header(r#"{"alg":"RS256","typ":"JWT","kid":"wanted-kid"}"#);

        let err = repo
            .validate_token(&token)
            .await
            .expect_err("expected key-not-found error");

        match err {
            AuthError::KeyNotFound { key } => assert_eq!(key, "wanted-kid"),
            other => panic!("expected key-not-found error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_validate_token_returns_internal_for_invalid_rsa_components() {
        let issuer =
            start_server_with_response("200 OK", &build_jwks_json(TEST_KID, "!!!", TEST_E));
        let repo = FerrisKeyRepository::new(issuer, vec![]);
        let token = build_token_with_header(r#"{"alg":"RS256","typ":"JWT","kid":"test-kid"}"#);

        let err = repo
            .validate_token(&token)
            .await
            .expect_err("expected internal error");

        assert!(matches!(err, AuthError::Internal { .. }));
    }

    #[tokio::test]
    async fn test_validate_token_returns_expired_for_past_exp() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = build_token(
            &issuer,
            TEST_AUDIENCE,
            Utc::now().timestamp() - 120,
            None,
            "openid",
        );

        let err = repo
            .validate_token(&token)
            .await
            .expect_err("expected expired error");

        assert!(matches!(err, AuthError::Expired));
    }

    #[tokio::test]
    async fn test_validate_token_returns_claims_for_valid_token() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = token_from(&issuer, TEST_AUDIENCE, None);

        let claims = repo
            .validate_token(&token)
            .await
            .expect("expected valid claims");

        assert_eq!(claims.sub.0, "user-123");
        assert_eq!(claims.preferred_username, Some("johndoe".to_string()));
    }

    #[tokio::test]
    async fn test_identity_returns_identity_from_valid_token() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = token_from(&issuer, TEST_AUDIENCE, Some("ferriscord-bot".to_string()));

        let identity = repo.identify(&token).await.expect("expected identity");

        assert!(identity.is_client());
        assert_eq!(identity.id(), "user-123");
        assert_eq!(identity.username(), "ferriscord-bot");
    }

    #[tokio::test]
    async fn a_token_from_another_issuer_is_refused() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = token_from("https://id.example/realms/other", TEST_AUDIENCE, None);

        let err = repo.validate_token(&token).await.expect_err("wrong iss");

        assert!(matches!(err, AuthError::InvalidToken { .. }));
    }

    #[tokio::test]
    async fn a_token_from_any_configured_token_issuer_is_accepted() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer).with_token_issuers(vec![
            "http://localhost:3334/realms/autharie/".to_string(),
            "http://ferriskey-api:3333/realms/autharie".to_string(),
        ]);

        for iss in [
            "http://localhost:3334/realms/autharie",
            "http://ferriskey-api:3333/realms/autharie",
        ] {
            let token = token_from(iss, TEST_AUDIENCE, None);
            repo.validate_token(&token).await.expect("configured iss");
        }

        let own = token_from(&issuer, TEST_AUDIENCE, None);
        repo.validate_token(&own).await.expect("the issuer itself");

        let stranger = token_from("http://elsewhere/realms/autharie", TEST_AUDIENCE, None);
        assert!(repo.validate_token(&stranger).await.is_err());
    }

    #[tokio::test]
    async fn a_token_for_another_audience_is_refused() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = token_from(&issuer, "https://gateway.example/mcp", None);

        let err = repo.validate_token(&token).await.expect_err("wrong aud");

        assert!(matches!(err, AuthError::InvalidToken { .. }));
    }

    #[tokio::test]
    async fn a_token_carrying_any_accepted_audience_is_accepted() {
        let issuer = jwks_server();
        let repo = FerrisKeyRepository::new(
            &issuer,
            vec!["autharie-api".to_string(), TEST_AUDIENCE.to_string()],
        );
        let token = token_from(&issuer, "autharie-api", None);

        repo.validate_token(&token)
            .await
            .expect("accepted audience");
    }

    #[tokio::test]
    async fn the_issuer_is_matched_whatever_trailing_slash_it_is_configured_with() {
        let issuer = jwks_server();
        let repo = FerrisKeyRepository::new(format!("{issuer}/"), vec![TEST_AUDIENCE.to_string()]);
        let token = token_from(&issuer, TEST_AUDIENCE, None);

        repo.validate_token(&token).await.expect("same issuer");
    }

    #[tokio::test]
    async fn no_configured_audience_refuses_every_token() {
        let issuer = jwks_server();
        let repo = FerrisKeyRepository::new(&issuer, vec![]);
        let token = token_from(&issuer, TEST_AUDIENCE, None);

        assert!(repo.validate_token(&token).await.is_err());
    }

    #[tokio::test]
    async fn the_scope_claim_reaches_the_identity() {
        let issuer = jwks_server();
        let repo = repository_for(&issuer);
        let token = build_token(
            &issuer,
            TEST_AUDIENCE,
            Utc::now().timestamp() + 120,
            None,
            "openid  profile deployments:read",
        );

        let identity = repo.identify(&token).await.expect("identity");

        assert_eq!(identity.scopes(), ["openid", "profile", "deployments:read"]);
    }
}

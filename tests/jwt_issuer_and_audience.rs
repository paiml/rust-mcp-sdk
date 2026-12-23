//! A signed, unexpired token is accepted only when it was issued by the
//! configured issuer FOR the configured audience. Both public validators are
//! driven against a live key set, which also proves the first token does not
//! panic for want of a crypto backend.

#![cfg(all(
    feature = "jwt-auth",
    feature = "streamable-http",
    not(target_arch = "wasm32")
))]

use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{KeyPair, RsaKeyPair, RsaPublicKeyComponents};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use pmcp::server::auth::config::JwtValidatorConfig;
use pmcp::server::auth::{
    AuthContext, GenericOidcConfig, GenericOidcProvider, IdentityProvider, JwtValidator,
    MultiTenantJwtValidator, TokenValidator, ValidationConfig,
};
use serde_json::{json, Value};

const ISSUER: &str = "https://issuer.example";
const AUDIENCE: &str = "this-app";

struct Issuer {
    key: RsaKeyPair,
    jwks_uri: String,
}

impl Issuer {
    async fn start() -> Self {
        let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        let public = RsaPublicKeyComponents::<Vec<u8>>::from(key.public_key());
        let jwks = json!({"keys": [{
            "kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n),
            "e": URL_SAFE_NO_PAD.encode(public.e),
        }]});
        let app = axum::Router::new().route(
            "/jwks",
            axum::routing::get(move || async move { axum::Json(jwks) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let jwks_uri = format!("http://{}/jwks", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { key, jwks_uri }
    }

    /// Sign `claims`, adding a subject and a future expiry.
    fn token(&self, mut claims: Value) -> String {
        let exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 600;
        let map = claims.as_object_mut().unwrap();
        map.entry("sub").or_insert(json!("alice"));
        map.entry("exp").or_insert(json!(exp));
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT","kid":"k1"}"#),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &aws_lc_rs::signature::RSA_PKCS1_SHA256,
                &aws_lc_rs::rand::SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .unwrap();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

fn single_tenant(jwks_uri: &str, audience: &str) -> JwtValidatorConfig {
    let mut config = JwtValidatorConfig::cognito("r", "p", audience);
    config.issuer = ISSUER.to_string();
    config.jwks_uri = Some(jwks_uri.to_string());
    config
}

#[tokio::test]
async fn both_validators_bind_tokens_to_issuer_and_audience() {
    let issuer = Issuer::start().await;
    let single = JwtValidator::new(single_tenant(&issuer.jwks_uri, AUDIENCE))
        .await
        .unwrap();
    let multi = MultiTenantJwtValidator::new();
    let config = ValidationConfig::new(ISSUER, &issuer.jwks_uri, AUDIENCE);

    let cases = [
        (true, json!({"iss": ISSUER, "aud": AUDIENCE})),
        (true, json!({"iss": ISSUER, "aud": ["other", AUDIENCE]})),
        // An AWS Cognito access token: no `aud`, the app client in `client_id`.
        (
            true,
            json!({"iss": ISSUER, "token_use": "access", "client_id": AUDIENCE}),
        ),
        (false, json!({"iss": ISSUER})),
        (false, json!({"iss": ISSUER, "aud": "other"})),
        (false, json!({"iss": ISSUER, "aud": ["other"]})),
        (
            false,
            json!({"iss": ISSUER, "aud": null, "client_id": AUDIENCE}),
        ),
        (false, json!({"iss": ISSUER, "client_id": AUDIENCE})),
        (
            false,
            json!({"iss": ISSUER, "token_use": "access", "client_id": "other"}),
        ),
        (
            false,
            json!({"iss": ISSUER, "aud": "other", "token_use": "access", "client_id": AUDIENCE}),
        ),
        (false, json!({"aud": AUDIENCE})),
        (
            false,
            json!({"iss": "https://other.example", "aud": AUDIENCE}),
        ),
        (false, json!({"iss": [ISSUER], "aud": AUDIENCE})),
        (false, json!({"iss": ISSUER, "aud": AUDIENCE, "exp": 1})),
    ];
    for (accepted, claims) in cases {
        let token = issuer.token(claims.clone());
        let one = single.validate(&token).await;
        let many = multi.validate(&token, &config).await;
        assert_eq!(one.is_ok(), accepted, "single-tenant {claims}: {one:?}");
        assert_eq!(many.is_ok(), accepted, "multi-tenant {claims}: {many:?}");
        if accepted {
            assert_eq!(one.unwrap().subject, "alice");
            assert_eq!(many.unwrap().subject, "alice");
        }
    }
}

#[tokio::test]
async fn a_token_signed_by_another_key_is_refused() {
    let issuer = Issuer::start().await;
    let forger = Issuer::start().await;
    let token = forger.token(json!({"iss": ISSUER, "aud": AUDIENCE}));
    let config = ValidationConfig::new(ISSUER, &issuer.jwks_uri, AUDIENCE);
    assert!(MultiTenantJwtValidator::new()
        .validate(&token, &config)
        .await
        .is_err());
}

#[tokio::test]
async fn a_configured_token_use_must_be_present() {
    let issuer = Issuer::start().await;
    let config =
        ValidationConfig::new(ISSUER, &issuer.jwks_uri, AUDIENCE).with_required_token_use("access");
    let validator = MultiTenantJwtValidator::new();
    for (accepted, claims) in [
        (
            true,
            json!({"iss": ISSUER, "aud": AUDIENCE, "token_use": "access"}),
        ),
        (
            false,
            json!({"iss": ISSUER, "aud": AUDIENCE, "token_use": "id"}),
        ),
        (false, json!({"iss": ISSUER, "aud": AUDIENCE})),
    ] {
        let result = validator.validate(&issuer.token(claims), &config).await;
        assert_eq!(result.is_ok(), accepted, "{result:?}");
    }
}

#[tokio::test]
async fn an_empty_audience_is_refused_as_configuration() {
    let issuer = Issuer::start().await;
    let token = issuer.token(json!({"iss": ISSUER, "aud": ""}));
    for audience in ["", "  "] {
        assert!(JwtValidator::new(single_tenant(&issuer.jwks_uri, audience))
            .await
            .is_err());
        let config = ValidationConfig::new(ISSUER, &issuer.jwks_uri, audience);
        assert!(MultiTenantJwtValidator::new()
            .validate(&token, &config)
            .await
            .is_err());
    }
}

#[tokio::test]
async fn a_token_is_refused_before_its_start_date() {
    let issuer = Issuer::start().await;
    let validator = JwtValidator::new(single_tenant(&issuer.jwks_uri, AUDIENCE))
        .await
        .unwrap();
    let claims = |nbf: u64| json!({"iss": ISSUER, "aud": AUDIENCE, "nbf": nbf});

    let started = issuer.token(claims(1_000_000_000));
    validator.validate(&started).await.unwrap();

    let in_2100 = issuer.token(claims(4_102_444_800));
    let refusal = validator.validate(&in_2100).await.unwrap_err();
    assert!(refusal.to_string().contains("not yet valid"), "{refusal}");
}

const RS256: &str = r#"{"alg":"RS256","typ":"JWT","kid":"k1"}"#;

fn from_now(seconds: i64) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    now.checked_add_signed(seconds).unwrap()
}

impl Issuer {
    /// Sign `claims` as they are, under any header and RSA digest.
    fn sign(
        &self,
        header: &str,
        digest: &'static dyn aws_lc_rs::signature::RsaEncoding,
        claims: &Value,
    ) -> String {
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                digest,
                &aws_lc_rs::rand::SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .unwrap();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

/// Three public ways to check a token, all trusting one local issuer.
struct Checkers {
    issuer: Issuer,
    name: String,
    single: JwtValidator,
    multi: MultiTenantJwtValidator,
    config: ValidationConfig,
    provider: GenericOidcProvider,
}

impl Checkers {
    async fn start() -> Self {
        let issuer = Issuer::start().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let name = format!("http://{}", listener.local_addr().unwrap());
        let discovery = json!({
            "issuer": name,
            "authorization_endpoint": format!("{name}/authorize"),
            "token_endpoint": format!("{name}/token"),
            "jwks_uri": issuer.jwks_uri,
        });
        let app = axum::Router::new().route(
            "/.well-known/openid-configuration",
            axum::routing::get(move || async move { axum::Json(discovery) }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });

        let mut single = single_tenant(&issuer.jwks_uri, AUDIENCE);
        single.issuer = name.clone();
        let provider = GenericOidcConfig::new("local", "Local", &name, AUDIENCE);
        Self {
            single: JwtValidator::new(single).await.unwrap(),
            multi: MultiTenantJwtValidator::new(),
            config: ValidationConfig::new(&name, &issuer.jwks_uri, AUDIENCE),
            provider: GenericOidcProvider::new(provider).await.unwrap(),
            issuer,
            name,
        }
    }

    fn claims(&self) -> Value {
        json!({"iss": self.name, "aud": AUDIENCE, "sub": "alice", "exp": from_now(600)})
    }

    async fn all_accept(&self, token: &str) {
        for result in self.check(token).await {
            assert_eq!(result.unwrap().subject, "alice");
        }
    }

    /// Every checker refuses `token`, and for the stated reason.
    async fn all_refuse(&self, token: &str, reason: &str) {
        for result in self.check(token).await {
            let refusal = result.unwrap_err().to_string();
            assert!(refusal.contains(reason), "{reason}: {refusal}");
        }
    }

    async fn check(&self, token: &str) -> [pmcp::Result<AuthContext>; 3] {
        [
            self.single.validate(token).await,
            self.multi.validate(token, &self.config).await,
            self.provider.validate_token(token).await,
        ]
    }
}

#[tokio::test]
async fn only_a_good_token_passes_every_checker() {
    let checkers = Checkers::start().await;
    let forger = Issuer::start().await;
    let sha256 = &aws_lc_rs::signature::RSA_PKCS1_SHA256;
    let sign = |header: &str, claims: &Value| checkers.issuer.sign(header, sha256, claims);
    let good = checkers.claims();

    checkers.all_accept(&sign(RS256, &good)).await;

    let mut expired = good.clone();
    expired["exp"] = json!(from_now(-600));
    checkers
        .all_refuse(&sign(RS256, &expired), "Token expired")
        .await;

    checkers
        .all_refuse(&forger.sign(RS256, sha256, &good), "Invalid signature")
        .await;

    // Correctly signed by the trusted key, with an algorithm nobody asked for.
    let rs384 = checkers.issuer.sign(
        r#"{"alg":"RS384","typ":"JWT","kid":"k1"}"#,
        &aws_lc_rs::signature::RSA_PKCS1_SHA384,
        &good,
    );
    checkers.all_refuse(&rs384, "Token validation failed").await;

    let mut elsewhere = good.clone();
    elsewhere["aud"] = json!("other");
    checkers
        .all_refuse(&sign(RS256, &elsewhere), "Invalid audience")
        .await;

    let unknown = sign(r#"{"alg":"RS256","typ":"JWT","kid":"k2"}"#, &good);
    checkers.all_refuse(&unknown, "Unknown key ID").await;
}

/// RFC 7515 section 4.1.11: an extension marked critical must be understood.
#[tokio::test]
async fn a_token_with_an_unknown_critical_extension_is_refused() {
    let checkers = Checkers::start().await;
    let token = checkers.issuer.sign(
        r#"{"alg":"RS256","typ":"JWT","kid":"k1","crit":["x-new"],"x-new":true}"#,
        &aws_lc_rs::signature::RSA_PKCS1_SHA256,
        &checkers.claims(),
    );
    checkers.all_refuse(&token, "Token validation failed").await;
}

/// RFC 7519 section 2: `exp` may carry a fraction of a second.
#[tokio::test]
async fn a_login_whose_end_has_a_fraction_ends() {
    let checkers = Checkers::start().await;
    let ends = from_now(600);
    let mut claims = checkers.claims();
    claims["exp"] = json!(ends as f64 + 0.5);
    let sha256 = &aws_lc_rs::signature::RSA_PKCS1_SHA256;
    let token = checkers.issuer.sign(RS256, sha256, &claims);
    for caller in checkers.check(&token).await {
        assert_eq!(caller.unwrap().expires_at, Some(ends));
    }
}

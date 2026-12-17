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
use pmcp::server::auth::{JwtValidator, MultiTenantJwtValidator, TokenValidator, ValidationConfig};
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

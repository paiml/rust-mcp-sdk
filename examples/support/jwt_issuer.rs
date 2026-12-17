//! An OpenID identity provider on localhost, for `s61` and the browser test
//! (`crates/mcp-e2e-tests/tests/auth.rs`): it signs whatever claims it is given.

use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{KeyPair, RsaKeyPair, RsaPublicKeyComponents, RSA_PKCS1_SHA256};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// An identity provider on localhost: discovery document, key set, signing key.
pub struct Issuer {
    pub url: String,
    pub jwks_uri: String,
    key: RsaKeyPair,
}

impl Issuer {
    pub async fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let jwks_uri = format!("{url}/jwks");
        let key = RsaKeyPair::generate(KeySize::Rsa2048)?;
        let public = RsaPublicKeyComponents::<Vec<u8>>::from(key.public_key());
        let jwks = json!({"keys": [{
            "kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n),
            "e": URL_SAFE_NO_PAD.encode(public.e),
        }]});
        let discovery = json!({
            "issuer": url, "jwks_uri": jwks_uri,
            "authorization_endpoint": format!("{url}/authorize"),
            "token_endpoint": format!("{url}/token"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
            "code_challenge_methods_supported": ["S256"],
        });
        let serve = |body: Value| axum::routing::get(move || async move { axum::Json(body) });
        let app = axum::Router::new()
            .route("/jwks", serve(jwks))
            .route("/.well-known/openid-configuration", serve(discovery));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self { url, jwks_uri, key })
    }

    /// Sign `claims` as alice's, valid for ten minutes.
    pub fn sign(&self, mut claims: Value) -> Result<String, Box<dyn std::error::Error>> {
        let expiry = SystemTime::now() + Duration::from_mins(10);
        claims["sub"] = json!("alice");
        claims["exp"] = json!(expiry.duration_since(UNIX_EPOCH)?.as_secs());
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT","kid":"k1"}"#),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        let random = aws_lc_rs::rand::SystemRandom::new();
        self.key.sign(
            &RSA_PKCS1_SHA256,
            &random,
            signed.as_bytes(),
            &mut signature,
        )?;
        Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }
}

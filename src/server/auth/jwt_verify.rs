//! The token checks both JWT validators share: signature, lifetime, issuer and
//! audience.

use crate::error::{Error, ErrorCode, Result};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde_json::Value;
use std::time::Duration;

/// Choose the process-wide crypto backend, once.
///
/// `jsonwebtoken` panics on the first token when its features name no backend,
/// or name two because another crate in the build enabled the other one.
pub(super) fn install_crypto_provider() {
    // An error means the application installed its own choice first; keep it.
    let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
}

fn refused(message: &str) -> Error {
    Error::protocol(ErrorCode::AUTHENTICATION_REQUIRED, message)
}

/// Refuse a configuration that names no audience.
pub(super) fn require_audience(audience: &str) -> Result<()> {
    if audience.trim().is_empty() {
        return Err(Error::validation(
            "JWT validation requires a non-empty audience",
        ));
    }
    Ok(())
}

/// Verify `token` and return its claims.
pub(super) fn verify(
    token: &str,
    key: &DecodingKey,
    issuer: &str,
    audience: &str,
    leeway_seconds: u64,
) -> Result<Value> {
    require_audience(audience)?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = leeway_seconds;
    validation.validate_nbf = true;
    // Issuer and audience are checked below: `jsonwebtoken` skips each one when
    // the token simply omits it.
    validation.validate_aud = false;

    let claims = jsonwebtoken::decode::<Value>(token, key, &validation)
        .map_err(|e| {
            refused(match e.kind() {
                ErrorKind::ExpiredSignature => "Token expired",
                ErrorKind::InvalidSignature => "Invalid signature",
                ErrorKind::ImmatureSignature => "Token not yet valid",
                _ => "Token validation failed",
            })
        })?
        .claims;

    if claims.get("iss").and_then(Value::as_str) != Some(issuer) {
        return Err(refused("Invalid issuer"));
    }
    if !is_for_audience(&claims, audience) {
        return Err(refused("Invalid audience"));
    }
    Ok(claims)
}

/// When a token with these claims ends, in Unix seconds. `exp` may carry a
/// fraction (RFC 7519, section 2), and such a login ends too.
pub(super) fn ends_at(claims: &Value) -> Option<u64> {
    let exp = claims.get("exp")?;
    exp.as_u64().or_else(|| {
        let exp = Duration::try_from_secs_f64(exp.as_f64()?).ok()?;
        Some(exp.as_secs())
    })
}

/// Was this token issued for `audience`?
fn is_for_audience(claims: &Value, audience: &str) -> bool {
    match claims.get("aud") {
        Some(Value::String(aud)) => aud == audience,
        Some(Value::Array(auds)) => auds.iter().any(|aud| aud.as_str() == Some(audience)),
        Some(_) => false,
        // AWS Cognito access tokens have no `aud`; they name the app client in
        // `client_id`. `token_use` is what marks a token as one of those.
        None => {
            claims.get("token_use").and_then(Value::as_str) == Some("access")
                && claims.get("client_id").and_then(Value::as_str) == Some(audience)
        },
    }
}

//! JWT validation: the four ways pmcp checks a token, against a live key set.
//!
//! Every token here is correctly signed and unexpired. What differs is who
//! issued it and for whom. Until pmcp 2.27 a token that simply omitted `iss` or
//! `aud` passed.
//!
//! The AWS Cognito configuration is the real one with its issuer and key set
//! pointed at this process, since `CognitoProvider::new` always talks to AWS.
//!
//! Run with: `cargo run --example s61_auth_jwt --features full`

#[path = "support/auth_probe.rs"]
mod auth_probe;
#[path = "support/jwt_issuer.rs"]
mod jwt_issuer;

use auth_probe::Report;
use jwt_issuer::Issuer;
use pmcp::server::auth::config::JwtValidatorConfig;
use pmcp::server::auth::{
    GenericOidcConfig, GenericOidcProvider, IdentityProvider, JwtValidator,
    MultiTenantJwtValidator, TokenValidator, ValidationConfig,
};
use serde_json::json;

const APP: &str = "this-app";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = Report::new("s61_auth_jwt");
    let issuer = Issuer::start().await?;
    let iss = issuer.url.as_str();

    let mut config = JwtValidatorConfig::cognito("local", "pool", APP);
    config.issuer = issuer.url.clone();
    config.jwks_uri = Some(issuer.jwks_uri.clone());
    let single = JwtValidator::new(config.clone()).await?;

    let multi = MultiTenantJwtValidator::new();
    let tenant = ValidationConfig::new(iss, &issuer.jwks_uri, APP);
    let mut cognito = ValidationConfig::cognito("local", "pool", APP);
    cognito.issuer = issuer.url.clone();
    cognito.jwks_uri = issuer.jwks_uri.clone();

    let oidc = GenericOidcConfig::new("local", "Local", iss, APP);
    let oidc = GenericOidcProvider::new(oidc).await?;

    // `token_use` is what a Cognito configuration also requires; others ignore it.
    let tokens = [
        (
            true,
            "for this app",
            json!({"iss": iss, "aud": APP, "token_use": "access"}),
        ),
        (
            false,
            "names no audience",
            json!({"iss": iss, "token_use": "access"}),
        ),
        (
            false,
            "for another app",
            json!({"iss": iss, "aud": "other", "token_use": "access"}),
        ),
        (
            false,
            "names no issuer",
            json!({"aud": APP, "token_use": "access"}),
        ),
        (
            false,
            "from another issuer",
            json!({"iss": "https://other.example", "aud": APP, "token_use": "access"}),
        ),
        (
            false,
            "not valid until 2100",
            json!({"iss": iss, "aud": APP, "token_use": "access", "nbf": 4_102_444_800_u64}),
        ),
    ];
    for (legitimate, attempt, claims) in tokens {
        let token = issuer.sign(claims)?;
        for (surface, accepted) in [
            ("jwt-single-tenant", single.validate(&token).await.is_ok()),
            (
                "jwt-multi-tenant",
                multi.validate(&token, &tenant).await.is_ok(),
            ),
            (
                "jwt-cognito",
                multi.validate(&token, &cognito).await.is_ok(),
            ),
            ("jwt-oidc", oidc.validate_token(&token).await.is_ok()),
        ] {
            if legitimate {
                report.must_grant(surface, attempt, accepted);
            } else {
                report.must_refuse(surface, attempt, accepted);
            }
        }
    }

    // Cognito access tokens carry the app in `client_id` and have no `aud`.
    for (legitimate, app) in [(true, APP), (false, "other")] {
        let claims = json!({"iss": iss, "client_id": app, "token_use": "access"});
        let accepted = multi
            .validate(&issuer.sign(claims)?, &cognito)
            .await
            .is_ok();
        if legitimate {
            report.must_grant("jwt-cognito", "access token, this client", accepted);
        } else {
            report.must_refuse("jwt-cognito", "access token, other client", accepted);
        }
    }
    let token = issuer.sign(json!({"iss": iss, "aud": APP}))?;
    let accepted = multi.validate(&token, &cognito).await.is_ok();
    report.must_refuse("jwt-cognito", "token_use is missing", accepted);

    // An audience left blank would otherwise mean "any".
    let token = issuer.sign(json!({"iss": iss, "aud": ""}))?;
    config.audience = String::new();
    let accepted = match JwtValidator::new(config).await {
        Ok(validator) => validator.validate(&token).await.is_ok(),
        Err(_) => false,
    };
    report.must_refuse("jwt-single-tenant", "no audience configured", accepted);
    let blank = ValidationConfig::new(iss, &issuer.jwks_uri, "");
    let accepted = multi.validate(&token, &blank).await.is_ok();
    report.must_refuse("jwt-multi-tenant", "no audience configured", accepted);

    Ok(report.finish()?)
}

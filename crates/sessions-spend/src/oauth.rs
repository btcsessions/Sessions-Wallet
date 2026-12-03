//! "Sign in with Bitrefill": OAuth 2.1 authorisation code with PKCE, as a
//! public client (no secret: this is an app on the user's own device).
//!
//! Checked against the live server (December 2026):
//! * an app registers itself at [`REGISTER`] without approval;
//! * the sign-in page accepts `http://127.0.0.1:<any port>/callback` and a
//!   registered custom scheme as the place to come back to;
//! * access lasts 6 hours; the renewal token lasts 7 days and is single-use
//!   (each renewal returns the next one), per Bitrefill's guide.
//!
//! The user signs in on bitrefill.com in their own browser: the wallet never
//! sees a password, only the code the browser comes back with.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine;
use bitcoin::hashes::{sha256, Hash};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{now, Result, SpendError};

pub const ISSUER: &str = "https://api.bitrefill.com/oauth/mcp";
pub const AUTHORIZE: &str = "https://api.bitrefill.com/oauth/mcp/authorize";
pub const TOKEN: &str = "https://api.bitrefill.com/oauth/mcp/token";
pub const REGISTER: &str = "https://api.bitrefill.com/oauth/mcp/register";
pub const REVOKE: &str = "https://api.bitrefill.com/oauth/mcp/revoke";
/// What the tokens are for (RFC 8707); required on every request.
pub const RESOURCE: &str = "https://api.bitrefill.com/mcp";
const SCOPE: &str = "mcp";

/// Where the browser comes back to on a computer: a port on this machine,
/// picked at sign-in. Registered without a port; any port is accepted.
pub const LOOPBACK: &str = "http://127.0.0.1/callback";
/// Where the browser comes back to on a phone: the app's own link scheme.
pub const APP_LINK: &str = "sessionswallet://bitrefill/callback";

/// Where each server address lives (the real ones, or a test server's).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub register: String,
    pub revoke: String,
    pub resource: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            issuer: ISSUER.into(),
            authorize: AUTHORIZE.into(),
            token: TOKEN.into(),
            register: REGISTER.into(),
            revoke: REVOKE.into(),
            resource: RESOURCE.into(),
        }
    }
}

/// A sign-in under way: kept until the browser comes back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingLogin {
    pub state: String,
    pub verifier: String,
    pub redirect_uri: String,
    pub started_at: u64,
}

/// A sign-in is only good for this long after it starts.
pub const LOGIN_WINDOW_SECS: u64 = 15 * 60;

/// What signing in gives: the access token and how to renew it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    /// Unix seconds the access token stops working.
    pub access_until: u64,
    /// Unix seconds the last renewal token was issued (it lasts 7 days).
    pub issued_at: u64,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_until", &self.access_until)
            .field("refresh", &self.refresh.is_some())
            .finish()
    }
}

impl Tokens {
    /// Is the access token still good for a little while?
    pub fn fresh(&self, now: u64) -> bool {
        now + 120 < self.access_until
    }
}

fn random_token(bytes: usize) -> String {
    let mut raw = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    B64URL.encode(raw)
}

/// The PKCE challenge for a verifier (S256).
pub fn challenge(verifier: &str) -> String {
    B64URL.encode(sha256::Hash::hash(verifier.as_bytes()).to_byte_array())
}

/// Start a sign-in: what to remember, and the page to open in the browser.
pub fn begin(endpoints: &Endpoints, client_id: &str, redirect_uri: &str) -> Result<(PendingLogin, String)> {
    let login = PendingLogin {
        state: random_token(24),
        verifier: random_token(48),
        redirect_uri: redirect_uri.to_string(),
        started_at: now(),
    };
    let url = reqwest::Url::parse_with_params(
        &endpoints.authorize,
        [
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("scope", SCOPE),
            ("state", &login.state),
            ("code_challenge", &challenge(&login.verifier)),
            ("code_challenge_method", "S256"),
            ("resource", &endpoints.resource),
        ],
    )
    .map_err(|e| SpendError::Invalid(e.to_string()))?;
    Ok((login, url.into()))
}

/// The code in the address the browser came back to. Checks it answers this
/// sign-in (`state`) and came from Bitrefill's server (`iss`, RFC 9207).
pub fn code_from_callback(endpoints: &Endpoints, login: &PendingLogin, callback: &str) -> Result<String> {
    let query = callback.split_once('?').map(|(_, q)| q).unwrap_or("");
    let query = query.split('#').next().unwrap_or("");
    let params: Vec<(String, String)> = reqwest::Url::parse(&format!("http://x/?{query}"))
        .map(|u| u.query_pairs().into_owned().collect())
        .unwrap_or_default();
    let get = |k: &str| params.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
    if let Some(error) = get("error") {
        return Err(SpendError::Invalid(match error {
            "access_denied" => "Sign-in was cancelled.".to_string(),
            other => format!("Bitrefill didn't complete the sign-in ({other})."),
        }));
    }
    if get("state") != Some(login.state.as_str()) {
        return Err(SpendError::Invalid(
            "That sign-in doesn't match the one this wallet started. Start again from the wallet.".into(),
        ));
    }
    if get("iss").is_some_and(|iss| iss != endpoints.issuer) {
        return Err(SpendError::Invalid("That sign-in didn't come from Bitrefill.".into()));
    }
    if now().saturating_sub(login.started_at) > LOGIN_WINDOW_SECS {
        return Err(SpendError::Invalid("That sign-in took too long. Start again from the wallet.".into()));
    }
    get("code")
        .filter(|c| !c.is_empty())
        .map(String::from)
        .ok_or_else(|| SpendError::Invalid("Bitrefill didn't complete the sign-in.".into()))
}

/// Register this install as an app that can ask users to sign in. Returns
/// its client id (not a secret).
pub async fn register(http: &reqwest::Client, endpoints: &Endpoints) -> Result<String> {
    let response = http
        .post(&endpoints.register)
        .json(&json!({
            "client_name": "Sessions Wallet",
            "redirect_uris": [LOOPBACK, APP_LINK],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "scope": SCOPE,
        }))
        .send()
        .await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    match body.get("client_id").and_then(Value::as_str) {
        Some(id) if status.is_success() => Ok(id.to_string()),
        _ => Err(oauth_error(status.as_u16(), &body)),
    }
}

fn oauth_error(status: u16, body: &Value) -> SpendError {
    if status == 429 {
        return SpendError::RateLimited;
    }
    let code = body.get("error").and_then(Value::as_str).unwrap_or_default().to_string();
    // The renewal token is used up, revoked or too old: sign in again.
    if code == "invalid_grant" {
        return SpendError::SignedOut;
    }
    let message = body
        .get("error_description")
        .and_then(Value::as_str)
        .map(|d| d.chars().take(200).collect::<String>())
        .unwrap_or_else(|| format!("sign-in failed ({status})"));
    SpendError::Server { code, message }
}

async fn token_request(http: &reqwest::Client, endpoints: &Endpoints, form: &[(&str, &str)]) -> Result<Tokens> {
    let response = http.post(&endpoints.token).form(form).send().await?;
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    let access = body.get("access_token").and_then(Value::as_str);
    match access {
        Some(access) if status.is_success() => {
            let now = now();
            Ok(Tokens {
                access: access.to_string(),
                refresh: body.get("refresh_token").and_then(Value::as_str).map(String::from),
                access_until: now + body.get("expires_in").and_then(Value::as_u64).unwrap_or(3600),
                issued_at: now,
            })
        }
        _ => Err(oauth_error(status.as_u16(), &body)),
    }
}

/// Trade the code the browser came back with for tokens.
pub async fn exchange(http: &reqwest::Client, endpoints: &Endpoints, client_id: &str, login: &PendingLogin, code: &str) -> Result<Tokens> {
    token_request(
        http,
        endpoints,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &login.redirect_uri),
            ("client_id", client_id),
            ("code_verifier", &login.verifier),
            ("resource", &endpoints.resource),
        ],
    )
    .await
}

/// Renew the access token. The renewal token is spent by this call, whatever
/// comes back: save the result before doing anything else.
pub async fn renew(http: &reqwest::Client, endpoints: &Endpoints, client_id: &str, refresh: &str) -> Result<Tokens> {
    let mut tokens = token_request(
        http,
        endpoints,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", client_id),
            ("scope", SCOPE),
            ("resource", &endpoints.resource),
        ],
    )
    .await?;
    // A server that doesn't rotate keeps the old one valid.
    if tokens.refresh.is_none() {
        tokens.refresh = Some(refresh.to_string());
    }
    Ok(tokens)
}

/// Sign out on Bitrefill's side too (best effort).
pub async fn revoke(http: &reqwest::Client, endpoints: &Endpoints, client_id: &str, tokens: &Tokens) {
    let token = tokens.refresh.as_deref().unwrap_or(&tokens.access);
    let _ = http
        .post(&endpoints.revoke)
        .form(&[("token", token), ("client_id", client_id)])
        .send()
        .await;
}

/// On a computer: wait for the browser to come back to `listener` and
/// return the address it asked for (path and query). The browser is shown a
/// short page telling the user to go back to the wallet.
pub async fn wait_for_browser(listener: tokio::net::TcpListener) -> Result<String> {
    let gave_up = || SpendError::Invalid("That sign-in took too long. Start again from the wallet.".into());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(LOGIN_WINDOW_SECS);
    loop {
        let (mut socket, _) = tokio::time::timeout_at(deadline, listener.accept())
            .await
            .map_err(|_| gave_up())?
            .map_err(|e| SpendError::Offline(e.to_string()))?;
        // The request line is all we need; browsers send it in the first packet.
        let mut buf = vec![0u8; 8192];
        let n = match tokio::time::timeout(std::time::Duration::from_secs(5), socket.read(&mut buf)).await {
            Ok(Ok(n)) => n,
            _ => continue,
        };
        let request = String::from_utf8_lossy(&buf[..n]);
        let target = request
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("GET "))
            .and_then(|l| l.split(' ').next())
            .unwrap_or("");
        let ours = target.starts_with("/callback?");
        let (status, body) = if ours {
            ("200 OK", PAGE_DONE)
        } else {
            // A favicon request or a port scan: not the sign-in.
            ("404 Not Found", "")
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
        if ours {
            return Ok(target.to_string());
        }
    }
}

const PAGE_DONE: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Sessions Wallet</title><body style=\"font:17px system-ui,sans-serif;background:#0d101c;color:#fff;display:grid;place-items:center;height:100vh;margin:0;text-align:center\"><div><h1 style=\"font-size:22px\">Back to Sessions Wallet</h1><p style=\"color:#b8bdcc\">You can close this tab.</p></div>";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_matches_the_rfc_example() {
        // RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_sign_in_page_address_carries_everything_bitrefill_needs() {
        let (login, url) = begin(&Endpoints::default(), "client-1", "http://127.0.0.1:53124/callback").unwrap();
        assert!(url.starts_with("https://api.bitrefill.com/oauth/mcp/authorize?response_type=code&client_id=client-1&"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A53124%2Fcallback"));
        assert!(url.contains(&format!("state={}", login.state)));
        assert!(url.contains(&format!("code_challenge={}", challenge(&login.verifier))));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("resource=https%3A%2F%2Fapi.bitrefill.com%2Fmcp"));
        assert!(url.contains("scope=mcp"));
        // The verifier itself never leaves the device before the exchange.
        assert!(!url.contains(&login.verifier));
        assert!(login.verifier.len() >= 43 && login.state.len() >= 32);
        let (other, _) = begin(&Endpoints::default(), "client-1", LOOPBACK).unwrap();
        assert_ne!(other.state, login.state);
        assert_ne!(other.verifier, login.verifier);
    }

    fn login() -> PendingLogin {
        PendingLogin {
            state: "st4te".into(),
            verifier: "v".into(),
            redirect_uri: APP_LINK.into(),
            started_at: now(),
        }
    }

    #[test]
    fn the_callback_is_checked_before_its_code_is_used() {
        let e = Endpoints::default();
        let l = login();
        let ok = "sessionswallet://bitrefill/callback?code=abc%2B1&state=st4te&iss=https%3A%2F%2Fapi.bitrefill.com%2Foauth%2Fmcp";
        assert_eq!(code_from_callback(&e, &l, ok).unwrap(), "abc+1");
        assert_eq!(code_from_callback(&e, &l, "/callback?state=st4te&code=xyz").unwrap(), "xyz");
        // Someone else's sign-in, another server, a refusal, nothing at all.
        for bad in [
            "/callback?code=abc&state=other",
            "/callback?code=abc",
            "/callback?code=abc&state=st4te&iss=https%3A%2F%2Fevil.example",
            "/callback?error=access_denied&state=st4te",
            "/callback?state=st4te",
            "/callback?state=st4te&code=",
            "sessionswallet://bitrefill/callback",
        ] {
            assert!(code_from_callback(&e, &l, bad).is_err(), "{bad}");
        }
        assert!(code_from_callback(&e, &l, "/callback?error=access_denied&state=st4te")
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
        let old = PendingLogin { started_at: now() - LOGIN_WINDOW_SECS - 5, ..login() };
        assert!(code_from_callback(&e, &old, ok).is_err());
    }

    #[test]
    fn tokens_know_when_they_run_out_and_never_print() {
        let t = Tokens { access: "secret-a".into(), refresh: Some("secret-r".into()), access_until: 10_000, issued_at: 0 };
        assert!(t.fresh(9_000));
        assert!(!t.fresh(9_900));
        assert!(!t.fresh(10_001));
        let shown = format!("{t:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    /// A stand-in for Bitrefill's sign-in server: one canned answer per request.
    async fn serve(answers: Vec<(u16, &'static str)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in answers {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 16384];
                let mut got = Vec::new();
                loop {
                    let n = s.read(&mut buf).await.unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                            .unwrap_or(0);
                        if rest.len() >= len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&got).to_string());
                let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                s.write_all(reply.as_bytes()).await.unwrap();
                let _ = s.shutdown().await;
            }
            seen
        });
        (base, task)
    }

    fn endpoints(base: &str) -> Endpoints {
        Endpoints {
            issuer: ISSUER.into(),
            authorize: format!("{base}/authorize"),
            token: format!("{base}/token"),
            register: format!("{base}/register"),
            revoke: format!("{base}/revoke"),
            resource: RESOURCE.into(),
        }
    }

    #[tokio::test]
    async fn registering_signing_in_and_renewing() {
        let (base, server) = serve(vec![
            (201, r#"{"client_id":"c-1","token_endpoint_auth_method":"none"}"#),
            (200, r#"{"access_token":"a-1","refresh_token":"r-1","token_type":"bearer","expires_in":21600,"scope":"mcp"}"#),
            (200, r#"{"access_token":"a-2","refresh_token":"r-2","token_type":"bearer","expires_in":21600}"#),
            (400, r#"{"error":"invalid_grant","error_description":"Refresh token already used"}"#),
            (429, r#"{"status":"rate_limit_reached"}"#),
        ])
        .await;
        let e = endpoints(&base);
        let http = reqwest::Client::new();

        let client = register(&http, &e).await.unwrap();
        assert_eq!(client, "c-1");

        let l = login();
        let t = exchange(&http, &e, &client, &l, "the-code").await.unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_deref()), ("a-1", Some("r-1")));
        assert!(t.fresh(now()) && t.access_until >= now() + 21_000);

        let t2 = renew(&http, &e, &client, "r-1").await.unwrap();
        assert_eq!((t2.access.as_str(), t2.refresh.as_deref()), ("a-2", Some("r-2")));

        // A spent renewal token means signing in again, not a retry.
        assert!(matches!(renew(&http, &e, &client, "r-1").await, Err(SpendError::SignedOut)));
        assert!(matches!(renew(&http, &e, &client, "r-2").await, Err(SpendError::RateLimited)));

        let seen = server.await.unwrap();
        assert!(seen[0].contains("\"redirect_uris\":[\"http://127.0.0.1/callback\",\"sessionswallet://bitrefill/callback\"]"));
        assert!(seen[0].contains("\"token_endpoint_auth_method\":\"none\""));
        let form = seen[1].split("\r\n\r\n").nth(1).unwrap();
        assert!(form.contains("grant_type=authorization_code") && form.contains("code=the-code"));
        assert!(form.contains("code_verifier=v") && form.contains("client_id=c-1"));
        assert!(form.contains("redirect_uri=sessionswallet%3A%2F%2Fbitrefill%2Fcallback"));
        assert!(form.contains("resource=https%3A%2F%2Fapi.bitrefill.com%2Fmcp"));
        let form = seen[2].split("\r\n\r\n").nth(1).unwrap();
        assert!(form.contains("grant_type=refresh_token") && form.contains("refresh_token=r-1"));
    }

    #[tokio::test]
    async fn the_browser_coming_back_is_caught_on_this_machine() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let waiting = tokio::spawn(wait_for_browser(listener));
        // A stray request first (browsers ask for a favicon), then the real one.
        let http = reqwest::Client::new();
        let stray = http.get(format!("http://{addr}/favicon.ico")).send().await.unwrap();
        assert_eq!(stray.status(), 404);
        let page = http.get(format!("http://{addr}/callback?code=abc&state=st4te")).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.text().await.unwrap().contains("Back to Sessions Wallet"));
        let target = waiting.await.unwrap().unwrap();
        assert_eq!(code_from_callback(&Endpoints::default(), &login(), &target).unwrap(), "abc");
    }
}

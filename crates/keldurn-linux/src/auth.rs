//! The native PKCE/cookie admission contract described in docs/KELDURN-AUTH.md.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use reqwest::header::{ACCEPT, COOKIE, SET_COOKIE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::session::{Session, Token, ACCOUNT_ORIGIN};

#[derive(Debug)]
pub struct InvalidSession;
impl fmt::Display for InvalidSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keldurn rejected the saved sign-in")
    }
}
impl std::error::Error for InvalidSession {}

pub trait Browser: Send + Sync {
    fn open(&self, url: Url) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>;
}

pub struct DesktopBrowser;
impl Browser for DesktopBrowser {
    fn open(&self, url: Url) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let status = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::process::Command::new("xdg-open")
                    .arg(url.as_str())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .status(),
            )
            .await
            .context("opening browser timed out")?
            .context("opening your browser")?;
            if !status.success() {
                bail!("your browser could not be opened");
            }
            Ok(())
        })
    }
}

/// No Debug: this response contains temporary game credentials.
#[derive(Deserialize)]
pub struct Admission {
    pub user: String,
    #[serde(rename = "pass")]
    pub password: String,
    pub realm: String,
    pub faction_admission_mask: serde_json::Value,
    pub recommended_faction: serde_json::Value,
    pub account_faction: serde_json::Value,
    pub quest_history: serde_json::Value,
    #[serde(flatten)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

impl Admission {
    fn validate(self) -> Result<Self> {
        if [&self.user, &self.password, &self.realm]
            .iter()
            .any(|s| s.is_empty() || s.contains('\0'))
        {
            bail!("Keldurn returned unusable game admission");
        }
        Ok(self)
    }
}

#[derive(Clone)]
pub struct AuthClient {
    origin: Url,
    http: reqwest::Client,
    session: Session,
    callback_timeout: Duration,
}

impl AuthClient {
    pub fn production(session: Session) -> Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            origin: Url::parse(ACCOUNT_ORIGIN)?,
            http,
            session,
            callback_timeout: Duration::from_secs(600),
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(session: Session, origin: Url, http: reqwest::Client) -> Self {
        Self {
            session,
            origin,
            http,
            callback_timeout: Duration::from_secs(3),
        }
    }

    pub async fn admission(&self, browser: &dyn Browser) -> Result<Admission> {
        let mut logged_in = false;
        if self.session.token().await.is_none() {
            self.login(browser).await?;
            logged_in = true;
        }
        match self.validate_and_admit().await {
            Ok(admission) => Ok(admission),
            Err(error) if error.is::<InvalidSession>() && !logged_in => {
                self.login(browser).await?;
                self.validate_and_admit().await
            }
            Err(error) => Err(error),
        }
    }

    async fn validate_and_admit(&self) -> Result<Admission> {
        let me = self
            .request(reqwest::Method::GET, "/api/me", 200, 16 * 1024)
            .await?;
        if !serde_json::from_slice::<serde_json::Value>(&me).is_ok_and(|v| v.is_object()) {
            bail!("Keldurn returned an invalid account response");
        }
        let bytes = self
            .request(reqwest::Method::GET, "/api/play", 200, 64 * 1024)
            .await?;
        // Do not attach serde's value-containing diagnostics to credential responses.
        let admission: Admission = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Keldurn returned invalid game admission"))?;
        admission.validate()
    }

    pub async fn validate_session(&self) -> Result<()> {
        self.request(reqwest::Method::GET, "/api/me", 200, 16 * 1024)
            .await
            .map(|_| ())
    }

    pub async fn logout(&self) -> Result<()> {
        let outcome = if self.session.token().await.is_some() {
            self.request(reqwest::Method::POST, "/api/native/logout", 204, 0)
                .await
                .map(|_| ())
        } else {
            Ok(())
        };
        self.session.clear_explicit().await?;
        outcome
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        expected: u16,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let token = self.session.token().await.ok_or(InvalidSession)?;
        let mut response = self
            .http
            .request(method, self.origin.join(path)?)
            .header(COOKIE, token.cookie_header())
            .header(ACCEPT, "application/json")
            .header("User-Agent", "Keldurn-Native/0.1")
            .header("X-Requested-With", "keldurn")
            .send()
            .await
            .context("Keldurn connection failed; saved sign-in was retained")?;
        let status = response.status().as_u16();
        let cookies = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_owned))
            .collect::<Vec<_>>();
        let alive = self.session.process_response(status, &cookies, true).await;
        if !alive && !(status == 204 && expected == 204) {
            return Err(InvalidSession.into());
        }
        if status != expected {
            bail!("Keldurn request {path} failed (HTTP {status})");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.context("reading Keldurn response")? {
            if chunk.len() > limit.saturating_sub(bytes.len()) {
                bail!("Keldurn response for {path} is too large");
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn login(&self, browser: &dyn Browser) -> Result<()> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .context("opening sign-in callback")?;
        let redirect = format!(
            "http://127.0.0.1:{}/callback",
            listener.local_addr()?.port()
        );
        let verifier = random_token();
        let state = random_token();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut authorize = self.origin.join("/native/authorize")?;
        authorize.query_pairs_mut().extend_pairs([
            ("client_id", "keldurn-desktop"),
            ("redirect_uri", redirect.as_str()),
            ("response_type", "code"),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", state.as_str()),
        ]);
        eprintln!("Complete sign-in in your browser. Waiting for Keldurn…");
        browser.open(authorize).await?;
        let origin = self.origin.origin().ascii_serialization();
        let code = tokio::time::timeout(self.callback_timeout, callback(listener, &state, &origin))
            .await
            .context("sign-in timed out")??;
        let response = self
            .http
            .post(self.origin.join("/api/native/token")?)
            .header("User-Agent", "Keldurn-Desktop/0.1")
            .header(ACCEPT, "application/json")
            .header("X-Requested-With", "keldurn")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", "keldurn-desktop"),
                ("redirect_uri", redirect.as_str()),
                ("code", code.expose()),
                ("code_verifier", verifier.as_str()),
            ])
            .send()
            .await
            .context("Keldurn did not answer while completing sign-in")?;
        if response.status().as_u16() != 200 {
            bail!(
                "Keldurn rejected sign-in (HTTP {})",
                response.status().as_u16()
            );
        }
        #[derive(Deserialize)]
        struct Reply {
            token_type: String,
            session_token: String,
        }
        let bytes = bounded_body(response, 16 * 1024).await?;
        let reply: Reply = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid sign-in response"))?;
        if reply.token_type != "KeldurnSession" {
            bail!("unexpected native session type");
        }
        self.session
            .replace(Some(Token::parse(&reply.session_token)?))
            .await;
        Ok(())
    }
}

async fn bounded_body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context("reading sign-in response")? {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            bail!("sign-in response is too large");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn callback_code(
    request: &str,
    expected_state: &str,
    expected_origin: &str,
) -> Result<Option<Token>> {
    let line = request.lines().next().context("invalid callback request")?;
    let mut parts = line.split_whitespace();
    if parts.next() != Some("GET") {
        bail!("invalid callback method");
    }
    let target = parts.next().context("invalid callback target")?;
    if !target.starts_with("/callback?") {
        return Ok(None);
    }
    let url = Url::parse(&format!("http://127.0.0.1{target}"))?;
    let mut values = BTreeMap::new();
    for (key, value) in url.query_pairs() {
        if values
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            bail!("duplicate callback parameter");
        }
    }
    if values.get("state").map(String::as_str) != Some(expected_state) {
        bail!("sign-in callback state mismatch");
    }
    if values.get("iss").map(String::as_str) != Some(expected_origin) {
        bail!("sign-in callback issuer mismatch");
    }
    if values.contains_key("error") {
        bail!("sign-in was canceled or refused");
    }
    Token::parse(values.get("code").context("sign-in callback has no code")?).map(Some)
}

async fn callback(listener: TcpListener, state: &str, origin: &str) -> Result<Token> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let parsed = tokio::time::timeout(
            Duration::from_secs(5),
            read_callback(&mut stream, state, origin),
        )
        .await;
        match parsed {
            Ok(Ok(Some(code))) => {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 49\r\nConnection: close\r\n\r\nSigned in. You can return to the Keldurn window.\n").await;
                return Ok(code);
            }
            Ok(Err(error)) => {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                return Err(error);
            }
            _ => {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        }
    }
}

async fn read_callback(stream: &mut TcpStream, state: &str, origin: &str) -> Result<Option<Token>> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 1024];
    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            bail!("incomplete callback request");
        }
        if bytes.len() + n > 8192 {
            bail!("callback request is too large");
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
    callback_code(
        std::str::from_utf8(&bytes).context("invalid callback encoding")?,
        state,
        origin,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_validates_state_issuer_code_and_duplicates() {
        let code = "A".repeat(43);
        let good = format!(
            "GET /callback?state=s&iss=https%3A%2F%2Fplay.keldurn.com&code={code} HTTP/1.1\r\n\r\n"
        );
        assert!(callback_code(&good, "s", ACCOUNT_ORIGIN).unwrap().is_some());
        assert!(callback_code(&good, "wrong", ACCOUNT_ORIGIN).is_err());
        assert!(callback_code(&good, "s", "https://wrong.invalid").is_err());
        assert!(callback_code(
            &good.replace("state=s", "state=s&state=s"),
            "s",
            ACCOUNT_ORIGIN
        )
        .is_err());
        assert!(callback_code(&good.replace(&code, "bad"), "s", ACCOUNT_ORIGIN).is_err());
    }
}

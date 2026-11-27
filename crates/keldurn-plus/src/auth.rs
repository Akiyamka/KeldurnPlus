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
use reqwest::header::{ACCEPT, CONTENT_TYPE, COOKIE, SET_COOKIE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use crate::session::{Session, Token, ACCOUNT_ORIGIN, USER_AGENT};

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
impl DesktopBrowser {
    /// The platform's opener, never a shell: `xdg-open`, or on Windows `rundll32.exe` by its full
    /// path (no search of the working directory or the PATH), as benilla-app's `open_in_browser`.
    fn opener() -> tokio::process::Command {
        #[cfg(windows)]
        {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
            let mut command = tokio::process::Command::new(
                std::path::Path::new(&root)
                    .join("System32")
                    .join("rundll32.exe"),
            );
            command.arg("url.dll,FileProtocolHandler");
            command
        }
        #[cfg(not(windows))]
        {
            tokio::process::Command::new("xdg-open")
        }
    }
}
impl Browser for DesktopBrowser {
    fn open(&self, url: Url) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            // The address carries only the PKCE challenge and state, never the verifier or a
            // session, so it may be shown for a manual copy when no browser appears.
            eprintln!("If no browser opens, visit: {url}");
            let status = tokio::time::timeout(
                Duration::from_secs(15),
                Self::opener()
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
            .header("User-Agent", USER_AGENT)
            .header("X-Requested-With", "keldurn")
            .send()
            .await
            .context("Keldurn connection failed; saved sign-in was retained")?;
        let status = response.status().as_u16();
        // A 403 with a plain-text body is Keldurn turning this client away with a reason (as it
        // did the older user agent), not an expired session: show the reason, keep the session.
        let plain_text = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/plain"));
        if status == 403 && plain_text {
            let text = bounded_body(response, 4 * 1024).await.unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            bail!("Keldurn refused this client (HTTP 403): {text}");
        }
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
            .header("User-Agent", USER_AGENT)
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
    use crate::session::tests::{token, MemoryStore};
    use crate::test_support::{read_request, reply, reply_typed, Request, Tls};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };

    struct Fixture {
        origin: Url,
        client: reqwest::Client,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    async fn fixture(
        handler: impl Fn(Request) -> (u16, Vec<String>, Vec<u8>) + Send + Sync + 'static,
    ) -> Fixture {
        let tls = Tls::new();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = Url::parse(&format!(
            "https://localhost:{}",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let handler = Arc::new(handler);
        let acceptor = tls.acceptor;
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let acceptor = acceptor.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut stream = acceptor.accept(stream).await.unwrap();
                    let request = read_request(&mut stream).await;
                    let (status, cookies, body) = handler(request);
                    reply(&mut stream, status, &cookies, &body).await;
                });
            }
        });
        Fixture {
            origin,
            client: tls.http,
            task,
        }
    }
    fn admission_body() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"user":"fixture-user","pass":"fixture-password","realm":"Keldurn","faction_admission_mask":3,"recommended_faction":"alliance","account_faction":null,"quest_history":[],"keldurn_dungeons_client_enable":"1"})).unwrap()
    }
    struct NoBrowser;
    impl Browser for NoBrowser {
        fn open(&self, _: Url) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
            panic!("fixture must not open browser");
        }
    }
    struct CallbackBrowser {
        http: reqwest::Client,
        origin: Url,
        calls: Arc<AtomicUsize>,
        authorize: Arc<Mutex<Option<Url>>>,
    }
    impl Browser for CallbackBrowser {
        fn open(&self, url: Url) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let query = url.query_pairs().collect::<BTreeMap<_, _>>();
                assert_eq!(query["client_id"], "keldurn-desktop");
                assert_eq!(query["response_type"], "code");
                assert_eq!(query["code_challenge_method"], "S256");
                assert_eq!(query["state"].len(), 43);
                assert_eq!(query["code_challenge"].len(), 43);
                let mut callback = Url::parse(&query["redirect_uri"]).unwrap();
                callback.query_pairs_mut().extend_pairs([
                    ("state", query["state"].as_ref()),
                    ("iss", self.origin.origin().ascii_serialization().as_str()),
                    ("code", token('C').expose()),
                ]);
                *self.authorize.lock().unwrap() = Some(url);
                let client = self.http.clone();
                tokio::spawn(async move {
                    let response = client.get(callback).send().await.unwrap();
                    assert_eq!(response.status(), 200);
                });
                Ok(())
            })
        }
    }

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

    #[tokio::test]
    async fn saved_session_is_reused_and_rotated_before_game_admission() {
        let server = fixture(|request| {
            assert_eq!(request.method, "GET");
            assert_eq!(request.header("User-Agent"), Some(USER_AGENT));
            assert_eq!(request.header("X-Requested-With"), Some("keldurn"));
            match request.target.as_str() {
                "/api/me" => {
                    assert_eq!(request.header("Cookie"), Some(token('A').cookie().as_str()));
                    (
                        200,
                        vec![format!("wr_session={}; HttpOnly", token('B').expose())],
                        b"{}".to_vec(),
                    )
                }
                "/api/play" => {
                    assert_eq!(request.header("Cookie"), Some(token('B').cookie().as_str()));
                    (
                        200,
                        vec![format!("wr_session={}", token('C').expose())],
                        admission_body(),
                    )
                }
                _ => panic!("unexpected request"),
            }
        })
        .await;
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        let client = AuthClient::fixture(
            session.clone(),
            server.origin.clone(),
            server.client.clone(),
        );
        let admission = client.admission(&NoBrowser).await.unwrap();
        assert_eq!(admission.user, "fixture-user");
        assert!(admission
            .metadata
            .contains_key("keldurn_dungeons_client_enable"));
        assert!(store.token.lock().unwrap().as_ref() == Some(&token('C')));
    }

    async fn assert_http_admission_finder_mode(flag: &'static str, extended: bool) {
        let mut body: serde_json::Value = serde_json::from_slice(&admission_body()).unwrap();
        body["keldurn_dungeons_client_enable"] = serde_json::json!(flag);
        let play_body = serde_json::to_vec(&body).unwrap();
        let play_calls = Arc::new(AtomicUsize::new(0));
        let observed_play_calls = play_calls.clone();
        let server = fixture(move |request| {
            assert_eq!(request.method, "GET");
            assert!(request.body.is_empty());
            assert_eq!(request.header("User-Agent"), Some(USER_AGENT));
            assert_eq!(request.header("X-Requested-With"), Some("keldurn"));
            assert_eq!(request.header("Cookie"), Some(token('A').cookie().as_str()));
            match request.target.as_str() {
                "/api/me" => (200, vec![], b"{}".to_vec()),
                "/api/play" => {
                    observed_play_calls.fetch_add(1, Ordering::SeqCst);
                    (200, vec![], play_body.clone())
                }
                _ => panic!("unexpected fixture request"),
            }
        })
        .await;
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        let admission = AuthClient::fixture(session, server.origin.clone(), server.client.clone())
            .admission(&NoBrowser)
            .await
            .unwrap();

        assert_eq!(play_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            admission
                .metadata
                .get("keldurn_dungeons_client_enable")
                .and_then(serde_json::Value::as_str),
            Some(flag)
        );
        assert_eq!(crate::finder::enabled(&admission.metadata), extended);
        assert_eq!(*store.writes.lock().unwrap(), 0);
        assert!(store.token.lock().unwrap().as_ref() == Some(&token('A')));
    }

    #[tokio::test]
    async fn http_admission_string_zero_selects_legacy_finder_mode() {
        assert_http_admission_finder_mode("0", false).await;
    }

    #[tokio::test]
    async fn http_admission_string_one_selects_extended_finder_mode() {
        assert_http_admission_finder_mode("1", true).await;
    }

    #[tokio::test]
    async fn first_login_pkce_callback_and_token_form_match_native_contract() {
        let authorized = Arc::new(Mutex::new(None::<Url>));
        let observed = authorized.clone();
        let server=fixture(move|request| match request.target.as_str() {
            "/api/native/token"=>{
                assert_eq!(request.method,"POST");assert_eq!(request.header("User-Agent"),Some(USER_AGENT));assert_eq!(request.header("Content-Type"),Some("application/x-www-form-urlencoded"));assert!(request.header("Cookie").is_none());
                let form=url::form_urlencoded::parse(&request.body).collect::<BTreeMap<_,_>>();
                let authorize=observed.lock().unwrap().clone().unwrap();let query=authorize.query_pairs().collect::<BTreeMap<_,_>>();
                assert_eq!(form.len(),5);assert_eq!(form["grant_type"],"authorization_code");assert_eq!(form["client_id"],"keldurn-desktop");assert_eq!(form["redirect_uri"],query["redirect_uri"]);assert_eq!(form["code"],token('C').expose());assert_eq!(form["code_verifier"].len(),43);
                assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())),query["code_challenge"]);
                (200,vec![],serde_json::to_vec(&serde_json::json!({"token_type":"KeldurnSession","session_token":token('A').expose()})).unwrap())
            },
            "/api/me"=>(200,vec![],b"{}".to_vec()),"/api/play"=>(200,vec![],admission_body()),_=>panic!("unexpected request")
        }).await;
        let store = Arc::new(MemoryStore::default());
        let session = Session::load(store.clone()).await;
        let browser = CallbackBrowser {
            http: server.client.clone(),
            origin: server.origin.clone(),
            calls: Arc::new(AtomicUsize::new(0)),
            authorize: authorized,
        };
        AuthClient::fixture(session, server.origin.clone(), server.client.clone())
            .admission(&browser)
            .await
            .unwrap();
        assert_eq!(browser.calls.load(Ordering::SeqCst), 1);
        assert!(store.token.lock().unwrap().as_ref() == Some(&token('A')));
    }

    #[tokio::test]
    async fn network_or_temporary_failure_does_not_clear_session_or_open_browser() {
        let server = fixture(|_| (503, vec![], b"unavailable".to_vec())).await;
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        let client = AuthClient::fixture(
            session.clone(),
            server.origin.clone(),
            server.client.clone(),
        );
        let error = client.admission(&NoBrowser).await.err().unwrap();
        assert!(!error.is::<InvalidSession>());
        assert!(session.token().await == Some(token('A')));
        let dead = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let address = dead.local_addr().unwrap();
        drop(dead);
        let client = AuthClient::fixture(
            session.clone(),
            Url::parse(&format!("https://localhost:{}", address.port())).unwrap(),
            server.client.clone(),
        );
        assert!(client.admission(&NoBrowser).await.is_err());
        assert!(store.token.lock().unwrap().as_ref() == Some(&token('A')));
        assert_eq!(*store.writes.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn logout_uses_post_204_and_clears_only_own_session() {
        let server = fixture(|request| {
            assert_eq!(request.target, "/api/native/logout");
            assert_eq!(request.method, "POST");
            (204, vec!["wr_session=; Max-Age=0".into()], vec![])
        })
        .await;
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        AuthClient::fixture(
            session.clone(),
            server.origin.clone(),
            server.client.clone(),
        )
        .logout()
        .await
        .unwrap();
        assert!(session.token().await.is_none());
        assert!(store.token.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn malformed_admission_is_not_logged_or_treated_as_expired_session() {
        let server = fixture(|request| {
            if request.target == "/api/me" {
                (200, vec![], b"{}".to_vec())
            } else {
                (
                    200,
                    vec![],
                    br#"{"pass":"fixture-secret-not-for-logs"}"#.to_vec(),
                )
            }
        })
        .await;
        let session = Session::load(Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        }))
        .await;
        let error = AuthClient::fixture(
            session.clone(),
            server.origin.clone(),
            server.client.clone(),
        )
        .admission(&NoBrowser)
        .await
        .err()
        .unwrap();
        assert!(!format!("{error:#}").contains("fixture-secret-not-for-logs"));
        assert!(session.token().await == Some(token('A')));
    }

    #[tokio::test]
    async fn expired_saved_session_opens_browser_once_then_retries_admission() {
        for invalid_status in [401, 403] {
            let me_calls = Arc::new(AtomicUsize::new(0));
            let count = me_calls.clone();
            let server = fixture(move |request| match request.target.as_str() {
                "/api/me" => {
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        (
                            invalid_status,
                            vec![format!("wr_session={}", token('B').expose())],
                            vec![],
                        )
                    } else {
                        assert_eq!(request.header("Cookie"), Some(token('D').cookie().as_str()));
                        (200, vec![], b"{}".to_vec())
                    }
                }
                "/api/native/token" => (
                    200,
                    vec![],
                    serde_json::to_vec(&serde_json::json!({
                        "token_type": "KeldurnSession", "session_token": token('D').expose()
                    }))
                    .unwrap(),
                ),
                "/api/play" => (200, vec![], admission_body()),
                _ => panic!("unexpected fixture request"),
            })
            .await;
            let store = Arc::new(MemoryStore {
                token: Mutex::new(Some(token('A'))),
                ..Default::default()
            });
            let session = Session::load(store.clone()).await;
            let browser = CallbackBrowser {
                http: server.client.clone(),
                origin: server.origin.clone(),
                calls: Arc::new(AtomicUsize::new(0)),
                authorize: Arc::new(Mutex::new(None)),
            };
            AuthClient::fixture(session, server.origin.clone(), server.client.clone())
                .admission(&browser)
                .await
                .unwrap();
            assert_eq!(browser.calls.load(Ordering::SeqCst), 1);
            assert_eq!(me_calls.load(Ordering::SeqCst), 2);
            assert!(store.token.lock().unwrap().as_ref() == Some(&token('D')));
        }
    }

    #[tokio::test]
    async fn plain_text_403_shows_the_reason_and_keeps_the_session() {
        let tls = Tls::new();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = Url::parse(&format!(
            "https://localhost:{}",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let acceptor = tls.acceptor;
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = acceptor.accept(stream).await.unwrap();
                let request = read_request(&mut stream).await;
                match request.target.as_str() {
                    "/api/me" => reply(&mut stream, 200, &[], b"{}").await,
                    "/api/play" => {
                        reply_typed(
                            &mut stream,
                            403,
                            &[],
                            Some("text/plain; charset=utf-8"),
                            b"This client can no longer\n\nenter Keldurn.",
                        )
                        .await
                    }
                    _ => panic!("unexpected fixture request"),
                }
            }
        });
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        let error = AuthClient::fixture(session.clone(), origin, tls.http)
            .admission(&NoBrowser)
            .await
            .err()
            .unwrap();
        task.abort();
        assert!(!error.is::<InvalidSession>());
        assert_eq!(
            error.to_string(),
            "Keldurn refused this client (HTTP 403): This client can no longer enter Keldurn."
        );
        assert!(session.token().await == Some(token('A')));
        assert_eq!(*store.writes.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn rejected_fresh_login_does_not_reopen_browser_in_a_loop() {
        let server = fixture(|request| match request.target.as_str() {
            "/api/native/token" => (
                200,
                vec![],
                serde_json::to_vec(&serde_json::json!({
                    "token_type": "KeldurnSession", "session_token": token('D').expose()
                }))
                .unwrap(),
            ),
            "/api/me" => (401, vec![], vec![]),
            _ => panic!("unexpected fixture request"),
        })
        .await;
        let store = Arc::new(MemoryStore::default());
        let session = Session::load(store.clone()).await;
        let browser = CallbackBrowser {
            http: server.client.clone(),
            origin: server.origin.clone(),
            calls: Arc::new(AtomicUsize::new(0)),
            authorize: Arc::new(Mutex::new(None)),
        };
        let error = AuthClient::fixture(session, server.origin.clone(), server.client.clone())
            .admission(&browser)
            .await
            .err()
            .unwrap();
        assert!(error.is::<InvalidSession>());
        assert_eq!(browser.calls.load(Ordering::SeqCst), 1);
        assert!(store.token.lock().unwrap().is_none());
    }
}

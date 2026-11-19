//! Account session state. Tokens deliberately have no Debug/Display implementation.

use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use tokio::sync::Mutex;

pub const ACCOUNT_ORIGIN: &str = "https://play.keldurn.com";

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 43
            || !value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            bail!("invalid native session format");
        }
        Ok(Self(value.to_owned()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
    pub(crate) fn cookie(&self) -> String {
        format!("wr_session={}", self.0)
    }
    pub(crate) fn cookie_header(&self) -> reqwest::header::HeaderValue {
        let mut value = reqwest::header::HeaderValue::from_str(&self.cookie())
            .expect("validated cookie alphabet");
        value.set_sensitive(true);
        value
    }
}

/// A backend is injected so fixture tests never contact a real keyring.
pub trait SessionStore: Send + Sync {
    fn load(&self) -> Result<Option<Token>>;
    fn save(&self, token: &Token) -> Result<()>;
    fn clear(&self) -> Result<()>;
}

/// Uses only this application's record. No secret is supplied in process arguments.
pub struct SecretToolStore;

impl SecretToolStore {
    fn command(verb: &str) -> Command {
        let mut command = Command::new("secret-tool");
        command.arg(verb);
        if verb == "store" {
            command.args(["--label", "Keldurn Linux session"]);
        }
        command.args(["application", "keldurn-linux", "origin", ACCOUNT_ORIGIN]);
        command
    }

    fn wait(mut child: Child) -> Result<Output> {
        let deadline = Instant::now() + Duration::from_secs(60);
        while child
            .try_wait()
            .context("waiting for session keyring")?
            .is_none()
        {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("session keyring did not answer");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        child
            .wait_with_output()
            .context("reading session keyring reply")
    }
}

impl SessionStore for SecretToolStore {
    fn load(&self) -> Result<Option<Token>> {
        let output = Self::wait(
            Self::command("lookup")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .context("opening the session keyring")?,
        )?;
        if output.status.success() {
            return Token::parse(
                String::from_utf8(output.stdout)
                    .context("invalid keyring response")?
                    .trim(),
            )
            .map(Some);
        }
        // libsecret reports no match as exit 1 with no diagnostic. Cancellation/error
        // must disable persistence for this run instead of repeatedly prompting.
        if output.status.code() == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        bail!("session keyring is unavailable or was not unlocked");
    }

    fn save(&self, token: &Token) -> Result<()> {
        use std::io::Write;
        let mut child = Self::command("store")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("opening the session keyring")?;
        let write = child
            .stdin
            .take()
            .context("opening keyring input")?
            .write_all(token.expose().as_bytes());
        let status = Self::wait(child)?.status;
        write.context("sending session to keyring")?;
        if !status.success() {
            bail!("session was not saved in the keyring");
        }
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        let status = Self::wait(
            Self::command("clear")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("opening the session keyring")?,
        )?
        .status;
        if !status.success() {
            bail!("session could not be removed from the keyring");
        }
        Ok(())
    }
}

struct State {
    token: Option<Token>,
    persistence: bool,
}

#[derive(Clone)]
pub struct Session {
    state: Arc<Mutex<State>>,
    store: Arc<dyn SessionStore>,
}

impl Session {
    pub async fn load(store: Arc<dyn SessionStore>) -> Self {
        let backend = Arc::clone(&store);
        let (token, persistence) = match tokio::task::spawn_blocking(move || backend.load()).await {
            Ok(Ok(token)) => (token, true),
            _ => {
                eprintln!("Saved sign-in is unavailable; this run can continue without saving it.");
                (None, false)
            }
        };
        Self {
            state: Arc::new(Mutex::new(State { token, persistence })),
            store,
        }
    }

    pub async fn token(&self) -> Option<Token> {
        self.state.lock().await.token.clone()
    }

    pub async fn clear_explicit(&self) -> Result<()> {
        let mut state = self.state.lock().await;
        let needed = state.token.take().is_some() || !state.persistence;
        if !needed {
            return Ok(());
        }
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || store.clear())
            .await
            .context("session keyring task failed")??;
        Ok(())
    }

    pub async fn replace(&self, token: Option<Token>) {
        // Serializing the persistence operation also prevents out-of-order writes
        // when HTTP and handshake responses update the shared session together.
        let mut state = self.state.lock().await;
        if state.token == token {
            return;
        }
        state.token = token.clone();
        if !state.persistence {
            return;
        }
        let store = Arc::clone(&self.store);
        let outcome = tokio::task::spawn_blocking(move || match token {
            Some(token) => store.save(&token),
            None => store.clear(),
        })
        .await;
        if !matches!(outcome, Ok(Ok(()))) {
            state.persistence = false;
            eprintln!("Sign-in was not saved; continuing with an in-memory session for this run.");
        }
    }

    pub async fn process_response(
        &self,
        status: u16,
        cookies: &[String],
        clear_forbidden: bool,
    ) -> bool {
        if status == 401 || (status == 403 && clear_forbidden) {
            self.replace(None).await;
            return false;
        }
        for cookie in cookies {
            let first = cookie.split(';').next().unwrap_or_default().trim();
            if let Some(value) = first.strip_prefix("wr_session=") {
                if value.is_empty() {
                    self.replace(None).await;
                } else if let Ok(token) = Token::parse(value) {
                    self.replace(Some(token)).await;
                }
            }
        }
        self.token().await.is_some()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    pub struct MemoryStore {
        pub token: StdMutex<Option<Token>>,
        pub writes: StdMutex<usize>,
        pub fail_save: bool,
    }
    impl SessionStore for MemoryStore {
        fn load(&self) -> Result<Option<Token>> {
            Ok(self.token.lock().unwrap().clone())
        }
        fn save(&self, token: &Token) -> Result<()> {
            *self.writes.lock().unwrap() += 1;
            if self.fail_save {
                bail!("fixture failure");
            }
            *self.token.lock().unwrap() = Some(token.clone());
            Ok(())
        }
        fn clear(&self) -> Result<()> {
            *self.writes.lock().unwrap() += 1;
            *self.token.lock().unwrap() = None;
            Ok(())
        }
    }
    pub fn token(c: char) -> Token {
        Token::parse(&c.to_string().repeat(43)).unwrap()
    }

    #[tokio::test]
    async fn rotation_invalidation_and_network_preservation() {
        let store = Arc::new(MemoryStore::default());
        let session = Session::load(store.clone()).await;
        session.replace(Some(token('A'))).await;
        assert!(
            session
                .process_response(
                    200,
                    &[format!("wr_session={}; Path=/", token('B').expose())],
                    true
                )
                .await
        );
        assert!(session.token().await == Some(token('B')));
        assert!(session.process_response(503, &[], true).await);
        assert!(session.process_response(403, &[], false).await);
        assert!(
            !session
                .process_response(401, &[format!("wr_session={}", token('C').expose())], true)
                .await
        );
        assert!(store.token.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_persistence_is_only_attempted_once() {
        let store = Arc::new(MemoryStore {
            fail_save: true,
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        session.replace(Some(token('A'))).await;
        session.replace(Some(token('B'))).await;
        assert_eq!(*store.writes.lock().unwrap(), 1);
        assert!(session.token().await == Some(token('B')));
    }
}

//! Account session state. Tokens deliberately have no Debug/Display implementation.

use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::process::Command;
use tokio::sync::Mutex;

pub const ACCOUNT_ORIGIN: &str = "https://play.keldurn.com";

/// The user agent of the official native client (app 13, the vd-native launcher and engine,
/// 2026-11-27) on every HTTP and relay request. Keldurn admits clients by it: `/api/play` and the
/// `/ws/` relays answer the older `Keldurn-Native/0.1` with 403 and "This client can no longer
/// enter Keldurn".
pub const USER_AGENT: &str = "Keldurn-vd-native/rc15d";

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
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub trait SessionStore: Send + Sync {
    fn load(&self) -> StoreFuture<'_, Option<Token>>;
    fn save<'a>(&'a self, token: &'a Token) -> StoreFuture<'a, ()>;
    fn clear(&self) -> StoreFuture<'_, ()>;
}

/// Uses only this application's record. Secret children are canceled with their operation.
pub struct SecretToolStore {
    program: std::path::PathBuf,
}
impl Default for SecretToolStore {
    fn default() -> Self {
        Self {
            program: "/usr/bin/secret-tool".into(),
        }
    }
}
impl SecretToolStore {
    fn command(&self, verb: &str) -> Command {
        let mut command = Command::new(&self.program);
        command.kill_on_drop(true).arg(verb);
        if verb == "store" {
            command.args(["--label", "Keldurn Plus session"]);
        }
        // `application` keeps the pre-rename name, so sessions stored before it are still found.
        command.args(["application", "keldurn-linux", "origin", ACCOUNT_ORIGIN]);
        command
    }
}
impl SessionStore for SecretToolStore {
    fn load(&self) -> StoreFuture<'_, Option<Token>> {
        Box::pin(async move {
            let output =
                tokio::time::timeout(Duration::from_secs(60), self.command("lookup").output())
                    .await
                    .context("session keyring did not answer")?
                    .context("opening the session keyring")?;
            if output.status.success() {
                return Token::parse(
                    String::from_utf8(output.stdout)
                        .context("invalid keyring response")?
                        .trim(),
                )
                .map(Some);
            }
            if output.status.code() == Some(1) && output.stderr.is_empty() {
                return Ok(None);
            }
            bail!("session keyring is unavailable or was not unlocked");
        })
    }
    fn save<'a>(&'a self, token: &'a Token) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            tokio::time::timeout(Duration::from_secs(60), async {
                use tokio::io::AsyncWriteExt;
                let mut child = self
                    .command("store")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .context("opening the session keyring")?;
                let mut input = child.stdin.take().context("opening keyring input")?;
                input
                    .write_all(token.expose().as_bytes())
                    .await
                    .context("sending session to keyring")?;
                drop(input);
                let status = child.wait().await.context("waiting for session keyring")?;
                if !status.success() {
                    bail!("session was not saved in the keyring");
                }
                Ok(())
            })
            .await
            .context("session keyring did not answer")?
        })
    }
    fn clear(&self) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            let status = tokio::time::timeout(
                Duration::from_secs(60),
                self.command("clear")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status(),
            )
            .await
            .context("session keyring did not answer")?
            .context("opening the session keyring")?;
            if !status.success() {
                bail!("session could not be removed from the keyring");
            }
            Ok(())
        })
    }
}

#[cfg(windows)]
mod wincred;

/// The Windows counterpart of [`SecretToolStore`]: this application's one generic record in the
/// user's Credential Manager. The blocking Win32 calls run on Tokio's blocking pool.
#[cfg(windows)]
#[derive(Default)]
pub struct WinCredStore;
#[cfg(windows)]
impl WinCredStore {
    async fn blocking<T: Send + 'static>(
        operation: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::time::timeout(
            Duration::from_secs(60),
            tokio::task::spawn_blocking(operation),
        )
        .await
        .context("session credential store did not answer")?
        .context("session credential store failed")?
    }
}
#[cfg(windows)]
impl SessionStore for WinCredStore {
    fn load(&self) -> StoreFuture<'_, Option<Token>> {
        Box::pin(Self::blocking(wincred::load))
    }
    fn save<'a>(&'a self, token: &'a Token) -> StoreFuture<'a, ()> {
        let token = token.clone();
        Box::pin(Self::blocking(move || wincred::save(&token)))
    }
    fn clear(&self) -> StoreFuture<'_, ()> {
        Box::pin(Self::blocking(wincred::clear))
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
        let (token, persistence) = match store.load().await {
            Ok(token) => (token, true),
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
        self.store.clear().await?;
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
        let outcome = match token {
            Some(ref token) => self.store.save(token).await,
            None => self.store.clear().await,
        };
        if outcome.is_err() {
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
        fn load(&self) -> StoreFuture<'_, Option<Token>> {
            Box::pin(async move { Ok(self.token.lock().unwrap().clone()) })
        }
        fn save<'a>(&'a self, token: &'a Token) -> StoreFuture<'a, ()> {
            Box::pin(async move {
                *self.writes.lock().unwrap() += 1;
                if self.fail_save {
                    bail!("fixture failure");
                }
                *self.token.lock().unwrap() = Some(token.clone());
                Ok(())
            })
        }
        fn clear(&self) -> StoreFuture<'_, ()> {
            Box::pin(async move {
                *self.writes.lock().unwrap() += 1;
                *self.token.lock().unwrap() = None;
                Ok(())
            })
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

    // A `/bin/sh` fixture observed through `/proc`: Linux only.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn canceled_secret_command_is_killed_and_reaped() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!(
            "keldurn-secret-fixture-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir(&root).unwrap();
        let program = root.join("fake-secret-tool");
        std::fs::write(
            &program,
            b"#!/bin/sh\nprintf '%s' \"$$\" > \"$0.pid\"\nexec /usr/bin/sleep 60\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let marker = root.join("fake-secret-tool.pid");
        for operation in 0..3 {
            let store = SecretToolStore {
                program: program.clone(),
            };
            let task = tokio::spawn(async move {
                match operation {
                    0 => store.load().await.map(|_| ()),
                    1 => store.save(&token('A')).await,
                    _ => store.clear().await,
                }
            });
            let pid = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if let Ok(text) = std::fs::read_to_string(&marker) {
                        if let Ok(pid) = text.parse::<u32>() {
                            break pid;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            tokio::time::timeout(Duration::from_secs(2), async {
                while std::path::Path::new(&format!("/proc/{pid}")).exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("fixture secret child was not killed/reaped");
            std::fs::remove_file(&marker).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

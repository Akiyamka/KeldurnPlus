//! Two loopback TCP endpoints carrying opaque bytes over authenticated WSS.

use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdListener};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

use crate::auth::AuthClient;
use crate::session::{Session, ACCOUNT_ORIGIN, USER_AGENT};

#[derive(Clone)]
pub struct TransportConfig {
    pub(crate) login_url: String,
    pub(crate) world_url: String,
    pub(crate) origin_header: String,
    pub(crate) connector: Option<tokio_tungstenite::Connector>,
    pub(crate) session_validator: AuthClient,
}

impl TransportConfig {
    pub fn production(session: Session) -> Result<Self> {
        Ok(Self {
            login_url: "wss://play.keldurn.com/ws/3724".into(),
            world_url: "wss://play.keldurn.com/ws/8085".into(),
            origin_header: ACCOUNT_ORIGIN.into(),
            connector: None,
            session_validator: AuthClient::production(session)?,
        })
    }
}

/// Bind before creating runtime threads so the caller can set game environment safely.
pub struct BoundBridges {
    login: StdListener,
    world: StdListener,
    pub login_addr: SocketAddr,
    pub world_addr: SocketAddr,
}

impl BoundBridges {
    pub fn bind() -> Result<Self> {
        let login = StdListener::bind((Ipv4Addr::LOCALHOST, 0)).context("opening login bridge")?;
        let world = StdListener::bind((Ipv4Addr::LOCALHOST, 0)).context("opening world bridge")?;
        login.set_nonblocking(true)?;
        world.set_nonblocking(true)?;
        Ok(Self {
            login_addr: login.local_addr()?,
            world_addr: world.local_addr()?,
            login,
            world,
        })
    }

    pub fn start(self, session: Session, config: TransportConfig) -> Result<RunningBridges> {
        let (cancel, receive) = watch::channel(false);
        let (ready_send, ready_receive) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("keldurn-relays".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = ready_send.send(false);
                        return;
                    }
                };
                runtime.block_on(async move {
                    let (Ok(login), Ok(world)) = (
                        TcpListener::from_std(self.login),
                        TcpListener::from_std(self.world),
                    ) else {
                        let _ = ready_send.send(false);
                        return;
                    };
                    let _ = ready_send.send(true);
                    let config = Arc::new(config);
                    let mut loops = JoinSet::new();
                    loops.spawn(accept_loop(
                        login,
                        config.login_url.clone(),
                        session.clone(),
                        config.clone(),
                        receive.clone(),
                    ));
                    loops.spawn(accept_loop(
                        world,
                        config.world_url.clone(),
                        session,
                        config,
                        receive,
                    ));
                    while loops.join_next().await.is_some() {}
                });
                runtime.shutdown_timeout(Duration::from_secs(3));
            })
            .context("starting bridge worker")?;
        if ready_receive.recv_timeout(Duration::from_secs(5)).ok() != Some(true) {
            let _ = cancel.send(true);
            let _ = thread.join();
            bail!("bridge worker could not start");
        }
        Ok(RunningBridges {
            cancel,
            thread: Some(thread),
        })
    }
}

pub struct RunningBridges {
    cancel: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for RunningBridges {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn canceled(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    let _ = cancel.changed().await;
}

async fn accept_loop(
    listener: TcpListener,
    url: String,
    session: Session,
    config: Arc<TransportConfig>,
    mut cancel: watch::Receiver<bool>,
) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = canceled(&mut cancel) => break,
            result = listener.accept() => match result {
                Ok((tcp, _)) => {
                    let session = session.clone(); let config = config.clone(); let url = url.clone(); let cancel = cancel.clone();
                    tasks.spawn(async move {
                        if let Err(error) = relay(tcp, &url, session, &config, cancel).await {
                            // Never print websocket/request Debug values: they contain Cookie.
                            eprintln!("Keldurn bridge: {error}");
                        }
                    });
                }
                Err(_) => { eprintln!("Keldurn local bridge stopped accepting connections"); break; }
            },
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
    // Give active duplex tasks a short opportunity to close cleanly. A task can
    // also be awaiting session persistence or an HTTP validation, so draining
    // alone is not cancellation: abort every remaining lifecycle after the grace.
    let drained = tokio::time::timeout(Duration::from_millis(100), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
}

async fn relay(
    mut tcp: TcpStream,
    url: &str,
    session: Session,
    config: &TransportConfig,
    mut cancel: watch::Receiver<bool>,
) -> Result<()> {
    let token = session
        .token()
        .await
        .context("saved sign-in is no longer valid")?;
    let mut request = url.into_client_request().context("invalid relay URL")?;
    request
        .headers_mut()
        .insert("Cookie", token.cookie_header());
    request
        .headers_mut()
        .insert("Origin", config.origin_header.parse()?);
    request
        .headers_mut()
        .insert("User-Agent", USER_AGENT.parse()?);
    request
        .headers_mut()
        .insert("X-Requested-With", "keldurn".parse()?);
    let handshake = tokio::select! {
        _ = canceled(&mut cancel) => return Ok(()),
        result = tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async_tls_with_config(request, None, false, config.connector.clone())) => result,
    };
    let (mut ws, response) = match handshake {
        Ok(Ok(pair)) => pair,
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
            let status = response.status().as_u16();
            let cookies = response
                .headers()
                .get_all("Set-Cookie")
                .iter()
                .filter_map(|v| v.to_str().ok().map(str::to_owned))
                .collect::<Vec<_>>();
            // Native WSS 403 flag is unresolved. Keep its cookie unless /api/me
            // separately confirms invalid admission; do not treat denial as expiry.
            session.process_response(status, &cookies, false).await;
            if status == 403 {
                let _ = config.session_validator.validate_session().await;
            }
            bail!("relay upgrade refused (HTTP {status})");
        }
        Ok(Err(_)) => bail!("relay connection failed; saved sign-in was retained"),
        Err(_) => bail!("relay connection timed out; saved sign-in was retained"),
    };
    let cookies = response
        .headers()
        .get_all("Set-Cookie")
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect::<Vec<_>>();
    if !session
        .process_response(response.status().as_u16(), &cookies, false)
        .await
    {
        bail!("sign-in was invalidated while opening the relay");
    }
    let result = tokio::select! {
        _ = canceled(&mut cancel) => Ok(()),
        result = forward(&mut tcp, &mut ws) => result,
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), tcp.shutdown()).await;
    result
}

async fn forward<S>(
    tcp: &mut TcpStream,
    ws: &mut tokio_tungstenite::WebSocketStream<S>,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut read, mut write) = tcp.split();
    let (mut sink, mut source) = ws.split();
    let (flush_send, mut flush_receive) = tokio::sync::mpsc::channel::<()>(1);
    let upstream = async {
        let mut bytes = [0u8; 16 * 1024];
        loop {
            tokio::select! {
                biased;
                Some(()) = flush_receive.recv() => {
                    sink.flush().await.map_err(|_| anyhow::anyhow!("relay control reply failed"))?;
                }
                n = read.read(&mut bytes) => {
                    let n = n.context("reading local game stream")?;
                    if n == 0 { return Ok(()); }
                    sink.send(Message::Binary(bytes[..n].to_vec().into())).await.map_err(|_| anyhow::anyhow!("relay write failed"))?;
                }
            }
        }
    };
    let downstream = async {
        while let Some(message) = source.next().await {
            match message {
                Ok(Message::Binary(bytes)) => write
                    .write_all(&bytes)
                    .await
                    .context("writing local game stream")?,
                Ok(Message::Ping(_)) => {
                    // Tungstenite owns the automatic Pong. Coalesce only flush
                    // notifications, never synthesize a second application Pong.
                    let _ = flush_send.try_send(());
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(_)) => return Ok(()),
                Ok(Message::Text(_)) => bail!("unexpected text in binary game relay"),
                Ok(Message::Frame(_)) => bail!("unexpected raw websocket frame"),
                Err(_) => bail!("relay closed unexpectedly"),
            }
        }
        Ok(())
    };
    // A blocked write in either direction must not stop reads in the opposite
    // direction. EOF/error finishes the whole connection; no bytes are replayed.
    tokio::select! { result = upstream => result, result = downstream => result }
}

#[cfg(test)]
mod tests;

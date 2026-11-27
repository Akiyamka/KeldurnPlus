use super::*;
use crate::session::tests::{token, MemoryStore};
use crate::test_support::Tls;
use std::sync::Mutex;

/// This implementation uses tungstenite's required callback error type directly.
type ObservedHandshakes = Arc<Mutex<Vec<(String, String)>>>;
struct TestHandshake {
    observed: Option<ObservedHandshakes>,
    rotate: bool,
    forbidden: bool,
}
impl tokio_tungstenite::tungstenite::handshake::server::Callback for TestHandshake {
    fn on_request(
        self,
        request: &tokio_tungstenite::tungstenite::handshake::server::Request,
        mut response: tokio_tungstenite::tungstenite::handshake::server::Response,
    ) -> Result<
        tokio_tungstenite::tungstenite::handshake::server::Response,
        tokio_tungstenite::tungstenite::handshake::server::ErrorResponse,
    > {
        if self.forbidden {
            let mut rejection =
                tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(Some(
                    "fixture denial".into(),
                ));
            *rejection.status_mut() = reqwest::StatusCode::FORBIDDEN;
            return Err(rejection);
        }
        if let Some(observed) = self.observed {
            assert_eq!(request.headers()["Origin"], ACCOUNT_ORIGIN);
            assert_eq!(request.headers()["User-Agent"], crate::session::USER_AGENT);
            assert_eq!(request.headers()["X-Requested-With"], "keldurn");
            observed.lock().unwrap().push((
                request.uri().path().to_owned(),
                request.headers()["Cookie"].to_str().unwrap().to_owned(),
            ));
        }
        if self.rotate {
            response.headers_mut().insert(
                "Set-Cookie",
                format!("wr_session={}; Path=/", token('B').expose())
                    .parse()
                    .unwrap(),
            );
        }
        Ok(response)
    }
}

fn configuration(session: Session, base: &str, tls: &Tls) -> TransportConfig {
    TransportConfig {
        login_url: format!("wss://{base}/ws/3724"),
        world_url: format!("wss://{base}/ws/8085"),
        origin_header: ACCOUNT_ORIGIN.into(),
        connector: Some(tls.connector.clone()),
        session_validator: AuthClient::fixture(
            session,
            url::Url::parse(&format!("https://{base}")).unwrap(),
            tls.http.clone(),
        ),
    }
}

#[tokio::test]
async fn opaque_binary_transport_and_handshake_rotation() {
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = seen.clone();
    let acceptor = tls.acceptor.clone();
    let server = tokio::spawn(async move {
        for index in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let stream = acceptor.accept(stream).await.unwrap();
            let mut ws = tokio_tungstenite::accept_hdr_async(
                stream,
                TestHandshake {
                    observed: Some(observed.clone()),
                    rotate: index == 0,
                    forbidden: false,
                },
            )
            .await
            .unwrap();
            while let Some(message) = ws.next().await {
                match message.unwrap() {
                    Message::Binary(bytes) => {
                        ws.send(Message::Binary(bytes)).await.unwrap();
                    }
                    Message::Close(_) => {
                        let _ = ws.flush().await;
                        break;
                    }
                    _ => panic!("unexpected application frame"),
                }
            }
        }
    });
    let store = Arc::new(MemoryStore::default());
    let session = Session::load(store).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let addresses = [bound.login_addr, bound.world_addr];
    let bridges = bound
        .start(session.clone(), configuration(session.clone(), &base, &tls))
        .unwrap();
    for (index, address) in addresses.into_iter().enumerate() {
        let mut tcp = TcpStream::connect(address).await.unwrap();
        for size in [1, 16383, 16384, 16385, 65537] {
            let payload = (0..size).map(|i| (i % 256) as u8).collect::<Vec<_>>();
            let (mut read, mut write) = tcp.split();
            let send = async {
                for part in payload.chunks(if index == 0 { 3 } else { 997 }) {
                    write.write_all(part).await.unwrap();
                }
            };
            let receive = async {
                let mut bytes = vec![0; payload.len()];
                read.read_exact(&mut bytes).await.unwrap();
                assert_eq!(bytes, payload);
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(send, receive);
            })
            .await
            .unwrap();
        }
        tcp.shutdown().await.unwrap();
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut rest))
            .await
            .unwrap()
            .unwrap();
        assert!(rest.is_empty());
    }
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    drop(bridges);
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], ("/ws/3724".into(), token('A').cookie()));
        assert_eq!(seen[1], ("/ws/8085".into(), token('B').cookie()));
    }
    assert!(session.token().await == Some(token('B')));
}

#[tokio::test]
async fn control_frames_do_not_enter_tcp_and_close_is_bounded() {
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let stream = acceptor.accept(stream).await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        ws.send(Message::Binary(vec![0, 255, 1].into()))
            .await
            .unwrap();
        for payload in [vec![], vec![7; 125]] {
            ws.send(Message::Ping(payload.clone().into()))
                .await
                .unwrap();
            let response = tokio::time::timeout(Duration::from_secs(2), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert!(matches!(response,Message::Pong(ref bytes) if bytes.as_ref()==payload));
        }
        ws.send(Message::Pong(vec![99].into())).await.unwrap();
        ws.send(Message::Binary(vec![128, 0, 254].into()))
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), ws.next())
                .await
                .is_err(),
            "duplicate pong"
        );
        ws.close(None).await.unwrap();
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let mut tcp = TcpStream::connect(address).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(4), tcp.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bytes, vec![0, 255, 1, 128, 0, 254]);
    server.await.unwrap();
    drop(bridges);
}

#[tokio::test]
async fn unexpected_text_fails_bridge_without_reinterpreting_bytes() {
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(acceptor.accept(stream).await.unwrap())
            .await
            .unwrap();
        ws.send(Message::Text("not game bytes".into()))
            .await
            .unwrap();
        let _ = ws.next().await;
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let mut tcp = TcpStream::connect(address).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), tcp.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert!(bytes.is_empty());
    server.await.unwrap();
    drop(bridges);
}

#[tokio::test]
async fn cancellation_releases_listener_and_blocked_directions() {
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let (ready_send, ready_receive) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(acceptor.accept(stream).await.unwrap())
            .await
            .unwrap();
        let _ = ready_send.send(());
        let _ = ws
            .send(Message::Binary(vec![3; 8 * 1024 * 1024].into()))
            .await;
        let _ = ws.next().await;
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let _tcp = TcpStream::connect(address).await.unwrap();
    ready_receive.await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    tokio::time::timeout(
        Duration::from_secs(3),
        tokio::task::spawn_blocking(move || drop(bridges)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(TcpStream::connect(address).await.is_err());
    server.abort();
}

#[tokio::test]
async fn cancellation_aborts_forbidden_handshake_waiting_for_http_validation() {
    use crate::test_support::read_request;
    let tls = Tls::new();
    let ws_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", ws_listener.local_addr().unwrap().port());
    let http_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let http_origin = url::Url::parse(&format!(
        "https://localhost:{}",
        http_listener.local_addr().unwrap().port()
    ))
    .unwrap();
    let (entered_send, entered_receive) = tokio::sync::oneshot::channel();
    let acceptor = tls.acceptor.clone();
    let http_server = tokio::spawn(async move {
        let (stream, _) = http_listener.accept().await.unwrap();
        let mut stream = acceptor.accept(stream).await.unwrap();
        let request = read_request(&mut stream).await;
        assert_eq!(request.target, "/api/me");
        let _ = entered_send.send(());
        let mut byte = [0];
        let _ = stream.read(&mut byte).await;
    });
    let acceptor = tls.acceptor.clone();
    let ws_server = tokio::spawn(async move {
        let (stream, _) = ws_listener.accept().await.unwrap();
        let stream = acceptor.accept(stream).await.unwrap();
        let result = tokio_tungstenite::accept_hdr_async(
            stream,
            TestHandshake {
                observed: None,
                rotate: false,
                forbidden: true,
            },
        )
        .await;
        assert!(result.is_err());
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let mut config = configuration(session.clone(), &base, &tls);
    config.session_validator = AuthClient::fixture(session.clone(), http_origin, tls.http.clone());
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound.start(session.clone(), config).unwrap();
    let _tcp = TcpStream::connect(address).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), entered_receive)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || drop(bridges)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(session.token().await == Some(token('A')));
    ws_server.await.unwrap();
    http_server.abort();
}

#[tokio::test]
async fn cancellation_aborts_rotation_store_and_waiting_session_lock() {
    use crate::session::{SessionStore, StoreFuture, Token};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct BlockingStore {
        entered: tokio::sync::Notify,
        canceled: Arc<AtomicBool>,
    }
    struct CancelMarker(Arc<AtomicBool>);
    impl Drop for CancelMarker {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    impl SessionStore for BlockingStore {
        fn load(&self) -> StoreFuture<'_, Option<Token>> {
            Box::pin(async { Ok(Some(token('A'))) })
        }
        fn save<'a>(&'a self, _: &'a Token) -> StoreFuture<'a, ()> {
            Box::pin(async move {
                let _marker = CancelMarker(self.canceled.clone());
                self.entered.notify_one();
                std::future::pending().await
            })
        }
        fn clear(&self) -> StoreFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let stream = acceptor.accept(stream).await.unwrap();
        let mut ws = tokio_tungstenite::accept_hdr_async(
            stream,
            TestHandshake {
                observed: None,
                rotate: true,
                forbidden: false,
            },
        )
        .await
        .unwrap();
        let _ = ws.next().await;
    });
    let store = Arc::new(BlockingStore {
        entered: tokio::sync::Notify::new(),
        canceled: Arc::new(AtomicBool::new(false)),
    });
    let session = Session::load(store.clone()).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let world = bound.world_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let _first = TcpStream::connect(address).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), store.entered.notified())
        .await
        .unwrap();
    let _second = TcpStream::connect(world).await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || drop(bridges)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(store.canceled.load(Ordering::SeqCst));
    server.abort();
}

#[tokio::test]
async fn simultaneous_large_writes_make_progress_in_both_directions() {
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let upload = Arc::new(
        (0..8 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    let download = Arc::new(
        (0..8 * 1024 * 1024)
            .map(|i| (255 - i % 253) as u8)
            .collect::<Vec<_>>(),
    );
    let expected = upload.clone();
    let sent = download.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(acceptor.accept(stream).await.unwrap())
            .await
            .unwrap();
        // Deliberately finish a large send before reading the other direction.
        ws.send(Message::Binary(sent.as_ref().clone().into()))
            .await
            .unwrap();
        let mut received = Vec::new();
        while received.len() < expected.len() {
            match ws.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => received.extend_from_slice(&bytes),
                _ => panic!("unexpected frame"),
            }
        }
        assert_eq!(received.as_slice(), expected.as_slice());
        ws.close(None).await.unwrap();
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let mut tcp = TcpStream::connect(address).await.unwrap();
    let exchange = async {
        tcp.write_all(&upload).await.unwrap();
        let mut received = vec![0; download.len()];
        tcp.read_exact(&mut received).await.unwrap();
        assert_eq!(received.as_slice(), download.as_slice());
        server.await.unwrap();
    };
    let result = tokio::time::timeout(Duration::from_secs(5), exchange).await;
    drop(bridges);
    assert!(result.is_ok(), "bidirectional large-write deadlock");
}

#[tokio::test]
async fn fragmented_binary_with_interleaved_ping_is_reassembled_without_control_bytes() {
    use tokio_tungstenite::tungstenite::protocol::frame::{
        coding::{Data, OpCode},
        Frame,
    };
    let tls = Tls::new();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("localhost:{}", listener.local_addr().unwrap().port());
    let acceptor = tls.acceptor.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(acceptor.accept(stream).await.unwrap())
            .await
            .unwrap();
        ws.send(Message::Frame(Frame::message(
            vec![0, 255],
            OpCode::Data(Data::Binary),
            false,
        )))
        .await
        .unwrap();
        ws.send(Message::Ping(vec![9].into())).await.unwrap();
        assert!(
            matches!(tokio::time::timeout(Duration::from_secs(2),ws.next()).await.unwrap().unwrap().unwrap(),Message::Pong(bytes) if bytes.as_ref()==[9])
        );
        ws.send(Message::Frame(Frame::message(
            vec![128, 1],
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
        ws.close(None).await.unwrap();
    });
    let session = Session::load(Arc::new(MemoryStore::default())).await;
    session.replace(Some(token('A'))).await;
    let bound = BoundBridges::bind().unwrap();
    let address = bound.login_addr;
    let bridges = bound
        .start(session.clone(), configuration(session, &base, &tls))
        .unwrap();
    let mut tcp = TcpStream::connect(address).await.unwrap();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(4), tcp.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bytes, vec![0, 255, 128, 1]);
    server.await.unwrap();
    drop(bridges);
}

#[tokio::test]
async fn failed_upgrades_apply_endpoint_specific_invalidation_and_rotation() {
    use crate::test_support::{read_request, reply};
    for status in [401, 403, 503] {
        let tls = Tls::new();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let base = format!("localhost:{}", listener.local_addr().unwrap().port());
        let acceptor = tls.acceptor.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = acceptor.accept(stream).await.unwrap();
            let request = read_request(&mut stream).await;
            assert_eq!(request.target, "/ws/3724");
            reply(
                &mut stream,
                status,
                &[format!("wr_session={}", token('B').expose())],
                b"fixture",
            )
            .await;
            if status == 403 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = acceptor.accept(stream).await.unwrap();
                let request = read_request(&mut stream).await;
                assert_eq!(request.target, "/api/me");
                assert_eq!(request.header("Cookie"), Some(token('B').cookie().as_str()));
                reply(&mut stream, 200, &[], b"{}").await;
            }
        });
        let store = Arc::new(MemoryStore {
            token: Mutex::new(Some(token('A'))),
            ..Default::default()
        });
        let session = Session::load(store.clone()).await;
        let bound = BoundBridges::bind().unwrap();
        let address = bound.login_addr;
        let bridges = bound
            .start(session.clone(), configuration(session.clone(), &base, &tls))
            .unwrap();
        let mut tcp = TcpStream::connect(address).await.unwrap();
        let mut bytes = Vec::new();
        tokio::time::timeout(Duration::from_secs(4), tcp.read_to_end(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert!(bytes.is_empty());
        server.await.unwrap();
        if status == 401 {
            assert!(session.token().await.is_none());
        } else {
            assert!(session.token().await == Some(token('B')));
        }
        drop(bridges);
    }
}

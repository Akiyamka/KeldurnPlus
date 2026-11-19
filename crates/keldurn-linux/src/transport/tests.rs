use super::*;
use crate::session::tests::{token, MemoryStore};
use crate::test_support::Tls;
use std::sync::Mutex;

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
            let observed = observed.clone();
            let mut ws=tokio_tungstenite::accept_hdr_async(stream,move |request:&tokio_tungstenite::tungstenite::handshake::server::Request,mut response:tokio_tungstenite::tungstenite::handshake::server::Response| {
                assert_eq!(request.headers()["Origin"],ACCOUNT_ORIGIN);
                assert_eq!(request.headers()["User-Agent"],"Keldurn-Native/0.1");
                assert_eq!(request.headers()["X-Requested-With"],"keldurn");
                observed.lock().unwrap().push((request.uri().path().to_owned(),request.headers()["Cookie"].to_str().unwrap().to_owned()));
                if index==0 {response.headers_mut().insert("Set-Cookie",format!("wr_session={}; Path=/",token('B').expose()).parse().unwrap());}
                Ok(response)
            }).await.unwrap();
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
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0], ("/ws/3724".into(), token('A').cookie()));
    assert_eq!(seen[1], ("/ws/8085".into(), token('B').cookie()));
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

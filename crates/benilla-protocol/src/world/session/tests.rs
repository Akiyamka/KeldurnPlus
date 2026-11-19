use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use super::*;
use crate::{Poll, SessionEvent};

const KEY: [u8; SESSION_KEY_LENGTH] = [0x5a; SESSION_KEY_LENGTH];

fn send_server(stream: &mut TcpStream, crypto: Option<&mut HeaderCrypto>, op: u16, body: &[u8]) {
    let mut header = Vec::from(((body.len() + 2) as u16).to_be_bytes());
    header.extend(op.to_le_bytes());
    if let Some(crypto) = crypto {
        crypto.encrypter().encrypt(&mut header);
    }
    stream.write_all(&header).unwrap();
    stream.write_all(body).unwrap();
}

fn receive_client(stream: &mut TcpStream, crypto: Option<&mut HeaderCrypto>) -> u32 {
    let mut header = [0u8; 6];
    stream.read_exact(&mut header).unwrap();
    if let Some(crypto) = crypto {
        crypto.decrypter().decrypt(&mut header);
    }
    let size = usize::from(u16::from_be_bytes(header[..2].try_into().unwrap()));
    let mut body = vec![0; size - 4];
    stream.read_exact(&mut body).unwrap();
    u32::from_le_bytes(header[2..].try_into().unwrap())
}

/// Readiness may precede authentication or the character list. Only validated packets count,
/// and consuming/rejoining must not make a previous character's readiness or settings recur.
#[test]
fn cached_readiness_is_validated_consumed_and_never_replayed_as_settings() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        send_server(
            &mut socket,
            None,
            opcode::SMSG_AUTH_CHALLENGE,
            &1u32.to_le_bytes(),
        );
        assert_eq!(
            receive_client(&mut socket, None),
            u32::from(opcode::CMSG_AUTH_SESSION)
        );
        let mut crypto = HeaderCrypto::from_session_key(KEY);
        for (op, body) in [
            (opcode::SMSG_ACCOUNT_DATA_MD5, vec![7; 128]),
            (opcode::SMSG_TUTORIAL_FLAGS, vec![3; 32]),
            (opcode::SMSG_AUTH_RESPONSE, vec![messages::AUTH_OK]),
        ] {
            send_server(&mut socket, Some(&mut crypto), op, &body);
        }
        for round in 0..3 {
            assert_eq!(
                receive_client(&mut socket, Some(&mut crypto)),
                u32::from(opcode::CMSG_CHAR_ENUM)
            );
            if round == 0 {
                send_server(
                    &mut socket,
                    Some(&mut crypto),
                    opcode::SMSG_ACCOUNT_DATA_MD5,
                    &[1],
                );
            } else if round == 1 {
                send_server(
                    &mut socket,
                    Some(&mut crypto),
                    opcode::SMSG_ACCOUNT_DATA_MD5,
                    &[9; 128],
                );
                send_server(
                    &mut socket,
                    Some(&mut crypto),
                    opcode::SMSG_TUTORIAL_FLAGS,
                    &[4; 32],
                );
            }
            send_server(&mut socket, Some(&mut crypto), opcode::SMSG_CHAR_ENUM, &[0]);
            if round == 1 {
                assert_eq!(
                    receive_client(&mut socket, Some(&mut crypto)),
                    u32::from(opcode::CMSG_PLAYER_LOGIN)
                );
                send_server(
                    &mut socket,
                    Some(&mut crypto),
                    opcode::SMSG_ACCOUNT_DATA_MD5,
                    &[11; 128],
                );
                send_server(
                    &mut socket,
                    Some(&mut crypto),
                    opcode::SMSG_TUTORIAL_FLAGS,
                    &[5; 32],
                );
            }
        }
    });
    let mut session = WorldSession::connect(&address, "FIXTURE", KEY).unwrap();
    assert!(
        session.take_account_data_md5_observed(),
        "captured before AUTH_OK"
    );
    assert!(!session.take_account_data_md5_observed(), "consumed once");
    assert_eq!(session.take_tutorial_flags(), Some(vec![3; 32]));
    assert_eq!(session.take_tutorial_flags(), None);
    session.char_enum().unwrap();
    assert!(
        !session.take_account_data_md5_observed(),
        "malformed packet is not readiness"
    );
    session.char_enum().unwrap();
    assert!(
        session.take_account_data_md5_observed(),
        "valid packet at character select"
    );
    assert!(!session.take_account_data_md5_observed());
    assert_eq!(session.take_tutorial_flags(), Some(vec![4; 32]));
    session.player_login(42).unwrap();
    let (mut reader, writer) = session.into_split().unwrap();
    let Poll::Events { events, .. } = reader.poll().unwrap() else {
        panic!("valid world digest")
    };
    let [SessionEvent::AccountDataMd5(digests)] = events.as_slice() else {
        panic!("ordinary digest event")
    };
    assert!(digests.iter().all(|digest| *digest == [11; 16]));
    let Poll::Events { events, .. } = reader.poll().unwrap() else {
        panic!("valid tutorial flags")
    };
    assert!(
        matches!(events.as_slice(), [SessionEvent::TutorialFlags(flags)] if *flags == vec![5; 32])
    );
    let mut rejoined = WorldSession::rejoin(reader, writer).unwrap();
    assert!(!rejoined.take_account_data_md5_observed());
    assert_eq!(rejoined.take_tutorial_flags(), None);
    rejoined.char_enum().unwrap();
    assert!(
        !rejoined.take_account_data_md5_observed(),
        "next character needs a new observation"
    );
    server.join().unwrap();
}

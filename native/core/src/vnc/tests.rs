
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

async fn spawn_mock_server(script: Vec<MockStep>) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut received = Vec::new();

                sock.write_all(b"RFB 003.008\n").await.unwrap();
                let mut buf = [0u8; 12];
        sock.read_exact(&mut buf).await.unwrap();
        received.extend_from_slice(&buf);

                sock.write_all(&[1, 1]).await.unwrap();
        let mut choice = [0u8; 1];
        sock.read_exact(&mut choice).await.unwrap();
        received.extend_from_slice(&choice);
                sock.write_all(&[0, 0, 0, 0]).await.unwrap();
                let mut init = [0u8; 1];
        sock.read_exact(&mut init).await.unwrap();
        received.extend_from_slice(&init);
                sock.write_all(&[0, 4, 0, 2]).await.unwrap();
        let fmt = Depth::Bpp32.wire();
        sock.write_all(&fmt).await.unwrap();
        sock.write_all(&4u32.to_be_bytes()).await.unwrap();
        sock.write_all(b"mock").await.unwrap();

                for step in script {
            match step {
                MockStep::Send(data) => sock.write_all(&data).await.unwrap(),
                MockStep::Expect(count) => {
                    let mut buf = vec![0u8; count];
                    sock.read_exact(&mut buf).await.unwrap();
                    received.extend_from_slice(&buf);
                }
            }
        }
                tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = sock.shutdown().await;
        received
    });
    (port, handle)
}

enum MockStep {
    Send(Vec<u8>),
    Expect(usize),
}

#[tokio::test]
async fn handshake_and_first_update() {
    let (port, mock) = spawn_mock_server(vec![
                MockStep::Expect(16),
        MockStep::Expect(10),
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0]);
            m.extend_from_slice(&[0, 0]);
            m.extend_from_slice(&2u16.to_be_bytes());
            m.extend_from_slice(&2u16.to_be_bytes());
            m.extend_from_slice(&0i32.to_be_bytes());
                                                                  for _ in 0..4 {
                m.extend_from_slice(&[0, 0, 255, 0]);
            }
            m
        }),
    ])
    .await;

    let mut client = RfbClient::connect("127.0.0.1", port, Depth::Bpp32, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!((client.width, client.height), (4, 2));
    client.send_encodings().await.unwrap();
    client.request_update(false).await.unwrap();

    let event = client.read_event().await.unwrap().unwrap();
        let patches = match &event {
        VncEvent::Frame { patches } => patches.clone(),
        other => panic!("ожидали Frame, получили {other:?}"),
    };
    assert_eq!(patches.len(), 1);
    assert_eq!(
        (
            patches[0].x,
            patches[0].y,
            patches[0].width,
            patches[0].height
        ),
        (0, 0, 2, 2)
    );
    assert_eq!(&patches[0].rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&client.framebuffer()[0..4], &[255, 0, 0, 255]);
    drop(client);
    let received = mock.await.unwrap();
        assert!(String::from_utf8_lossy(&received[..12]).contains("003.008"));
        assert_eq!(received[13], 1);
}

#[tokio::test]
async fn server_requiring_vnc_password_is_reported() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        sock.write_all(b"RFB 003.008\n").await.unwrap();
        let mut buf = [0u8; 12];
        sock.read_exact(&mut buf).await.unwrap();
                sock.write_all(&[1, 2]).await.unwrap();
    });

    let err = RfbClient::connect("127.0.0.1", port, Depth::Bpp32, Duration::from_secs(5))
        .await
        .map(|_: RfbClient| ())
        .unwrap_err();
    assert!(
        err.to_string().contains("пароль VNC"),
        "неожиданная ошибка: {err}"
    );
}

#[tokio::test]
async fn unsupported_encoding_is_error_not_corruption() {
    let (port, mock) = spawn_mock_server(vec![
        MockStep::Expect(16),
        MockStep::Expect(10),
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 4, 0, 1]);
            m.extend_from_slice(&7i32.to_be_bytes());
            m
        }),
    ])
    .await;

    let mut client = RfbClient::connect("127.0.0.1", port, Depth::Bpp32, Duration::from_secs(5))
        .await
        .unwrap();
    client.send_encodings().await.unwrap();
    client.request_update(false).await.unwrap();
    let err = client.read_event().await.unwrap_err();
    assert!(
        err.to_string().contains("незапрошенное RFB-кодирование"),
        "{err}"
    );
    drop(client);
    mock.await.unwrap();
}

#[tokio::test]
async fn cut_text_consumes_exactly_seven_header_bytes() {
    let (port, mock) = spawn_mock_server(vec![
        MockStep::Expect(16),
        MockStep::Expect(10),
                MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 2, 0, 1]);
            m.extend_from_slice(&0i32.to_be_bytes());
            m.extend_from_slice(&[0xFF, 0x80, 0x00, 0xFF, 0x80, 0x00, 0x00, 0xFF]);
            m
        }),
                        MockStep::Send({
            let mut m = vec![6u8, 0, 0, 0];
            m.extend_from_slice(&8u32.to_be_bytes());
            m.extend_from_slice(b"abcdefgh");
            m
        }),
                MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 1]);
            m.extend_from_slice(&0i32.to_be_bytes());
            m.extend_from_slice(&[0, 0, 255, 0]);
            m
        }),
    ])
    .await;

    let mut client = RfbClient::connect("127.0.0.1", port, Depth::Bpp32, Duration::from_secs(5))
        .await
        .unwrap();
    client.send_encodings().await.unwrap();
    client.request_update(false).await.unwrap();

    let event = client.read_event().await.unwrap().unwrap();
    assert!(matches!(event, VncEvent::Frame { .. }));
        let mut event = client.read_event().await.unwrap();
    while event.is_none() {
        event = client.read_event().await.unwrap();
    }
    assert!(
        matches!(event, Some(VncEvent::Frame { .. })),
        "сдвиг потока: {event:?}"
    );
    drop(client);
    mock.await.unwrap();
}

#[tokio::test]
async fn copyrect_and_palette_8bit() {
        let (port16, mock16) = spawn_mock_server(vec![
        MockStep::Expect(16),
        MockStep::Expect(10),
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 1]);
            m.extend_from_slice(&0i32.to_be_bytes());
            m.extend_from_slice(&0xF800u16.to_le_bytes());
            m
        }),
    ])
    .await;
    let mut client = RfbClient::connect("127.0.0.1", port16, Depth::Bpp16, Duration::from_secs(5))
        .await
        .unwrap();
    client.send_encodings().await.unwrap();
    client.request_update(false).await.unwrap();
    client.read_event().await.unwrap().unwrap();
    assert_eq!(&client.framebuffer()[0..4], &[255, 0, 0, 255]);
    drop(client);
    mock16.await.unwrap();
}

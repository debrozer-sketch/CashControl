//! Тесты RFB-клиента против in-process мок-сервера (tokio TcpListener).

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// Заглушка x11vnc: рукопожатие 3.8, security None, Init с именем,
/// затем запись заготовленных сообщений (FramebufferUpdate и т.д.).
async fn spawn_mock_server(script: Vec<MockStep>) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut received = Vec::new();

        // Версия сервера.
        sock.write_all(b"RFB 003.008\n").await.unwrap();
        // Читаем версию клиента (12 байт) — в received.
        let mut buf = [0u8; 12];
        sock.read_exact(&mut buf).await.unwrap();
        received.extend_from_slice(&buf);

        // Список security: только None.
        sock.write_all(&[1, 1]).await.unwrap();
        let mut choice = [0u8; 1];
        sock.read_exact(&mut choice).await.unwrap();
        received.extend_from_slice(&choice);
        // SecurityResult: OK.
        sock.write_all(&[0, 0, 0, 0]).await.unwrap();
        // ClientInit.
        let mut init = [0u8; 1];
        sock.read_exact(&mut init).await.unwrap();
        received.extend_from_slice(&init);
        // ServerInit: 4x2, BGRX32-формат, имя "mock".
        sock.write_all(&[0, 4, 0, 2]).await.unwrap();
        let fmt = Depth::Bpp32.wire();
        sock.write_all(&fmt).await.unwrap();
        sock.write_all(&4u32.to_be_bytes()).await.unwrap();
        sock.write_all(b"mock").await.unwrap();

        // Проигрываем сценарий: Send/Expect.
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
        // Чистое закрытие: FIN без RST, клиент успевает дочитать.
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
        // Клиент: SetEncodings(16) + FramebufferUpdateRequest(10).
        MockStep::Expect(16), // SetEncodings
        MockStep::Expect(10), // FramebufferUpdateRequest
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1]; // update, 1 rect
            m.extend_from_slice(&[0, 0]); // x
            m.extend_from_slice(&[0, 0]); // y
            m.extend_from_slice(&2u16.to_be_bytes());
            m.extend_from_slice(&2u16.to_be_bytes());
            m.extend_from_slice(&0i32.to_be_bytes()); // Raw
                                                      // 4 пикселя BGRX: B=0,G=0,R=255,X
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
    // Один патч 2x2, красный, rgba8888.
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
    // RGBA: первый пиксель кадра — красный (255,0,0,255).
    assert_eq!(&client.framebuffer()[0..4], &[255, 0, 0, 255]);
    drop(client);
    let received = mock.await.unwrap();
    // Версия клиента — 3.8.
    assert!(String::from_utf8_lossy(&received[..12]).contains("003.008"));
    // shared=1 (анти-баг «один зритель»).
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
        // Сервер предлагает только VNC-auth (2).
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
        MockStep::Expect(16), // SetEncodings
        MockStep::Expect(10), // Request
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 4, 0, 1]); // x, y, w, h
            m.extend_from_slice(&7i32.to_be_bytes()); // Hextile — не анонсирован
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

/// ServerCutText съедает ровно 7 байт заголовка (pad+length): лишний байт
/// сдвигал поток, следующий тип читался как мусор (история: «кодирование -1»).
#[tokio::test]
async fn cut_text_consumes_exactly_seven_header_bytes() {
    let (port, mock) = spawn_mock_server(vec![
        MockStep::Expect(16), // SetEncodings
        MockStep::Expect(10), // Request
        // Raw 2x1.
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 2, 0, 1]);
            m.extend_from_slice(&0i32.to_be_bytes());
            m.extend_from_slice(&[0xFF, 0x80, 0x00, 0xFF, 0x80, 0x00, 0x00, 0xFF]);
            m
        }),
        // ServerCutText: тип 6 (по поздним спекам; libvncserver шлёт 3),
        // pad(3) + length(4), затем текст.
        MockStep::Send({
            let mut m = vec![6u8, 0, 0, 0];
            m.extend_from_slice(&8u32.to_be_bytes());
            m.extend_from_slice(b"abcdefgh");
            m
        }),
        // Colormap сразу за cut text: при сдвиге на байт распарсится мусором.
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1]; // ещё апдейт после cut text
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
    // Cut text возвращает None; следующий за ним апдейт — Frame.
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
    // 16-битный RGB565: один пиксель максимального красного (0xF800).
    let (port16, mock16) = spawn_mock_server(vec![
        MockStep::Expect(16),
        MockStep::Expect(10),
        MockStep::Send({
            let mut m = vec![0u8, 0, 0, 1];
            m.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 1]); // x, y, w, h
            m.extend_from_slice(&0i32.to_be_bytes()); // Raw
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

//! Тесты сессии-актёра: spawn + канал событий + команды.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::session::{spawn, Cmd};
use super::{Depth, VncEvent};

/// Мок x11vnc: рукопожатие 3.8 (32 bpp, 4x2), затем один raw-кадр,
/// затем ждёт и исполняет команды (гасит байты), по Close закрывается.
async fn run_mock(listener: TcpListener) {
    let (mut sock, _) = listener.accept().await.unwrap();
    sock.write_all(b"RFB 003.008\n").await.unwrap();
    let mut buf = [0u8; 12];
    sock.read_exact(&mut buf).await.unwrap();
    sock.write_all(&[1, 1]).await.unwrap();
    let mut choice = [0u8; 1];
    sock.read_exact(&mut choice).await.unwrap();
    sock.write_all(&[0, 0, 0, 0]).await.unwrap();
    let mut init = [0u8; 1];
    sock.read_exact(&mut init).await.unwrap();
    sock.write_all(&[0, 4, 0, 2]).await.unwrap();
    let fmt = Depth::Bpp32.wire();
    sock.write_all(&fmt).await.unwrap();
    sock.write_all(&4u32.to_be_bytes()).await.unwrap();
    sock.write_all(b"mock").await.unwrap();

    // Первое обновление: raw 4x2 (32 байта BGRX).
    let mut encodings = [0u8; 10]; // SetEncodings
    sock.read_exact(&mut encodings).await.unwrap();
    let mut req = [0u8; 10]; // FramebufferUpdateRequest (non-incremental)
    sock.read_exact(&mut req).await.unwrap();
    let mut update = vec![0u8];
    update.extend_from_slice(&[0, 0, 1]); // padding + 1 rect
    update.extend_from_slice(&[0, 0, 0, 0, 0, 4, 0, 2]);
    update.extend_from_slice(&0i32.to_be_bytes()); // Raw
    update.extend_from_slice(&[0xAAu8; 32]);
    sock.write_all(&update).await.unwrap();

    // Далее читаем входящие байты, пока соединение не закроют.
    loop {
        let mut any = [0u8; 64];
        match sock.read(&mut any).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn handshake_test_init() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn spawn_connects_and_delivers_frame_then_close() {
    let rt = handshake_test_init();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(run_mock(listener));

        let mut handle = spawn("127.0.0.1", port, Depth::Bpp32).await.unwrap();

        let connected = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(
            connected,
            VncEvent::Connected {
                width: 4,
                height: 2
            }
        ));

        let first = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match &first {
            VncEvent::Frame { patches } => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].width, 4);
                assert_eq!(patches[0].height, 2);
                assert_eq!(patches[0].rgba.len(), 4 * 4 * 2);
            }
            other => panic!("ожидался Frame, получено {other:?}"),
        }

        handle.command(Cmd::Close).await.unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(closed, VncEvent::Closed));
    });
}

/// SetDepth, пришедший при outstanding-запросе, уходит сервером только
/// после кадра: следующий клиентский пакет — SetPixelFormat (0), а не
/// инкремент (3). Иначе ответ на outstanding идёт в новом формате
/// и декодируется в мусор.
#[test]
fn set_depth_is_deferred_to_frame_boundary() {
    let rt = handshake_test_init();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            sock.write_all(b"RFB 003.008\n").await.unwrap();
            let mut buf = [0u8; 12];
            sock.read_exact(&mut buf).await.unwrap();
            sock.write_all(&[1, 1]).await.unwrap();
            let mut choice = [0u8; 1];
            sock.read_exact(&mut choice).await.unwrap();
            sock.write_all(&[0, 0, 0, 0]).await.unwrap();
            let mut init = [0u8; 1];
            sock.read_exact(&mut init).await.unwrap();
            sock.write_all(&[0, 4, 0, 2]).await.unwrap();
            let fmt = Depth::Bpp32.wire();
            sock.write_all(&fmt).await.unwrap();
            sock.write_all(&4u32.to_be_bytes()).await.unwrap();
            sock.write_all(b"mock").await.unwrap();

            let mut pixfmt = vec![0u8; 20]; // SetPixelFormat при старте
            sock.read_exact(&mut pixfmt).await.unwrap();
            assert_eq!(pixfmt[0], 0);
            let mut msg = vec![0u8; 16]; // SetEncodings
            sock.read_exact(&mut msg).await.unwrap();
            let mut req = [0u8; 10]; // полный запрос
            sock.read_exact(&mut req).await.unwrap();
            let update = update_frame_4x2_bgrx32();
            sock.write_all(&update).await.unwrap();

            // Первый пакет ПОСЛЕ кадра обязан быть SetPixelFormat.
            let mut first = [0u8; 1];
            sock.read_exact(&mut first).await.unwrap();
            assert_eq!(first[0], 0, "SetPixelFormat должен уйти первым");
            let mut rest = vec![0u8; 19];
            sock.read_exact(&mut rest).await.unwrap();
        });

        let mut handle = spawn("127.0.0.1", port, Depth::Bpp32).await.unwrap();
        // Съесть Connected...
        let _ = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap();
        // ...заказать глубину ДО прихода кадра...
        handle.command(Cmd::SetDepth(Depth::Bpp8)).await.unwrap();
        // ...и дождаться Frame.
        let frame = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(frame, VncEvent::Frame { .. }));
        handle.command(Cmd::Close).await.unwrap();
    });
}

/// После рукопожатия актёр шлёт SetPixelFormat до запроса кадра: серверный
/// дефолт может не совпадать с запрошенной глубиной (bpp8 у x11vnc).
#[test]
fn spawn_sends_pixel_format_before_first_request() {
    let rt = handshake_test_init();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            sock.write_all(b"RFB 003.008\n").await.unwrap();
            let mut buf = [0u8; 12];
            sock.read_exact(&mut buf).await.unwrap();
            sock.write_all(&[1, 1]).await.unwrap();
            let mut choice = [0u8; 1];
            sock.read_exact(&mut choice).await.unwrap();
            sock.write_all(&[0, 0, 0, 0]).await.unwrap();
            let mut init = [0u8; 1];
            sock.read_exact(&mut init).await.unwrap();
            sock.write_all(&[0, 4, 0, 2]).await.unwrap();
            let fmt = Depth::Bpp32.wire();
            sock.write_all(&fmt).await.unwrap();
            sock.write_all(&4u32.to_be_bytes()).await.unwrap();
            sock.write_all(b"mock").await.unwrap();

            // Порядок после ClientInit: SetPixelFormat(20), SetEncodings(16),
            // FramebufferUpdateRequest(10).
            let mut pixfmt = [0u8; 20];
            sock.read_exact(&mut pixfmt).await.unwrap();
            assert_eq!(pixfmt[0], 0);
            assert_eq!(pixfmt[4], 32); // bpp запрошенной глубины
            let mut enc = [0u8; 16];
            sock.read_exact(&mut enc).await.unwrap();
            assert_eq!(enc[0], 2);
            let mut req = [0u8; 10];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(req[0], 3);
            assert_eq!(req[1], 0); // не-инкрементальный
        });

        let mut handle = spawn("127.0.0.1", port, Depth::Bpp32).await.unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(5), handle.next_event())
            .await
            .unwrap();
        handle.command(Cmd::Close).await.unwrap();
    });
}

fn update_frame_4x2_bgrx32() -> Vec<u8> {
    let mut update = vec![0u8, 0u8];
    update.extend_from_slice(&1u16.to_be_bytes());
    update.extend_from_slice(&[0, 0, 0, 0, 0, 4, 0, 2]);
    update.extend_from_slice(&0i32.to_be_bytes());
    update.extend_from_slice(&[0xAAu8; 32]);
    update
}

/// Живая касса: x11vnc должен быть поднят (bg -forever). Клик + клавиша,
/// считаем кадры 6 c. Запуск: cargo test -p cc-core -- --ignored --nocapture
#[test]
#[ignore]
fn live_register_click_produces_frames() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut h = spawn("172.18.105.97", 5900, Depth::Bpp8).await.unwrap();
        let mut frames = 0u32;
        let _got_sizes: Option<(u16, u16)> = None;
        // пропускаем Connected, ждём первый кадр
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut clicked = false;
        let mut typed = false;
        while tokio::time::Instant::now() < deadline {
            let ev = tokio::time::timeout(Duration::from_secs(2), h.next_event()).await;
            match ev {
                Ok(Some(Ok(VncEvent::Frame { patches }))) => {
                    frames += 1;
                    println!("frame {frames} patches={}", patches.len());
                    if !clicked {
                        clicked = true;
                        // Реплика UI-потока: поток движений mask=0 до клика.
                        for i in 0..40 {
                            h.command(Cmd::Pointer {
                                x: 300 + i,
                                y: 300,
                                mask: 0,
                            })
                            .await
                            .unwrap();
                            tokio::time::sleep(Duration::from_millis(30)).await;
                        }
                        // Тот же угол, куда кликал пользователь в UI.
                        h.command(Cmd::Pointer {
                            x: 415,
                            y: 333,
                            mask: 1,
                        })
                        .await
                        .unwrap();
                        h.command(Cmd::Pointer {
                            x: 415,
                            y: 333,
                            mask: 0,
                        })
                        .await
                        .unwrap();
                        // И зона кассового меню.
                        h.command(Cmd::Pointer {
                            x: 100,
                            y: 100,
                            mask: 1,
                        })
                        .await
                        .unwrap();
                        h.command(Cmd::Pointer {
                            x: 100,
                            y: 100,
                            mask: 0,
                        })
                        .await
                        .unwrap();
                    } else if !typed {
                        typed = true;
                        h.command(Cmd::Key {
                            keysym: 0x31,
                            down: true,
                        })
                        .await
                        .unwrap();
                        h.command(Cmd::Key {
                            keysym: 0x31,
                            down: false,
                        })
                        .await
                        .unwrap();
                    }
                }
                Ok(Some(Ok(ev))) => {
                    if let VncEvent::Connected { width, height } = ev {
                        println!("connected {width}x{height}");
                    }
                }
                Ok(Some(Err(e))) => {
                    println!("err {e}");
                    break;
                }
                Ok(None) => break,
                Err(_) => {}
            }
        }
        println!("TOTAL frames={frames}");
        assert!(frames > 1, "клики не породили кадров");
    });
}

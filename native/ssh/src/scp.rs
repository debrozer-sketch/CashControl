//! SCP-1 протокол (кусочек 8): перенос файлов через `scp -t/-f`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::client;
use russh::ChannelMsg;

use crate::session::{Shared, SshError};

/// Заголовок файла из source-режима: `C<mode-octal> <size> <name>`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScpHeader {
    pub mode: u32,
    pub size: u64,
    pub name: String,
}

impl ScpHeader {
    /// C-строка → заголовок. D (каталог) и мусор — None (файлы только:
    /// каталоги FM разливает по одному сам, паритет использованию
    /// asyncssh.scp в _3).
    pub fn parse(line: &str) -> Option<ScpHeader> {
        let rest = line.strip_prefix('C')?;
        let mut parts = rest.splitn(3, ' ');
        let mode = u32::from_str_radix(parts.next()?, 8).ok()?;
        let size = parts.next()?.parse::<u64>().ok()?;
        let name = parts.next()?.to_string();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || mode == 0
            || mode > 0o7777
        {
            return None;
        }
        Some(ScpHeader { mode, size, name })
    }
}

/// Построение команд и разбор байтов подтверждений.
pub struct ScpWire;

impl ScpWire {
    fn quote(path: &str) -> String {
        // shlex.quote: безопасные символы как есть, остальное в
        // одинарных кавычках с '\''-эскейпом (паритет _3: урок
        // «ambiguous target» на TinyCore).
        let safe = path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
        if safe {
            return path.to_string();
        }
        format!("'{}'", path.replace('\'', r"'\''"))
    }

    pub fn sink_command(remote: &str, preserve: bool) -> String {
        let p = Self::quote(remote);
        if preserve {
            format!("scp -p -t {p}")
        } else {
            format!("scp -t {p}")
        }
    }

    pub fn source_command(remote: &str, preserve: bool) -> String {
        let p = Self::quote(remote);
        if preserve {
            format!("scp -p -f {p}")
        } else {
            format!("scp -f {p}")
        }
    }

    /// T-команда preserve: `T<mtime> 0 <atime> 0`.
    pub fn times_command(mtime: i64, atime: i64) -> String {
        format!("T{mtime} 0 {atime} 0")
    }

    /// C-команда загрузки: `C0<mode-octal> <size> <name>`. Имя — как
    /// есть: сервер парсит C-строку как данные (name = хвост после
    /// второго пробела), кавычки попали бы в имя файла.
    pub fn put_command(mode: u32, size: u64, name: &str) -> String {
        format!("C{mode:04o} {size} {name}")
    }

    /// Смысл байта-подтверждения: None — ок, Some("warning") —
    /// продолжаем, Some("fatal") — прерываем (протокол SCP-1).
    pub fn ack_meaning(byte: u8) -> Option<String> {
        match byte {
            0x00 => None,
            0x01 => Some("warning".into()),
            _ => Some("fatal".into()),
        }
    }
}

const CHUNK: usize = 8192;

/// Дедлайн шага протокола: сервер обязан отвечать на каждую команду.
/// Бесконечное ожидание в read_ack вешало тесты и переносы навсегда.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);

fn dbg(msg: &str) {
    if std::env::var_os("CC4_SCP_DEBUG").is_some() {
        eprintln!("[scp] {msg}");
    }
}

/// Переносы поверх этой сессии. Каждый вызов открывает свой канал;
/// параллельные переносы одной сессии запрещены протоколом dropbear —
/// сериализация на Python-стороне (transfer_section).
pub(crate) struct ScpTransfer<'a> {
    shared: &'a Arc<Shared>,
}

type Channel = russh::Channel<client::Msg>;

impl<'a> ScpTransfer<'a> {
    pub(crate) fn new(shared: &'a Arc<Shared>) -> Self {
        Self { shared }
    }

    async fn open_channel(&self, command: &str) -> Result<Channel, SshError> {
        let handle = self
            .shared
            .handle
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| SshError::Disconnected("нет соединения".into()))?
            .clone();
        let channel = handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        Ok(channel)
    }

    /// Первое подтверждение от удалённого scp: 0x00 или строка ошибки.
    /// `pre` — байты, уже вычитанные из потока (хвост тела с ack).
    async fn read_ack(&self, channel: &mut Channel) -> Result<(), SshError> {
        self.read_ack_from(channel, &[]).await
    }

    async fn read_ack_from(&self, channel: &mut Channel, pre: &[u8]) -> Result<(), SshError> {
        if !pre.is_empty() {
            let code = pre[0];
            let msg = String::from_utf8_lossy(&pre[1..]);
            let msg = msg.trim_end_matches(['\r', '\n']);
            return match ScpWire::ack_meaning(code) {
                None => Ok(()),
                Some(level) => Err(SshError::Transport(format!("scp: {level}: {msg}"))),
            };
        }
        loop {
            let msg = tokio::time::timeout(STEP_TIMEOUT, channel.wait())
                .await
                .map_err(|_| SshError::Transport("scp: сервер не подтвердил шаг".into()))?;
            match msg {
                Some(ChannelMsg::Data { ref data }) if !data.is_empty() => {
                    let code = data[0];
                    let msg = String::from_utf8_lossy(&data[1..]);
                    let msg = msg.trim_end_matches(['\r', '\n']);
                    return match ScpWire::ack_meaning(code) {
                        None => Ok(()),
                        Some(level) => Err(SshError::Transport(format!("scp: {level}: {msg}"))),
                    };
                }
                Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                    // stderr удалённого scp: не подтверждение, копим
                    // в текст ошибки, если упадём позже.
                    let _ = String::from_utf8_lossy(data).to_string();
                }
                Some(ChannelMsg::Eof) => continue,
                Some(ChannelMsg::Close) | None => {
                    return Err(SshError::Disconnected("scp-канал закрыт сервером".into()))
                }
                Some(_) => continue,
            }
        }
    }

    /// Загрузка файла на кассу. preserve — время/права (T-команда,
    /// режим из локального файла).
    pub async fn upload(&self, local: &Path, remote: &str, preserve: bool) -> Result<(), SshError> {
        let meta = tokio::fs::metadata(local)
            .await
            .map_err(|e| SshError::Transport(format!("локальный файл: {e}")))?;
        let size = meta.len();
        let mode = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o7777
            }
            #[cfg(not(unix))]
            {
                let _ = &meta;
                0o644
            }
        };
        let name = local
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".into());

        dbg("upload: открываем канал");
        let mut channel = self
            .open_channel(&ScpWire::sink_command(remote, preserve))
            .await?;
        dbg("upload: ждём приветствие");
        self.read_ack(&mut channel).await?;
        dbg("upload: приветствие ok");

        if preserve {
            let (mtime, atime) = file_times(local).await;
            // SCP-команды — строки, терминированные \n (как рамка shell:
            // без него сервер молчит до таймаута).
            channel
                .data(format!("{}\n", ScpWire::times_command(mtime, atime)).as_bytes())
                .await?;
            self.read_ack(&mut channel).await?;
            dbg("upload: T ok");
        }

        let cmd = format!("{}\n", ScpWire::put_command(mode, size, &name));
        dbg(&format!("upload: {}", cmd.trim_end()));
        channel.data(cmd.as_bytes()).await?;
        self.read_ack(&mut channel).await?;
        dbg("upload: C ok");

        // Тело файла порциями; асинхронное чтение локального файла.
        use tokio::io::AsyncReadExt;
        let mut file = tokio::fs::File::open(local)
            .await
            .map_err(|e| SshError::Transport(format!("локальный файл: {e}")))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| SshError::Transport(format!("локальный файл: {e}")))?;
            if n == 0 {
                break;
            }
            channel.data(&buf[..n]).await?;
        }
        dbg("upload: тело отправлено, финальный 0x00");
        channel.data(std::io::Cursor::new([0u8])).await?;
        self.read_ack(&mut channel).await?;
        dbg("upload: финальное подтверждение ok");
        let _ = channel.close().await;
        Ok(())
    }

    /// Скачивание файла с кассы. Имя берём из заголовка сервера,
    /// сохраняем в <local_dir>/<remote-name>, если local — каталог.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        preserve: bool,
    ) -> Result<PathBuf, SshError> {
        dbg("download: открываем канал");
        let mut channel = self
            .open_channel(&ScpWire::source_command(remote, preserve))
            .await?;
        // Рукопожатие source-режима: клиент первым шлёт 0x00, после
        // чего сервер начинает слать T/C-строки.
        channel.data(std::io::Cursor::new([0u8])).await?;

        // Ждём T-строку (preserve) и/или C-заголовок, отвечая 0x00.
        // Время скачивания не применяем (filetime-крейт не тащим),
        // но T-строку подтвердить обязаны — протокол.
        let mut header: Option<ScpHeader> = None;
        while header.is_none() {
            let msg = tokio::time::timeout(STEP_TIMEOUT, channel.wait())
                .await
                .map_err(|_| SshError::Transport("scp: сервер не прислал заголовок".into()))?;
            match msg {
                Some(ChannelMsg::Data { ref data }) => {
                    let line = String::from_utf8_lossy(data);
                    let line = line.trim_end_matches(['\r', '\n']);
                    dbg(&format!("download: строка «{line}»"));
                    if line.starts_with('T') {
                        channel.data(std::io::Cursor::new([0u8])).await?;
                    } else if let Some(h) = ScpHeader::parse(line) {
                        header = Some(h);
                        channel.data(std::io::Cursor::new([0u8])).await?;
                    } else if line.starts_with("scp:") || line.starts_with('\\') {
                        return Err(SshError::Transport(format!("scp: {line}")));
                    }
                }
                Some(ChannelMsg::Eof) => continue,
                Some(ChannelMsg::Close) | None => {
                    return Err(SshError::Disconnected("scp-канал закрыт сервером".into()))
                }
                Some(_) => continue,
            }
        }
        let header = header.expect("заголовок найден в цикле");

        // Тело: ровно size байт.
        use tokio::io::AsyncWriteExt;
        let target = if local.is_dir() {
            local.join(&header.name)
        } else {
            local.to_path_buf()
        };
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SshError::Transport(format!("локальный путь: {e}")))?;
        }
        let mut file = tokio::fs::File::create(&target)
            .await
            .map_err(|e| SshError::Transport(format!("локальный файл: {e}")))?;
        let mut remaining = header.size;
        let mut leftover: Vec<u8> = Vec::new();
        dbg(&format!("download: читаем тело {} байт", remaining));
        while remaining > 0 {
            let msg = tokio::time::timeout(STEP_TIMEOUT, channel.wait())
                .await
                .map_err(|_| SshError::Transport("scp: тело файла не пришло".into()))?;
            match msg {
                Some(ChannelMsg::Data { ref data }) => {
                    let take = (data.len() as u64).min(remaining) as usize;
                    file.write_all(&data[..take])
                        .await
                        .map_err(|e| SshError::Transport(format!("локальный файл: {e}")))?;
                    remaining -= take as u64;
                    if take < data.len() {
                        // В одном пакете мог приехать хвост тела вместе
                        // со следующей командой (0x00-ack): лишнее — в
                        // остаток, read_ack прочитает его первым.
                        leftover.extend_from_slice(&data[take..]);
                    }
                }
                Some(ChannelMsg::Eof) => continue,
                Some(ChannelMsg::Close) | None => {
                    return Err(SshError::Disconnected(
                        "scp-канал закрыт сервером посреди файла".into(),
                    ))
                }
                Some(_) => continue,
            }
        }
        // Хвостовое подтверждение: сервер шлёт 0x00 (возможно — в том
        // же пакете, что хвост тела), мы отвечаем 0x00.
        self.read_ack_from(&mut channel, &leftover).await?;
        channel.data(std::io::Cursor::new([0u8])).await?;
        dbg("download: готово");
        let _ = channel.close().await;

        if preserve {
            // set_times по mtime/atime на Windows требует filetime-крейт
            // — не тащим: время чуть собьётся, допустимо (права на unix
            // ставятся из заголовка).
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = tokio::fs::set_permissions(
                    &target,
                    std::fs::Permissions::from_mode(header.mode),
                )
                .await;
            }
        }
        Ok(target)
    }
}

async fn file_times(path: &Path) -> (i64, i64) {
    match tokio::fs::metadata(path).await {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let atime = meta
                .accessed()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            (mtime, atime)
        }
        Err(_) => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::ScpHeader;

    #[test]
    fn rejects_traversal_names() {
        assert!(ScpHeader::parse("C0644 1 ../evil").is_none());
        assert!(ScpHeader::parse("C0644 1 /etc/passwd").is_none());
        assert!(ScpHeader::parse("C0644 1 sub\\evil").is_none());
        let ok = ScpHeader::parse("C0644 1 file.txt").unwrap();
        assert_eq!(ok.name, "file.txt");
    }
}

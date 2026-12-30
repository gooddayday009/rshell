use crate::config::{AuthMethod, Config, KeepAlive, Profile, Trust};
#[cfg(any(windows, target_os = "macos"))]
use crate::user_keys::load as load_secret_key;
use anyhow::{Context, Result, bail};
#[cfg(not(any(windows, target_os = "macos")))]
use russh::keys::load_secret_key;
use russh::{
    ChannelMsg, Disconnect, MethodKind, Preferred, cipher, client, kex,
    keys::{Algorithm, EcdsaCurve, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
    mac,
};
use std::{
    borrow::Cow,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

pub use crate::connection::{Command, Connection, Event, Terminal};

// Only workers own the transport. Finished tabs hold weak references.
pub(crate) struct SharedSession(
    pub(crate) Arc<client::Handle<Handler>>,
    KeepAlive,
    Arc<Mutex<tokio::time::Instant>>,
    tokio::runtime::Handle,
    Option<String>, // Login line for each interactive shell on this transport.
);

// Track actual encrypted transport traffic, including other channels and SSH keepalives.
struct ActivityStream {
    stream: tokio::net::TcpStream,
    activity: Arc<Mutex<tokio::time::Instant>>,
}
impl tokio::io::AsyncRead for ActivityStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = std::pin::Pin::new(&mut self.stream).poll_read(cx, buf);
        if buf.filled().len() > before {
            *self.activity.lock().unwrap() = tokio::time::Instant::now();
        }
        result
    }
}
impl tokio::io::AsyncWrite for ActivityStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let result = std::pin::Pin::new(&mut self.stream).poll_write(cx, buf);
        if matches!(result, std::task::Poll::Ready(Ok(n)) if n > 0) {
            *self.activity.lock().unwrap() = tokio::time::Instant::now();
        }
        result
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

async fn wait_for_idle(session: &SharedSession) {
    if !session.1.idle_enabled {
        std::future::pending::<()>().await;
    }
    let interval = Duration::from_secs(session.1.idle_interval_secs);
    loop {
        let deadline = *session.2.lock().unwrap() + interval;
        tokio::time::sleep_until(deadline).await;
        let mut last = session.2.lock().unwrap();
        if last.elapsed() >= interval {
            // Reserve this tick across channels sharing the same transport.
            *last = tokio::time::Instant::now();
            return;
        }
    }
}
impl Drop for SharedSession {
    fn drop(&mut self) {
        let session = self.0.clone();
        self.3.spawn(async move {
            let _ = session
                .disconnect(Disconnect::ByApplication, "RShell disconnected", "en")
                .await;
        });
    }
}
struct ChannelCleanup {
    writer: Arc<russh::ChannelWriteHalf<client::Msg>>,
    session: Arc<SharedSession>,
}
impl Drop for ChannelCleanup {
    fn drop(&mut self) {
        let writer = self.writer.clone();
        let session = self.session.clone();
        self.session.3.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), writer.close()).await;
            drop(session);
        });
    }
}

pub fn duplicate_channel(
    runtime: &tokio::runtime::Handle,
    source: &Connection,
    terminal: impl Terminal,
) -> Result<Connection> {
    let session = source
        .ssh_session
        .lock()
        .unwrap()
        .upgrade()
        .context("SSH 连接已经结束，无法复制渠道")?;
    let (commands, rx) = mpsc::channel(64);
    let (tx, events) = mpsc::channel(16);
    let (cancel, mut cancelled) = watch::channel(false);
    let ssh_session = Arc::new(Mutex::new(Arc::downgrade(&session)));
    let published = ssh_session.clone();
    runtime.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => Ok(()),
            result = run_channel(session, terminal, rx, tx.clone()) => result,
        };
        *published.lock().unwrap() = Weak::new();
        let _ = tx
            .send(Event::Finished(result.map_err(|e| format!("{e:#}"))))
            .await;
    });
    Ok(Connection {
        commands,
        events,
        cancel,
        ssh_session,
    })
}

pub(crate) struct Handler {
    profile: Profile,
    config: Config,
    events: mpsc::Sender<Event>,
    forwarded: mpsc::Sender<crate::tunnel::Forwarded>,
}

impl client::Handler for Handler {
    type Error = anyhow::Error;

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<()> {
        // Reject when full/closed; never block SSH protocol processing on a TCP connection.
        let _ = self.forwarded.try_send(crate::tunnel::Forwarded {
            channel,
            address: connected_address.into(),
            port: connected_port,
            reply,
        });
        Ok(())
    }

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        if key.certificate().is_some() {
            bail!("首版暂不支持主机证书，请使用普通 SSH 主机密钥");
        }
        let public = key.public_key();
        let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
        match self
            .config
            .trust(&self.profile.host, self.profile.port, &fingerprint)
        {
            Trust::Trusted => Ok(true),
            Trust::Unknown | Trust::Changed => {
                let (tx, rx) = oneshot::channel();
                self.events
                    .send(Event::HostKey {
                        fingerprint,
                        algorithm: public.algorithm().to_string(),
                        public_key: public.to_openssh()?,
                        reply: tx,
                    })
                    .await?;
                Ok(tokio::time::timeout(Duration::from_secs(90), rx)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(false))
            }
        }
    }
}

pub fn connect(
    runtime: &tokio::runtime::Handle,
    profile: Profile,
    secret: String,
    config: Config,
    terminal: impl Terminal,
) -> Connection {
    let (commands, rx) = mpsc::channel(64);
    let (events_tx, events) = mpsc::channel(16);
    let (cancel, mut cancelled) = watch::channel(false);
    let ssh_session = Arc::new(Mutex::new(Weak::new()));
    let published = ssh_session.clone();
    runtime.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = cancelled.changed() => Ok(()),
            result = run(profile, Zeroizing::new(secret), config, terminal, rx, events_tx.clone(), published.clone()) => result,
        };
        *published.lock().unwrap() = Weak::new();
        let _ = events_tx.send(Event::Finished(result.map_err(|e| format!("{e:#}")))).await;
    });
    Connection {
        commands,
        events,
        cancel,
        ssh_session,
    }
}

async fn run(
    profile: Profile,
    secret: Zeroizing<String>,
    config: Config,
    mut terminal: impl Terminal,
    commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    published: Arc<Mutex<Weak<SharedSession>>>,
) -> Result<()> {
    let (session, incoming) = authenticate(&profile, secret, config, events.clone(), |line| {
        terminal.diagnostic(line)
    })
    .await?;
    *published.lock().unwrap() = Arc::downgrade(&session);
    if !profile.tunnel_only && !profile.tunnels.iter().any(|r| r.enabled) {
        return run_channel(session, terminal, commands, events).await;
    }
    let mut tunnels =
        crate::tunnel::Tunnels::start(session.clone(), profile.tunnels, incoming, &events).await?;
    if profile.tunnel_only {
        events.send(Event::Connected).await?;
        tunnels.run(&events).await
    } else {
        tokio::select! {
            biased;
            result = run_channel(session, terminal, commands, events.clone()) => result,
            result = tunnels.run(&events) => result,
        }
    }
}

// Keep modern algorithms first; legacy SHA-1 / CBC / ssh-rsa entries sit at the tail
// so they are only negotiated when a device supports none of the modern algorithms.
const CLIENT_PREFERRED: Preferred = Preferred {
    kex: Cow::Borrowed(&[
        kex::MLKEM768X25519_SHA256,
        kex::CURVE25519,
        kex::CURVE25519_PRE_RFC_8731,
        kex::DH_GEX_SHA256,
        kex::DH_G18_SHA512,
        kex::DH_G17_SHA512,
        kex::DH_G16_SHA512,
        kex::DH_G15_SHA512,
        kex::DH_G14_SHA256,
        kex::ECDH_SHA2_NISTP256,
        kex::ECDH_SHA2_NISTP384,
        kex::ECDH_SHA2_NISTP521,
        kex::DH_G14_SHA1,
        kex::DH_GEX_SHA1,
        kex::EXTENSION_SUPPORT_AS_CLIENT,
        kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    ]),
    host_key_certificates: Cow::Borrowed(&[]),
    key: Cow::Borrowed(&[
        Algorithm::Ed25519,
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        },
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP521,
        },
        Algorithm::Rsa {
            hash: Some(HashAlg::Sha512),
        },
        Algorithm::Rsa {
            hash: Some(HashAlg::Sha256),
        },
        Algorithm::Rsa { hash: None },
    ]),
    cipher: Cow::Borrowed(&[
        cipher::CHACHA20_POLY1305,
        cipher::AES_256_GCM,
        cipher::AES_128_GCM,
        cipher::AES_256_CTR,
        cipher::AES_192_CTR,
        cipher::AES_128_CTR,
        cipher::AES_256_CBC,
        cipher::AES_192_CBC,
        cipher::AES_128_CBC,
    ]),
    mac: Cow::Borrowed(&[
        mac::HMAC_SHA512_ETM,
        mac::HMAC_SHA256_ETM,
        mac::HMAC_SHA512,
        mac::HMAC_SHA256,
        mac::HMAC_SHA1_ETM,
        mac::HMAC_SHA1,
    ]),
    compression: Preferred::DEFAULT.compression,
};

fn client_gex_params() -> Result<client::GexParams> {
    // Allow 2048-bit DH GEX moduli used by legacy group-exchange-sha1 devices
    // while requesting 3072 bits by default for modern servers.
    client::GexParams::new(2048, 3072, 8192).context("构建 SSH DH GEX 参数失败")
}

pub(crate) async fn authenticate(
    profile: &Profile,
    secret: Zeroizing<String>,
    config: Config,
    events: mpsc::Sender<Event>,
    mut report: impl FnMut(&str) + Send,
) -> Result<(Arc<SharedSession>, mpsc::Receiver<crate::tunnel::Forwarded>)> {
    profile.validate()?;
    events
        .send(Event::Status("连接中 / 校验主机身份".into()))
        .await?;
    let keep_alive = config.effective_keep_alive(profile).clone();
    keep_alive.validate()?;
    let ssh_config = Arc::new(client::Config {
        preferred: CLIENT_PREFERRED,
        gex: client_gex_params()?,
        keepalive_interval: keep_alive
            .ssh_enabled
            .then(|| Duration::from_secs(keep_alive.ssh_interval_secs)),
        keepalive_max: 3,
        channel_buffer_size: 32,
        ..Default::default()
    });
    let (forwarded, incoming) = mpsc::channel(64);
    let handler = Handler {
        profile: profile.clone(),
        config,
        events: events.clone(),
        forwarded,
    };
    let stream =
        crate::connection::connect_tcp("SSH", &profile.host, profile.port, &mut report).await?;
    socket2::SockRef::from(&stream)
        .set_keepalive(keep_alive.tcp_enabled)
        .context("设置 TCP 保持活动失败")?;
    let activity = Arc::new(Mutex::new(tokio::time::Instant::now()));
    let stream = ActivityStream {
        stream,
        activity: activity.clone(),
    };
    let mut session = tokio::time::timeout(
        Duration::from_secs(110),
        client::connect_stream(ssh_config, stream, handler),
    )
    .await
    .context("SSH 握手或指纹确认超时")?
    .context("SSH 握手或主机密钥校验失败")?;
    report("SSH 握手完成，正在认证");
    events.send(Event::Status("认证中".into())).await?;
    let auth = tokio::time::timeout(Duration::from_secs(30), async {
        match profile.auth {
            AuthMethod::Password => session
                .authenticate_password(&profile.username, secret.as_str())
                .await
                .map_err(anyhow::Error::from),
            AuthMethod::PrivateKey => {
                let key_path = profile.key_path.clone();
                let key = tokio::task::spawn_blocking(move || {
                    load_secret_key(
                        key_path,
                        if secret.is_empty() {
                            None
                        } else {
                            Some(secret.as_str())
                        },
                    )
                })
                .await?
                .context("读取或解密私钥失败")?;
                let hash = session.best_supported_rsa_hash().await?.flatten();
                Ok(session
                    .authenticate_publickey(
                        &profile.username,
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await?)
            }
        }
    })
    .await
    .context("SSH 认证超时")?
    .context("SSH 认证失败")?;
    if let client::AuthResult::Failure {
        remaining_methods,
        partial_success,
    } = auth
    {
        if remaining_methods.contains(&MethodKind::KeyboardInteractive)
            && (partial_success || profile.auth == AuthMethod::Password)
        {
            tokio::time::timeout(
                Duration::from_secs(300),
                authenticate_interactive(&mut session, &profile.username, &events),
            )
            .await
            .context("SSH 交互式认证超时")?
            .context("SSH 交互式认证失败")?;
        } else if partial_success {
            bail!("SSH 第一阶段认证已通过，但服务器要求其他认证方式");
        } else {
            bail!("认证失败：请检查用户名、密码或私钥");
        }
    }

    let session = Arc::new(SharedSession(
        Arc::new(session),
        keep_alive,
        activity,
        tokio::runtime::Handle::current(),
        profile
            .login_command_enabled
            .then(|| format!("{}\r", profile.login_command)),
    ));
    Ok((session, incoming))
}

async fn authenticate_interactive(
    session: &mut client::Handle<Handler>,
    username: &str,
    events: &mpsc::Sender<Event>,
) -> Result<()> {
    use client::KeyboardInteractiveAuthResponse::{Failure, InfoRequest, Success};
    let network_timeout = Duration::from_secs(30);
    let mut response = None;
    let mut retry = false;
    let mut code_submitted = false;
    let mut answered_rounds = 0;
    let mut empty_rounds = 0u8;
    loop {
        let challenge = match response.take() {
            Some(response) => response,
            None => tokio::time::timeout(
                network_timeout,
                session.authenticate_keyboard_interactive_start(username, None::<String>),
            )
            .await
            .context("等待 SSH 认证挑战超时")?
            .context("无法开始 SSH 交互式认证")?,
        };
        let (name, instructions, prompts) = match challenge {
            Success => return Ok(()),
            Failure {
                partial_success: true,
                ..
            } => {
                bail!("SSH 交互式验证已通过，但服务器要求继续认证")
            }
            Failure {
                remaining_methods, ..
            } if code_submitted && remaining_methods.contains(&MethodKind::KeyboardInteractive) => {
                // Request a fresh challenge only after a user-supplied MFA code.
                // The enclosing timeout covers all attempts, including retries.
                code_submitted = false;
                retry = true;
                continue;
            }
            Failure { .. } => {
                bail!("服务器拒绝认证，已提交 {answered_rounds} 轮应答")
            }
            InfoRequest {
                name,
                instructions,
                prompts,
            } => (name, instructions, prompts),
        };
        let count = prompts.len();
        anyhow::ensure!(count <= 32, "SSH 认证挑战包含过多输入项");
        let responses = if count == 0 && name.is_empty() && instructions.is_empty() {
            empty_rounds = empty_rounds.saturating_add(1);
            anyhow::ensure!(empty_rounds <= 8, "SSH 服务器连续发送过多空认证挑战");
            Vec::new()
        } else {
            empty_rounds = 0;
            if count > 0 {
                code_submitted = instructions.trim() == "Please Enter MFA Code."
                    && count == 1
                    && prompts[0].prompt.trim().starts_with('[')
                    && prompts[0].prompt.trim().ends_with(" Code]:");
            }
            let (reply, answers) = oneshot::channel();
            events
                .send(Event::AuthChallenge {
                    retry: std::mem::take(&mut retry),
                    name,
                    instructions,
                    prompts,
                    reply,
                })
                .await?;
            let answers = tokio::time::timeout(Duration::from_secs(120), answers)
                .await
                .context("等待输入 SSH 验证信息超时")?
                .context("已取消 SSH 交互式认证")?;
            anyhow::ensure!(
                answers.len() == count && answers.iter().all(|answer| answer.len() <= 4096),
                "SSH 认证应答格式或长度无效"
            );
            answers
                .into_iter()
                .map(|mut answer| std::mem::take(&mut *answer))
                .collect()
        };
        if count > 0 {
            answered_rounds += 1;
        }
        events
            .send(Event::Status("等待服务器确认 SSH 认证".into()))
            .await?;
        response = Some(
            tokio::time::timeout(
                network_timeout,
                session.authenticate_keyboard_interactive_respond(responses),
            )
            .await
            .with_context(|| format!("等待 SSH 认证结果超时，已提交 {answered_rounds} 轮应答"))?
            .with_context(|| format!("读取 SSH 认证结果失败，已提交 {answered_rounds} 轮应答"))?,
        );
    }
}

async fn run_channel(
    session: Arc<SharedSession>,
    mut terminal: impl Terminal,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
) -> Result<()> {
    events
        .send(Event::Status("SSH 认证已通过，正在打开终端".into()))
        .await?;
    let channel = tokio::time::timeout(Duration::from_secs(15), session.0.channel_open_session())
        .await
        .context("SSH 认证已通过，但打开会话通道超时")?
        .context("SSH 认证已通过，但无法打开会话通道")?;
    let (mut reader, writer) = channel.split();
    let writer = Arc::new(writer);
    let _cleanup = ChannelCleanup {
        writer: writer.clone(),
        session: session.clone(),
    };
    writer
        .request_pty(true, "xterm-256color", 80, 24, 0, 0, &[])
        .await
        .context("SSH 认证已通过，但无法发送 PTY 请求")?;
    await_success(&mut reader)
        .await
        .context("SSH 认证已通过，但 PTY 请求未获确认")?;
    writer
        .request_shell(true)
        .await
        .context("SSH 认证已通过，但无法发送 Shell 请求")?;
    await_success(&mut reader)
        .await
        .context("SSH 认证已通过，但交互 Shell 请求未获确认")?;
    if let Some(line) = &session.4 {
        writer
            .data_bytes(line.as_bytes().to_vec())
            .await
            .context("发送登录命令失败")?;
    }
    events.send(Event::Connected).await?;
    let (write_tx, mut write_rx) = mpsc::channel::<Command>(64);
    let writing = async {
        while let Some(cmd) = write_rx.recv().await {
            match cmd {
                Command::Input(bytes) => writer.data_bytes(bytes).await?,
                Command::Resize { cols, rows } => {
                    writer.window_change(cols as u32, rows as u32, 0, 0).await?
                }
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    tokio::pin!(writing);
    let mut detector = crate::zmodem::Detector::default();
    let detection_timeout = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(detection_timeout);
    let mut detection_timer_armed = false;
    let mut remote_exited = false;
    async {
        loop {
            tokio::select! {
                result = &mut writing => { result?; break; }
                _ = &mut detection_timeout, if detection_timer_armed => {
                    let replies = terminal.output(&detector.flush());
                    if !replies.is_empty() { write_tx.try_send(Command::Input(replies)).context("终端回复队列已满")?; }
                }
                _ = wait_for_idle(&session) => {
                    write_tx.try_send(Command::Input(session.1.idle_text.as_bytes().to_vec()))
                        .context("保持活动发送队列已满")?;
                }
                cmd = commands.recv() => {
                    match cmd {
                        Some(Command::Resize { cols, rows }) => {
                            terminal.resize(cols, rows);
                            write_tx.try_send(Command::Resize { cols, rows }).context("发送队列已满，连接已停止以避免尺寸不同步")?;
                        }
                        Some(cmd) => write_tx.try_send(cmd).context("发送队列已满，连接已停止以避免输入丢失")?,
                        None => break,
                    }
                }
                msg = reader.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                            let (plain, transfer) = detector.feed(&data);
                            for chunk in plain.chunks(8192) {
                                let replies = terminal.output(chunk);
                                if !replies.is_empty() { write_tx.try_send(Command::Input(replies)).context("终端回复队列已满")?; }
                                tokio::task::yield_now().await;
                            }
                            if let Some((upload, initial)) = transfer {
                                let result = crate::zmodem::run(upload, initial, &mut reader, &writer, &mut commands, &events, &mut terminal).await;
                                if let Ok(tail) = &result {
                                    let replies = terminal.output(tail);
                                    if !replies.is_empty() { writer.data_bytes(replies).await?; }
                                }
                                if let Err(error) = result {
                                    writer.data_bytes([vec![0x18; 10], vec![8; 10]].concat()).await?;
                                    let _ = events.try_send(Event::Status(format!("ZMODEM：{error:#}")));
                                }
                            }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => {
                            remote_exited = true;
                            let _ = events.try_send(Event::Status(format!("远程进程退出：{exit_status}")));
                        }
                        Some(ChannelMsg::ExitSignal { .. }) => remote_exited = true,
                        Some(ChannelMsg::Close) => break,
                        None if remote_exited => break,
                        None => bail!("SSH 传输意外中断"),
                        _ => {}
                    }
                }
            }
            if detector.has_pending() {
                if !detection_timer_armed {
                    detection_timeout.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(2));
                    detection_timer_armed = true;
                }
            } else {
                detection_timer_armed = false;
            }
        }
        Ok(())
    }.await
}

async fn await_success(channel: &mut russh::ChannelReadHalf) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if request_reply(channel.wait().await)? {
                return Ok(());
            }
        }
    })
    .await
    .context("SSH channel 请求超时")?
}

fn request_reply(message: Option<ChannelMsg>) -> Result<bool> {
    match message {
        Some(ChannelMsg::Success) => Ok(true),
        // OpenSSH can increase its channel window before acknowledging the shell.
        // This is flow control, not the reply to our PTY/shell request.
        Some(ChannelMsg::WindowAdjusted { .. }) => Ok(false),
        Some(ChannelMsg::Failure) => bail!("SSH channel 请求被服务器拒绝"),
        Some(ChannelMsg::Close | ChannelMsg::Eof) | None => {
            bail!("等待 SSH channel 请求响应时连接关闭")
        }
        _ => bail!("SSH channel 请求未成功：收到非预期响应"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_adjustment_is_not_a_shell_rejection() {
        for new_size in [0, 2097152] {
            assert!(!request_reply(Some(ChannelMsg::WindowAdjusted { new_size })).unwrap());
        }
        assert!(request_reply(Some(ChannelMsg::Success)).unwrap());
    }

    #[test]
    fn failed_or_closed_requests_still_fail() {
        for message in [
            Some(ChannelMsg::Failure),
            Some(ChannelMsg::Close),
            Some(ChannelMsg::Eof),
            None,
        ] {
            assert!(request_reply(message).is_err());
        }
    }

    #[test]
    fn client_preferred_keeps_modern_first_and_legacy_fallbacks_last() {
        let kex_names: Vec<&str> = CLIENT_PREFERRED.kex.iter().map(AsRef::as_ref).collect();
        let curve_idx = kex_names
            .iter()
            .position(|&name| name == "curve25519-sha256")
            .unwrap();
        let g14_sha256_idx = kex_names
            .iter()
            .position(|&name| name == "diffie-hellman-group14-sha256")
            .unwrap();
        let g14_sha1_idx = kex_names
            .iter()
            .position(|&name| name == "diffie-hellman-group14-sha1")
            .unwrap();
        let gex_sha1_idx = kex_names
            .iter()
            .position(|&name| name == "diffie-hellman-group-exchange-sha1")
            .unwrap();
        assert!(curve_idx < g14_sha256_idx);
        assert!(g14_sha256_idx < g14_sha1_idx);
        assert!(g14_sha1_idx < gex_sha1_idx);

        let key_names: Vec<String> = CLIENT_PREFERRED
            .key
            .iter()
            .map(ToString::to_string)
            .collect();
        let ed25519_idx = key_names
            .iter()
            .position(|name| name == "ssh-ed25519")
            .unwrap();
        let p521_idx = key_names
            .iter()
            .position(|name| name == "ecdsa-sha2-nistp521")
            .unwrap();
        let rsa_sha256_idx = key_names
            .iter()
            .position(|name| name == "rsa-sha2-256")
            .unwrap();
        let ssh_rsa_idx = key_names.iter().position(|name| name == "ssh-rsa").unwrap();
        assert!(ed25519_idx < p521_idx);
        assert!(p521_idx < rsa_sha256_idx);
        assert!(rsa_sha256_idx < ssh_rsa_idx);

        let mac_names: Vec<&str> = CLIENT_PREFERRED.mac.iter().map(AsRef::as_ref).collect();
        let sha256_mac_idx = mac_names
            .iter()
            .position(|&name| name == "hmac-sha2-256")
            .unwrap();
        let sha1_mac_idx = mac_names
            .iter()
            .position(|&name| name == "hmac-sha1")
            .unwrap();
        assert!(sha256_mac_idx < sha1_mac_idx);

        let gex = client_gex_params().unwrap();
        assert_eq!(gex.min_group_size(), 2048);
        assert_eq!(gex.preferred_group_size(), 3072);
        assert_eq!(gex.max_group_size(), 8192);
    }
}

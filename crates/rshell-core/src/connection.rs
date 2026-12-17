use anyhow::{Context, Result};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

pub enum Command {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

pub enum Event {
    OpenSsh(crate::shell_bridge::SshTarget),
    Status(String),
    Tunnels(Vec<String>),
    HostKey {
        fingerprint: String,
        algorithm: String,
        public_key: String,
        reply: oneshot::Sender<bool>,
    },
    AuthChallenge {
        retry: bool,
        name: String,
        instructions: String,
        prompts: Vec<russh::client::Prompt>,
        reply: oneshot::Sender<Vec<Zeroizing<String>>>,
    },
    TransferPrompt {
        upload: bool,
        reply: oneshot::Sender<Option<std::path::PathBuf>>,
    },
    Connected,
    Finished(Result<(), String>),
}

/// Called on the connection worker, never while holding a GUI lock.
pub trait Terminal: Send + 'static {
    /// Parse bytes and return protocol replies for the same terminal.
    fn output(&mut self, data: &[u8]) -> Vec<u8>;
    fn resize(&mut self, cols: u16, rows: u16);
    /// Local diagnostics are never sent to the peer or mixed into protocol replies.
    fn diagnostic(&mut self, _message: &str) {}
}

fn possible_fake_ip(ip: std::net::IpAddr) -> bool {
    matches!(ip.to_canonical(), std::net::IpAddr::V4(v4) if matches!(v4.octets(), [198, 18 | 19, _, _]))
}

pub(crate) async fn connect_tcp(
    protocol: &str,
    host: &str,
    port: u16,
    mut report: impl FnMut(&str) + Send,
) -> Result<tokio::net::TcpStream> {
    use tokio::time::{Duration, Instant, timeout_at};
    let deadline = Instant::now() + Duration::from_secs(15);
    anyhow::ensure!(
        !host.contains(['@', '/', '?', '#']) && !host.chars().any(char::is_control),
        "目标应为主机名或 IP"
    );
    let ip = host.parse::<std::net::IpAddr>();
    let target = match ip {
        Ok(ip) => std::net::SocketAddr::new(ip, port).to_string(),
        Err(_) => format!("{host}:{port}"),
    };
    report(&format!("{protocol} 目标 {target}"));
    // Resolve once and connect to the same ordered addresses we display.
    let addresses: Vec<_> = timeout_at(deadline, tokio::net::lookup_host((host, port)))
        .await
        .context("域名解析超时（15 秒）")?
        .context("域名解析失败")?
        .collect();
    anyhow::ensure!(!addresses.is_empty(), "域名解析未返回地址");
    if ip.is_err() {
        let mut ips = addresses
            .iter()
            .take(8)
            .map(|a| a.ip().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        if addresses.len() > 8 {
            ips.push_str(" …");
        }
        report(&format!("域名解析 {host} → {ips}"));
        if addresses.iter().any(|a| possible_fake_ip(a.ip())) {
            report("解析结果包含疑似代理虚拟 IP（198.18.0.0/15），无法据此确认服务器真实 IP");
        }
    }
    let stream = timeout_at(
        deadline,
        tokio::net::TcpStream::connect(addresses.as_slice()),
    )
    .await
    .context("TCP 连接超时（含解析共 15 秒）")?
    .context("TCP 连接失败")?;
    let peer = stream.peer_addr()?;
    if possible_fake_ip(peer.ip()) {
        report(&format!("TCP 已连接 {peer}（疑似虚拟 IP）"));
    } else {
        report(&format!("TCP 已连接 {peer}"));
    }
    Ok(stream)
}

#[test]
fn connection_diagnostics_distinguish_fake_range_from_private_addresses() {
    for ip in ["198.18.1.90", "198.19.255.255", "::ffff:198.18.0.1"] {
        assert!(possible_fake_ip(ip.parse().unwrap()));
    }
    for ip in ["172.18.12.1", "198.20.0.1", "::1"] {
        assert!(!possible_fake_ip(ip.parse().unwrap()));
    }
}

pub struct Connection {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
    pub(crate) ssh_session:
        std::sync::Arc<std::sync::Mutex<std::sync::Weak<crate::ssh::SharedSession>>>,
    pub(crate) cancel: watch::Sender<bool>,
}

impl Connection {
    pub fn disconnect(&self) {
        let _ = self.cancel.send(true);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.disconnect();
    }
}

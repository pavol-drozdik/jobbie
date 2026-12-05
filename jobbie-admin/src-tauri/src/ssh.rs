//! Minimal SSH exec client (pure Rust via russh; no native modules to break at startup).

use std::sync::Arc;
use std::time::Duration;

use russh::client;
use russh::keys::{decode_secret_key, load_secret_key, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{ChannelMsg, Disconnect};

#[derive(Clone, Debug)]
pub struct SshTarget {
    pub host: String,
    pub user: String,
    pub key_path: Option<String>,
    pub private_key: Option<String>,
}

/// Same trust model as the previous ssh2 client (no host verification configured).
struct Client;

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, _key: &PublicKey) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

fn load_key(t: &SshTarget) -> Result<PrivateKey, String> {
    if let Some(pem) = &t.private_key {
        // Allow single-line env values with literal `\n`.
        let pem = if !pem.contains('\n') && pem.contains("\\n") {
            pem.replace("\\n", "\n")
        } else {
            pem.clone()
        };
        return decode_secret_key(pem.trim(), None).map_err(|e| format!("Cannot parse SSH private key: {e}"));
    }
    if let Some(path) = &t.key_path {
        return load_secret_key(path, None).map_err(|e| format!("Cannot read SSH key {path}: {e}"));
    }
    Err("SSH key not configured".into())
}

fn split_host(host: &str) -> (String, u16) {
    match host.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse() {
            Ok(port) => (h.to_string(), port),
            Err(_) => (host.to_string(), 22),
        },
        _ => (host.to_string(), 22),
    }
}

async fn run(t: &SshTarget, command: &str, stdin: Option<&str>, timeout: Duration) -> Result<String, String> {
    let key = load_key(t)?;
    let config = Arc::new(client::Config {
        inactivity_timeout: Some(timeout),
        ..Default::default()
    });
    let addr = split_host(&t.host);
    let mut session = client::connect(config, (addr.0.as_str(), addr.1), Client)
        .await
        .map_err(|e| e.to_string())?;
    let hash = session.best_supported_rsa_hash().await.map_err(|e| e.to_string())?.flatten();
    let auth = session
        .authenticate_publickey(&t.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await
        .map_err(|e| e.to_string())?;
    if !auth.success() {
        return Err("All configured authentication methods failed".into());
    }
    let mut ch = session.channel_open_session().await.map_err(|e| e.to_string())?;
    ch.exec(true, command).await.map_err(|e| e.to_string())?;
    if let Some(input) = stdin {
        ch.data(input.as_bytes()).await.map_err(|e| e.to_string())?;
        ch.eof().await.map_err(|e| e.to_string())?;
    }
    let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), None);
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::ExtendedData { data, ext: 1 } => err.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = session.disconnect(Disconnect::ByApplication, "", "en").await;
    let code = code.unwrap_or(0);
    if code != 0 {
        let stderr = String::from_utf8_lossy(&err).trim().to_string();
        let kind = if stdin.is_some() { "script" } else { "command" };
        return Err(if stderr.is_empty() { format!("Remote {kind} exited with code {code}") } else { stderr });
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Run `command` on the host (optionally piping `stdin`), failing on non-zero exit or timeout.
pub async fn exec(t: &SshTarget, command: &str, stdin: Option<&str>, timeout: Duration) -> Result<String, String> {
    match tokio::time::timeout(timeout, run(t, command, stdin, timeout)).await {
        Ok(r) => r,
        Err(_) => Err("SSH connection timed out".into()),
    }
}

/// POSIX single-quote escaping.
pub fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_and_hosts() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(split_host("1.2.3.4"), ("1.2.3.4".into(), 22));
        assert_eq!(split_host("vps.example:2222"), ("vps.example".into(), 2222));
    }
}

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
    /// `user@host[:port]` to go through when the host does not answer directly.
    pub jump: Option<String>,
}

/// How long a direct connection may take before the jump host is tried.
const DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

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
        // Secrets are often pasted the way they look in an `.env` file: in quotes, with literal `\n`.
        let pem = pem.trim().trim_matches(['"', '\'']).replace("\r\n", "\n");
        let pem = if !pem.contains('\n') && pem.contains("\\n") { pem.replace("\\n", "\n") } else { pem };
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

fn split_jump(jump: &str) -> Option<(String, String, u16)> {
    let (user, host) = jump.trim().split_once('@')?;
    let (host, port) = split_host(host);
    (!user.is_empty() && !host.is_empty()).then(|| (user.to_string(), host, port))
}

async fn authenticate(session: &mut client::Handle<Client>, user: &str, key: &Arc<PrivateKey>) -> Result<(), String> {
    let hash = session.best_supported_rsa_hash().await.map_err(|e| e.to_string())?.flatten();
    let auth = session
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(key.clone(), hash))
        .await
        .map_err(|e| e.to_string())?;
    if auth.success() { Ok(()) } else { Err("All configured authentication methods failed".into()) }
}

/// Connects directly, or through the jump host when the direct route does not answer.
/// The second handle keeps the jump connection open for as long as the session is used.
async fn connect(
    t: &SshTarget,
    config: &Arc<client::Config>,
    key: &Arc<PrivateKey>,
) -> Result<(client::Handle<Client>, Option<client::Handle<Client>>), String> {
    let (host, port) = split_host(&t.host);
    let direct = client::connect(config.clone(), (host.as_str(), port), Client);
    let Some((jump_user, jump_host, jump_port)) = t.jump.as_deref().and_then(split_jump) else {
        return Ok((direct.await.map_err(|e| e.to_string())?, None));
    };
    if let Ok(Ok(session)) = tokio::time::timeout(DIRECT_CONNECT_TIMEOUT, direct).await {
        return Ok((session, None));
    }
    let via = |e: String| format!("No direct connection, and jump host {jump_host} failed: {e}");
    let mut jump = client::connect(config.clone(), (jump_host.as_str(), jump_port), Client)
        .await
        .map_err(|e| via(e.to_string()))?;
    authenticate(&mut jump, &jump_user, key).await.map_err(via)?;
    let stream = jump
        .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
        .await
        .map_err(|e| via(e.to_string()))?
        .into_stream();
    let session = client::connect_stream(config.clone(), stream, Client).await.map_err(|e| via(e.to_string()))?;
    Ok((session, Some(jump)))
}

async fn run(t: &SshTarget, command: &str, stdin: Option<&str>, timeout: Duration) -> Result<String, String> {
    let key = Arc::new(load_key(t)?);
    let config = Arc::new(client::Config {
        inactivity_timeout: Some(timeout),
        ..Default::default()
    });
    let (mut session, _jump) = connect(t, &config, &key).await?;
    authenticate(&mut session, &t.user, &key).await?;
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

    /// Throwaway key made for this test; it is not used anywhere.
    const TEST_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\nQyNTUxOQAAACDDxkvMhorfAqhfigdxkLRqa+hAecmbSBmr1fWk53+aRQAAAJB/3Iakf9yG\npAAAAAtzc2gtZWQyNTUxOQAAACDDxkvMhorfAqhfigdxkLRqa+hAecmbSBmr1fWk53+aRQ\nAAAECO05jcPwdoH7mCp/odJErhczgPfXy3ksxYAhuKWPQR9cPGS8yGit8CqF+KB3GQtGpr\n6EB5yZtIGavV9aTnf5pFAAAACXRlc3Qtb25seQECAwQ=\n-----END OPENSSH PRIVATE KEY-----\n";

    fn target(private_key: String) -> SshTarget {
        SshTarget { host: "h".into(), user: "u".into(), key_path: None, private_key: Some(private_key), jump: None }
    }

    #[test]
    fn private_key_survives_how_secrets_are_pasted() {
        let one_line = TEST_KEY.replace('\n', "\\n");
        for (how, value) in [
            ("plain PEM", TEST_KEY.to_string()),
            ("Windows line endings", TEST_KEY.replace('\n', "\r\n")),
            ("one line with \\n", one_line.clone()),
            ("one line in double quotes", format!("\"{one_line}\"")),
            ("PEM in single quotes", format!("'{TEST_KEY}'")),
            ("quotes and spaces around", format!("  \"{one_line}\" \n")),
        ] {
            if let Err(e) = load_key(&target(value)) {
                panic!("{how}: {e}");
            }
        }
    }

    #[test]
    fn garbage_is_still_rejected() {
        assert!(load_key(&target("\"not a key\"".into())).is_err());
    }

    #[test]
    fn jump_host_format() {
        assert_eq!(split_jump("ubuntu@1.2.3.4"), Some(("ubuntu".into(), "1.2.3.4".into(), 22)));
        assert_eq!(split_jump("a@b.example:2222"), Some(("a".into(), "b.example".into(), 2222)));
        assert_eq!(split_jump("1.2.3.4"), None);
        assert_eq!(split_jump("@1.2.3.4"), None);
    }

    #[test]
    fn quoting_and_hosts() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(split_host("1.2.3.4"), ("1.2.3.4".into(), 22));
        assert_eq!(split_host("vps.example:2222"), ("vps.example".into(), 2222));
    }
}

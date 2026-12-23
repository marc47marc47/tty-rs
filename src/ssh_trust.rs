use russh::keys::{PublicKey, known_hosts};
use std::{fs, path::Path, sync::Mutex};
static STORE: Mutex<()> = Mutex::new(());

pub fn known(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<bool, russh::Error> {
    if path.exists() {
        let content = fs::read_to_string(path).map_err(|_| russh::Error::Disconnect)?;
        if content.len() > 1024 * 1024 {
            return Err(russh::Error::Disconnect);
        }
        for line in content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (_, public) = line
                .split_once(char::is_whitespace)
                .ok_or(russh::Error::Disconnect)?;
            if line.starts_with('@') || PublicKey::from_openssh(public.trim()).is_err() {
                return Err(russh::Error::Disconnect);
            }
        }
    }
    if known_hosts::check_known_hosts_path(host, port, key, path)
        .map_err(|_| russh::Error::Disconnect)?
    {
        return Ok(true);
    }
    if !known_hosts::known_host_keys_path(host, port, path)
        .map_err(|_| russh::Error::Disconnect)?
        .is_empty()
    {
        return Err(russh::Error::Disconnect);
    }
    Ok(false)
}

pub fn remember(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<(), russh::Error> {
    let _guard = STORE.lock().map_err(|_| russh::Error::Disconnect)?;
    if known(host, port, key, path)? {
        return Ok(());
    }
    let mut content = if path.exists() {
        fs::read_to_string(path).map_err(|_| russh::Error::Disconnect)?
    } else {
        String::new()
    };
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    let name = if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    };
    content.push_str(&format!(
        "{name} {}\n",
        key.to_openssh().map_err(|_| russh::Error::Disconnect)?
    ));
    crate::storage::atomic_write(path, content.as_bytes()).map_err(|_| russh::Error::Disconnect)
}

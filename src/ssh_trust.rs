use russh::keys::{PublicKey, known_hosts};
use std::{path::Path, sync::Mutex};
static STORE: Mutex<()> = Mutex::new(());

pub fn known(host: &str, port: u16, key: &PublicKey, path: &Path) -> Result<bool, russh::Error> {
    if path.exists() {
        let content = read(path)?;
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
        read(path)?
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

fn read(path: &Path) -> Result<String, russh::Error> {
    String::from_utf8(
        crate::storage::read_limited(path, 1024 * 1024).map_err(|_| russh::Error::Disconnect)?,
    )
    .map_err(|_| russh::Error::Disconnect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn trust_store_concurrent_saves_changed_key_and_corruption_fail_closed() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tmp/trust-store-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("known_hosts");
        let _ = fs::remove_file(&path);
        let a = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
            .unwrap();
        let b = russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
            .unwrap();
        std::thread::scope(|scope| {
            for (host, key) in [("alpha", a.public_key()), ("beta", b.public_key())] {
                let path = &path;
                scope.spawn(move || remember(host, 2222, key, path).unwrap());
            }
        });
        assert!(known("alpha", 2222, a.public_key(), &path).unwrap());
        assert!(known("beta", 2222, b.public_key(), &path).unwrap());
        let before = fs::read(&path).unwrap();
        assert!(remember("alpha", 2222, b.public_key(), &path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        for bad in [
            "broken",
            "@revoked host ssh-ed25519 invalid",
            "host ssh-ed25519 invalid",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(known("other", 22, a.public_key(), &path).is_err());
            assert!(remember("other", 22, a.public_key(), &path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
        assert!(remember("other", 22, a.public_key(), &root).is_err());
    }
}

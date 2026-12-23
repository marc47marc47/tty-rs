use crate::ssh_client::Profile;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Serialize, Deserialize)]
pub struct Book {
    pub version: u32,
    pub profiles: Vec<Profile>,
}
impl Default for Book {
    fn default() -> Self {
        Self {
            version: 1,
            profiles: vec![],
        }
    }
}
impl Book {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        if fs::metadata(path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
            return Err("工作階段設定超過1MiB".into());
        }
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if value["version"] != 1 {
            return Err("不支援的工作階段設定版本，未覆寫設定".into());
        }
        if value.get("profiles").is_none()
            && let Some(profile) = value.get("ssh_profile")
        {
            return Ok(Self {
                version: 1,
                profiles: vec![serde_json::from_value(profile.clone()).map_err(|e| e.to_string())?],
            });
        }
        let book: Self = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if book.profiles.len() > 64 {
            return Err("已儲存的SSH設定超過64個".into());
        }
        Ok(book)
    }
    pub fn upsert(&mut self, profile: Profile) -> Result<(), String> {
        if profile.name.trim().is_empty() {
            return Err("請輸入連線設定名稱".into());
        }
        if let Some(entry) = self.profiles.iter_mut().find(|p| p.name == profile.name) {
            *entry = profile;
        } else {
            if self.profiles.len() >= 64 {
                return Err("最多儲存64個連線設定".into());
            }
            self.profiles.push(profile);
        }
        Ok(())
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        Self::load(path)?;
        crate::storage::atomic_write(
            path,
            &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_migration_idempotence_and_damaged_file_preservation() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tmp/profile-test");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("{}.json", std::process::id()));
        fs::write(
            &path,
            b"{\"version\":1,\"ssh_profile\":{\"name\":\"first\"}}",
        )
        .unwrap();
        let mut book = Book::load(&path).unwrap();
        assert_eq!(book.profiles.len(), 1);
        book.upsert(Profile {
            name: "first".into(),
            host: "localhost".into(),
            ..Default::default()
        })
        .unwrap();
        book.save(&path).unwrap();
        let mut book = Book::load(&path).unwrap();
        assert_eq!(book.profiles.len(), 1);
        book.upsert(Profile {
            name: "second".into(),
            ..Default::default()
        })
        .unwrap();
        book.save(&path).unwrap();
        assert_eq!(Book::load(&path).unwrap().profiles.len(), 2);
        fs::write(&path, b"{broken").unwrap();
        assert!(book.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
        fs::write(&path, b"{\"version\":999,\"profiles\":[]}").unwrap();
        assert!(book.save(&path).is_err());
    }
}

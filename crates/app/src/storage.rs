//! Files in the app's private directory: API keys and the database key.
//!
//! Known limitation of this stage: the database key is a random file next to
//! the database, protected only by Android's per-app sandbox. Moving it under
//! the Android Keystore needs JNI and is planned.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tg_core::{ApiCredentials, base64_encode};

const CONFIG_FILE: &str = "config.json";
const KEY_FILE: &str = "db.key";

#[derive(Clone)]
pub struct Storage {
    root: PathBuf,
}

/// Directories for one TDLib session.
pub struct Dirs {
    pub database: PathBuf,
    pub files: PathBuf,
}

impl Storage {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Returns `None` when the file is missing or invalid.
    pub fn load_credentials(&self) -> Option<ApiCredentials> {
        let text = fs::read_to_string(self.root.join(CONFIG_FILE)).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let api_id = value["api_id"].as_i64()?.to_string();
        let api_hash = value["api_hash"].as_str()?;
        let use_test_dc = value["use_test_dc"].as_bool().unwrap_or(false);
        ApiCredentials::parse(&api_id, api_hash, use_test_dc).ok()
    }

    pub fn save_credentials(&self, credentials: &ApiCredentials) -> io::Result<()> {
        let text = json!({
            "api_id": credentials.api_id(),
            "api_hash": credentials.api_hash(),
            "use_test_dc": credentials.use_test_dc(),
        })
        .to_string();
        write_private(&self.root.join(CONFIG_FILE), text.as_bytes())
    }

    pub fn forget_credentials(&self) {
        // A missing file is already the wanted result.
        let _ = fs::remove_file(self.root.join(CONFIG_FILE));
    }

    /// Base64 of the database key; creates a random one on first use.
    pub fn database_key(&self) -> io::Result<String> {
        let path = self.root.join(KEY_FILE);
        if let Ok(existing) = fs::read_to_string(&path) {
            let existing = existing.trim();
            if !existing.is_empty() {
                return Ok(existing.to_owned());
            }
        }
        let mut bytes = [0_u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let key = base64_encode(&bytes);
        write_private(&path, key.as_bytes())?;
        Ok(key)
    }

    /// Test servers get their own database so the two never mix.
    pub fn dirs(&self, use_test_dc: bool) -> io::Result<Dirs> {
        let base = self
            .root
            .join("tdlib")
            .join(if use_test_dc { "test" } else { "main" });
        let dirs = Dirs {
            database: base.join("db"),
            files: base.join("files"),
        };
        fs::create_dir_all(&dirs.database)?;
        fs::create_dir_all(&dirs.files)?;
        Ok(dirs)
    }
}

/// Writes a file readable by this app only.
fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(data)
}

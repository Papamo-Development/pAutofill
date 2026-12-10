//! Where the backend keeps what it remembers between runs.
//!
//! Secrets (logins, the archive key, authenticator links, bridge token digests) go to the
//! system keychain as a few JSON items under [`SERVICE`]; everything else (usage, settings, the
//! authenticator revision and vault baselines) goes to JSON files in the data folder, written
//! atomically. Tests use [`MemoryStore`] and never touch the real keychain.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

/// The keychain service name every secret is stored under.
pub const SERVICE: &str = "dev.papamo.pautofill";

/// A failure reading or writing stored state. The messages are shown in Settings.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// The system keychain refused or is not available.
    #[error("The system keychain is unavailable, so sign-ins and authenticators are not saved.")]
    Keychain,
    /// A file in the data folder could not be read or written.
    #[error("Could not save pAutofill's settings in its data folder.")]
    File,
}

/// Storage for secrets and plain files, kept behind a trait so tests can run in memory.
pub trait Store: Send + Sync {
    /// Reads secret `name`, or `None` when it was never written.
    fn secret(&self, name: &str) -> Result<Option<String>, StoreError>;
    /// Writes secret `name`, or deletes it when `value` is `None`.
    fn set_secret(&self, name: &str, value: Option<&str>) -> Result<(), StoreError>;
    /// Reads file `name`, or `None` when it does not exist.
    fn file(&self, name: &str) -> Result<Option<String>, StoreError>;
    /// Replaces file `name` atomically.
    fn set_file(&self, name: &str, value: &str) -> Result<(), StoreError>;
}

/// The real store: the system keychain plus files in a data folder.
#[derive(Debug)]
pub struct KeyringStore {
    dir: PathBuf,
}

impl KeyringStore {
    /// A store whose plain files live in `dir` (created on first write).
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn entry(name: &str) -> Result<keyring::Entry, StoreError> {
        // The demo keeps its own items, so recording one never touches real sign-ins or codes.
        let service = if std::env::var_os("PAUTOFILL_DEMO").is_some() {
            "dev.papamo.pautofill.demo"
        } else {
            SERVICE
        };
        keyring::Entry::new(service, name).map_err(|_| StoreError::Keychain)
    }
}

impl Store for KeyringStore {
    fn secret(&self, name: &str) -> Result<Option<String>, StoreError> {
        match Self::entry(name)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(StoreError::Keychain),
        }
    }

    fn set_secret(&self, name: &str, value: Option<&str>) -> Result<(), StoreError> {
        let entry = Self::entry(name)?;
        match value {
            Some(value) => entry.set_password(value).map_err(|_| StoreError::Keychain),
            None => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(StoreError::Keychain),
            },
        }
    }

    fn file(&self, name: &str) -> Result<Option<String>, StoreError> {
        match std::fs::read_to_string(self.dir.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(StoreError::File),
        }
    }

    fn set_file(&self, name: &str, value: &str) -> Result<(), StoreError> {
        write_atomically(&self.dir, name, value.as_bytes()).map_err(|_| StoreError::File)
    }
}

/// Writes `dir/name` through a temporary file in the same folder and a rename, so a crash leaves
/// either the old or the new contents.
fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, dir.join(name))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A store that keeps everything in memory, for tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct MemoryStore {
    secrets: std::sync::Mutex<std::collections::HashMap<String, String>>,
    files: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

#[cfg(test)]
impl Store for MemoryStore {
    fn secret(&self, name: &str) -> Result<Option<String>, StoreError> {
        Ok(self.secrets.lock().unwrap().get(name).cloned())
    }

    fn set_secret(&self, name: &str, value: Option<&str>) -> Result<(), StoreError> {
        let mut secrets = self.secrets.lock().unwrap();
        match value {
            Some(value) => secrets.insert(name.to_owned(), value.to_owned()),
            None => secrets.remove(name),
        };
        Ok(())
    }

    fn file(&self, name: &str) -> Result<Option<String>, StoreError> {
        Ok(self.files.lock().unwrap().get(name).cloned())
    }

    fn set_file(&self, name: &str, value: &str) -> Result<(), StoreError> {
        self.files
            .lock()
            .unwrap()
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_files_replace_and_leave_no_temporary() {
        let dir = std::env::temp_dir().join(format!("pautofill-store-{}", std::process::id()));
        let store = KeyringStore::new(dir.clone());
        assert_eq!(store.file("x.json").unwrap(), None);
        store.set_file("x.json", "1").unwrap();
        store.set_file("x.json", "2").unwrap();
        assert_eq!(store.file("x.json").unwrap().as_deref(), Some("2"));
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["x.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn memory_store_round_trips() {
        let store = MemoryStore::default();
        store.set_secret("a", Some("1")).unwrap();
        assert_eq!(store.secret("a").unwrap().as_deref(), Some("1"));
        store.set_secret("a", None).unwrap();
        assert_eq!(store.secret("a").unwrap(), None);
    }
}

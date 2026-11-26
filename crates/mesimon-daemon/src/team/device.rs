//! `~/.local/state/mesimon/team/device.toml`: who this machine is.
//!
//! One seed derives both device keys; the relay address, the display name
//! and the bearer credential sit beside it. 0600, like every other file that
//! holds a secret. Losing it is losing the identity: the person signs in
//! again as a new device and gets re-invited.
use anyhow::{Context, Result};
use mesimon_team::crypto::DeviceKeys;
use mesimon_team::hex;
use mesimon_team::relay::RelayEndpoint;
use mesimon_team::wire::Credential;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const DEVICE_SCHEMA: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceFile {
    pub schema_version: u32,
    /// 32 bytes, hex. Everything else about the identity derives from it.
    pub seed: String,
    pub display_name: String,
    pub relay: RelayEndpoint,
    /// Absent on a registration candidate or in an older, unsigned file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<Credential>,
    /// The access code this machine signed in or last renewed with (T-515),
    /// kept so a lapsed grant is renewed by redeeming it again: the relay
    /// stores no key, and a license key's renewal is the provider's word
    /// on a second look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_code: Option<String>,
}

impl std::fmt::Debug for DeviceFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceFile")
            .field("display_name", &self.display_name)
            .field("relay", &self.relay)
            .finish_non_exhaustive()
    }
}

impl DeviceFile {
    pub fn fresh(display_name: String, relay: RelayEndpoint) -> Self {
        Self {
            schema_version: DEVICE_SCHEMA,
            seed: hex::encode(DeviceKeys::generate().seed()),
            display_name,
            relay,
            credential: None,
            access_code: None,
        }
    }

    pub fn keys(&self) -> Option<DeviceKeys> {
        hex::decode::<32>(&self.seed).map(DeviceKeys::from_seed)
    }

    pub(crate) fn same_identity(&self, other: &Self) -> bool {
        self.seed == other.seed && self.relay == other.relay && self.credential == other.credential
    }

    /// `None` when the file does not exist; an error when it exists and
    /// cannot be read, so a corrupt identity is said out loud rather than
    /// silently replaced.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let file: Self =
            toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        if file.schema_version > DEVICE_SCHEMA {
            anyhow::bail!("{} was written by a newer mesimon", path.display());
        }
        if file.keys().is_none() {
            anyhow::bail!("{} holds no usable seed", path.display());
        }
        Ok(Some(file))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        DeviceLock::acquire(path.to_owned())?.save(self)
    }
}

/// One writer for the machine identity, across all of its board daemons.
/// Keep the lock through registration so only one candidate reaches the relay.
pub(crate) struct DeviceLock {
    path: PathBuf,
    _lock: File,
}

impl DeviceLock {
    pub(crate) fn acquire(path: PathBuf) -> Result<Self> {
        if let Some(dir) = path.parent() {
            crate::paths::own_private_dir(dir)?;
        }
        let lock_path = path.with_extension("lock");
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .with_context(|| format!("open {}", lock_path.display()))?;
        // SAFETY: the owned descriptor stays open for the guard's lifetime.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                anyhow::bail!("another relay sign-in or account change is in progress");
            }
            return Err(error).with_context(|| format!("lock {}", lock_path.display()));
        }
        Ok(Self { path, _lock: lock })
    }

    pub(crate) fn load(&self) -> Result<Option<DeviceFile>> {
        DeviceFile::load(&self.path)
    }

    pub(crate) fn save(&self, device: &DeviceFile) -> Result<()> {
        crate::store::write_atomic(&self.path, &toml::to_string_pretty(device)?, 0o600)
    }

    pub(crate) fn remove(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("remove {}", self.path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_file_round_trips_and_keeps_its_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team").join("device.toml");
        assert!(DeviceFile::load(&path).unwrap().is_none());
        let relay = RelayEndpoint::parse("relay.example:9000").unwrap();
        let mut file = DeviceFile::fresh("Amit".into(), relay.clone());
        let id = file.keys().unwrap().id();
        file.save(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let back = DeviceFile::load(&path).unwrap().unwrap();
        assert_eq!(back.keys().unwrap().id(), id);
        assert_eq!(back.relay, relay);
        assert!(back.credential.is_none());
        file.credential = Some(Credential::generate());
        file.save(&path).unwrap();
        assert_eq!(DeviceFile::load(&path).unwrap().unwrap().credential, file.credential);
        assert!(!format!("{file:?}").contains(&file.seed));
        file.access_code = Some("MSMN-1".into());
        file.save(&path).unwrap();
        assert_eq!(
            DeviceFile::load(&path).unwrap().unwrap().access_code.as_deref(),
            Some("MSMN-1")
        );
        assert!(!format!("{file:?}").contains("MSMN-1"), "a code is a secret");
    }

    #[test]
    fn a_newer_or_broken_file_is_an_error_not_a_new_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.toml");
        std::fs::write(&path, "schema_version = 99\nseed = \"00\"\ndisplay_name = \"x\"\n[relay]\nhost = \"h\"\nport = 1\n").unwrap();
        assert!(DeviceFile::load(&path).is_err());
        std::fs::write(&path, "not toml at all").unwrap();
        assert!(DeviceFile::load(&path).is_err());
    }
}

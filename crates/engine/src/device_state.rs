//! Device-bound local state (ADR-070). The platform wrapper is outside this
//! crate; here it is only a byte-oriented interface, with no IO in core and
//! no key material in strings, logs or errors.

use super::*;

/// The platform's small AEAD wrapper for the real password slots. `wrap`
/// returns `iv | ciphertext | tag`; `unwrap` reverses it. Implementations must
/// not put plaintext or platform exception text that may contain it into an
/// error. Errors are deliberately undifferentiated: the caller cannot repair
/// a missing or foreign device key.
pub trait DeviceWrapper: Send + Sync {
    fn wrap(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String>;
    fn unwrap(&self, aad: &[u8], payload: &[u8]) -> Result<Vec<u8>, String>;
    fn delete(&self);
}

/// `state.device` beside `state`; for a differently named state file, the
/// same replacement rule as the historical `.tmp` name.
pub(crate) fn device_path(state: &Path) -> PathBuf {
    state.with_extension("device")
}

const UNAVAILABLE: &str = "state cannot be opened on this device; restore a backup";
const WRITE_FAILED: &str = "could not write the device-bound state key";

pub(crate) enum StateOpenError {
    Core(CoreError),
    Message(String),
}

impl StateOpenError {
    pub(crate) fn text(self) -> String {
        match self {
            Self::Core(e) => e.to_string(),
            Self::Message(m) => m,
        }
    }
}

impl From<CoreError> for StateOpenError {
    fn from(e: CoreError) -> Self {
        Self::Core(e)
    }
}

fn device_error() -> StateOpenError {
    StateOpenError::Message(UNAVAILABLE.into())
}

/// Reads and opens either state format. The platform wrapper is used only for
/// version 2 and only before the unchanged ADR-003 password logic runs.
pub(crate) fn load_state(
    path: &Path,
    password: &[u8],
    device: Option<&Arc<dyn DeviceWrapper>>,
) -> Result<(Client, FileKey, Zeroizing<String>), StateOpenError> {
    let bytes = std::fs::read(path)
        .map_err(|e| StateOpenError::Message(format!("cannot read state: {e}")))?;
    match store::state_version(&bytes).map_err(StateOpenError::Core)? {
        1 => Client::load(password, &bytes).map_err(StateOpenError::Core),
        2 => {
            let slots = device_slots(path, &bytes, device).ok_or_else(device_error)?;
            Client::load_device(password, &bytes, &slots).map_err(StateOpenError::Core)
        }
        _ => Err(StateOpenError::Core(CoreError::CorruptState)),
    }
}

/// The real slots of version-2 `bytes`, or `None` when this device cannot
/// give them back (no wrapper, missing or foreign side file, lost key).
fn device_slots(
    path: &Path,
    bytes: &[u8],
    device: Option<&Arc<dyn DeviceWrapper>>,
) -> Option<Zeroizing<Vec<u8>>> {
    let blob = std::fs::read(device_path(path)).ok()?;
    let payload = store::parse_device_file(&blob).ok()?;
    let aad = store::device_aad(bytes).ok()?;
    let slots = Zeroizing::new(device?.unwrap(&aad, payload).ok()?);
    (slots.len() == store::DEVICE_SLOTS).then_some(slots)
}

/// Version-2 state this device can no longer open whatever the password: the
/// side file or the platform key is gone. Only then may Android offer a
/// restore over the existing state (ADR-070 §9); a wrong password never does.
pub fn device_state_lost(path: &Path, device: &Arc<dyn DeviceWrapper>) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        matches!(store::state_version(&bytes), Ok(2))
            && device_slots(path, &bytes, Some(device)).is_none()
    })
}

/// Writes exactly these bytes, treating a rename that landed before a later
/// directory-sync error as success. This is the same commit discipline as
/// `save_under`, needed because the platform write itself is the commit point.
fn write_exact_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match data::write_atomic(path, bytes) {
        Ok(()) => Ok(()),
        Err(e) => match std::fs::read(path).is_ok_and(|on_disk| on_disk == bytes) {
            true => Ok(()),
            false => Err(e.to_string()),
        },
    }
}

impl Engine {
    /// ADR-070: migration is safe only when losing the phone key cannot lose
    /// the account: a backed-up primary, a restore (which is itself from a
    /// backup), or a linked device that can be linked again.
    fn migration_ready(&self) -> bool {
        !self.is_primary() || self.data.backed_up
    }

    /// Encrypts and writes the real slots of `key`, leaving the public state
    /// untouched. For version 2 this small write is the key-change commit.
    pub(crate) fn write_device_file(&self, key: &FileKey) -> Result<(), String> {
        let wrapper = self.device.as_ref().ok_or(WRITE_FAILED)?;
        let aad = store::device_aad_for_key(key).map_err(|_| WRITE_FAILED)?;
        let payload = wrapper
            .wrap(&aad, store::slots(key))
            .map_err(|_| WRITE_FAILED)?;
        let blob = store::device_file(&payload).map_err(|_| WRITE_FAILED)?;
        write_exact_atomic(&device_path(&self.path), &blob).map_err(|_| WRITE_FAILED.to_string())
    }

    /// Migrates once when eligible. Failure deliberately does not block the
    /// account: the file remains portable version 1 and a later save/unlock
    /// tries again, as ADR-070 requires.
    pub(crate) fn migrate_device_if_ready(&mut self) {
        // One failed try per unlock: a broken Keystore must not cost a full
        // state read and a platform call on every save.
        if !self.device_failed && self.try_migrate_device().is_err() {
            self.device_failed = true;
        }
    }

    fn try_migrate_device(&mut self) -> Result<(), String> {
        if self.device.is_none()
            || store::key_version(&self.key) != 1
            || !self.migration_ready()
            || self.gone
        {
            return Ok(());
        }
        let bytes = std::fs::read(&self.path).map_err(|e| e.to_string())?;
        if store::state_version(&bytes).map_err(|e| e.to_string())? != 1 {
            return Ok(());
        }
        let plain = store::open_body(&self.key, &bytes).map_err(|e| e.to_string())?;
        let (key, file) = store::migrate_to_device(&self.key, &plain).map_err(|e| e.to_string())?;
        // The side file first: before the state rename the old version-1
        // state still opens and the extra file is harmless; after it, the
        // slots it needs are already there.
        self.write_device_file(&key)?;
        write_exact_atomic(&self.path, &file)?;
        self.key = key;
        Ok(())
    }

    /// Best-effort platform-key deletion on every wipe. Even if it fails,
    /// `state.device` itself is shredded with the state; if shredding fails,
    /// a deleted alias is still cryptographic erasure for version 2.
    pub(crate) fn delete_device_key(&self) {
        if let Some(device) = &self.device {
            device.delete();
        }
    }
}

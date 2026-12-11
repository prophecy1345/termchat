//! Encrypted state file (ADR-002, ADR-003, ADR-070).
//!
//! Layout, all integers little-endian:
//! `version u16 | m_kib u32 | t u32 | p u32 | slot | slot | nonce 24 | body`
//! where `slot = salt 16 | nonce 24 | wrapped DEK 32 + tag 16`.
//! The body is encrypted with a random data key (DEK) and the whole header as AAD.
//! One slot wraps the DEK under the password. The other is random bytes, or
//! wraps `DURESS` under the duress password (ADR-003). Order of slots is random,
//! and both look the same: an AEAD ciphertext is indistinguishable from noise.
//!
//! Version 1 carries the two real slots in the header. Version 2 (Android,
//! ADR-070) keeps random public placeholders there; the real slots arrive
//! separately from the device-bound wrapper. The public header is still the
//! body AAD, so a password change rewrites only the wrapper, not the body.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::Error;

const FORMAT_V1: u16 = 1;
const FORMAT_V2: u16 = 2;
const SALT: usize = 16;
const NONCE: usize = 24;
const WRAPPED: usize = 32 + 16;
const SLOT: usize = SALT + NONCE + WRAPPED;
const HEADER: usize = 2 + 4 * 3 + 2 * SLOT;
const SLOTS_AT: usize = HEADER - 2 * SLOT;
/// ADR-070: the plaintext carried by the device-bound wrapper.
pub const DEVICE_SLOTS: usize = 2 * SLOT;
/// ADR-070: platform AES-GCM output in the side file: iv, ciphertext and tag.
pub const DEVICE_PAYLOAD: usize = 12 + DEVICE_SLOTS + 16;
/// ADR-070: `version u8 = 1` plus the payload. Exact, so trailing bytes are invalid.
pub const DEVICE_FILE: usize = 1 + DEVICE_PAYLOAD;
const DEVICE_FILE_VERSION: u8 = 1;
const DEVICE_AAD: &[u8] = b"termchat-state-device-v1";
/// What the duress slot wraps instead of a DEK. A real DEK is random, so it never matches.
const DURESS: [u8; 32] = *b"termchat-duress-marker-v1\0\0\0\0\0\0\0";

/// Argon2id cost, stored in the header so it can be raised later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl KdfParams {
    /// ADR-002: 64 MiB, 3 passes, 1 lane.
    pub const DEFAULT: Self = Self {
        m_kib: 64 * 1024,
        t: 3,
        p: 1,
    };
}

/// An unlocked state file: its header and data key. Kept in memory while the
/// app is unlocked so saving does not rerun Argon2. No `Debug`: holds the key.
#[derive(Clone)]
pub struct FileKey {
    /// Public header and body AAD. In version 1 it carries the real slots;
    /// in version 2 only their random public placeholders.
    header: Vec<u8>,
    /// The two real password slots. In version 2 they are secret: a copy is
    /// an offline password oracle, so they must not be written to `state`.
    slots: Zeroizing<Vec<u8>>,
    dek: Zeroizing<Vec<u8>>,
    /// DEKs replaced by `fresh_dek`, kept in the body only so older spool
    /// records still open (ADR-070 amendment 1). Never seal with them.
    previous: Vec<Zeroizing<Vec<u8>>>,
    /// Slot holding the DEK; the other one is free for a duress password.
    real: usize,
    params: KdfParams,
}

/// New file key: random DEK wrapped under `password` in one of two slots.
pub fn create(password: &[u8], params: KdfParams) -> Result<FileKey, Error> {
    let dek = Zeroizing::new(random::<32>()?.to_vec());
    let mut slots = [random::<SLOT>()?, random::<SLOT>()?];
    let real = usize::from(random::<1>()?[0] & 1);
    {
        let (salt, rest) = slots[real].split_at_mut(SALT);
        let (nonce, wrapped) = rest.split_at_mut(NONCE);
        let kek = derive(password, salt, params)?;
        wrapped.copy_from_slice(
            &aead(kek.as_slice())?
                .encrypt(&XNonce::from(arr(nonce)), dek.as_slice())
                .map_err(|_| Error::CorruptState)?,
        );
    }
    let mut header = Vec::with_capacity(HEADER);
    header.extend_from_slice(&FORMAT_V1.to_le_bytes());
    for v in [params.m_kib, params.t, params.p] {
        header.extend_from_slice(&v.to_le_bytes());
    }
    header.extend_from_slice(&slots[0]);
    header.extend_from_slice(&slots[1]);
    Ok(FileKey {
        header,
        slots: Zeroizing::new([slots[0].as_slice(), slots[1].as_slice()].concat()),
        dek,
        previous: Vec::new(),
        real,
        params,
    })
}

/// The state's format version. Internal invariant: `header` is complete.
pub fn key_version(key: &FileKey) -> u16 {
    u16::from_le_bytes(arr(&key.header[..2]))
}

fn put_slot(key: &mut FileKey, index: usize, slot: &[u8; SLOT]) {
    let at = index * SLOT;
    key.slots[at..at + SLOT].copy_from_slice(slot);
    if key_version(key) == FORMAT_V1 {
        let at = SLOTS_AT + at;
        key.header[at..at + SLOT].copy_from_slice(slot);
    }
}

/// Sets (or with `None` clears) the duress password in the free slot.
/// The caller must save afterwards: in version 1 the header is part of the
/// body's AAD; in version 2 only the device-bound slots change.
pub fn set_duress(key: &mut FileKey, duress: Option<&[u8]>) -> Result<(), Error> {
    let mut slot = random::<SLOT>()?;
    if let Some(password) = duress {
        let (salt, rest) = slot.split_at_mut(SALT);
        let (nonce, wrapped) = rest.split_at_mut(NONCE);
        let kek = derive(password, salt, key.params)?;
        wrapped.copy_from_slice(
            &aead(kek.as_slice())?
                .encrypt(&XNonce::from(arr(nonce)), DURESS.as_slice())
                .map_err(|_| Error::CorruptState)?,
        );
    }
    put_slot(key, 1 - key.real, &slot);
    Ok(())
}

/// Changes the main password (ADR-007): rewraps the same DEK under a new salt
/// and password. The duress slot stays. The caller must save afterwards.
pub fn rekey(key: &mut FileKey, password: &[u8]) -> Result<(), Error> {
    let mut slot = random::<SLOT>()?;
    {
        let (salt, rest) = slot.split_at_mut(SALT);
        let (nonce, wrapped) = rest.split_at_mut(NONCE);
        let kek = derive(password, salt, key.params)?;
        wrapped.copy_from_slice(
            &aead(kek.as_slice())?
                .encrypt(&XNonce::from(arr(nonce)), key.dek.as_slice())
                .map_err(|_| Error::CorruptState)?,
        );
    }
    put_slot(key, key.real, &slot);
    Ok(())
}

/// ADR-070 amendment 1: a new random DEK under `password` in the real slot,
/// the duress slot as it was (it wraps the duress marker, not the DEK). The
/// old DEK moves to `previous` so older spool records still open. The caller
/// must save afterwards: the body is sealed under the new DEK from then on.
pub fn fresh_dek(key: &FileKey, password: &[u8]) -> Result<FileKey, Error> {
    let mut fresh = key.clone();
    fresh.previous.push(key.dek.clone());
    fresh.dek = Zeroizing::new(random::<32>()?.to_vec());
    rekey(&mut fresh, password)?;
    Ok(fresh)
}

/// Drops the replaced DEKs: for a key with no spool records sealed before it.
pub fn forget_previous(key: &mut FileKey) {
    key.previous.clear();
}

/// The replaced DEKs, written inside the state body (ADR-070 amendment 1).
pub(crate) fn previous(key: &FileKey) -> &[Zeroizing<Vec<u8>>] {
    &key.previous
}

pub(crate) fn set_previous(key: &mut FileKey, previous: Vec<Zeroizing<Vec<u8>>>) {
    key.previous = previous;
}

/// Whether `password` is the duress password: a new main password must not be.
pub fn opens_duress(key: &FileKey, password: &[u8]) -> Result<bool, Error> {
    let at = (1 - key.real) * SLOT;
    let slot = &key.slots[at..at + SLOT];
    let (salt, rest) = slot.split_at(SALT);
    let (nonce, wrapped) = rest.split_at(NONCE);
    let kek = derive(password, salt, key.params)?;
    let inner = aead(kek.as_slice())?.decrypt(&XNonce::from(arr(nonce)), wrapped);
    Ok(inner.is_ok_and(|k| k.as_slice() == DURESS))
}

/// Whether `file` was sealed under `key`'s header: a new password or duress
/// slot is on disk. Each version-1 change draws a fresh salt, so headers never
/// repeat. Version 2 does not change its public header on those operations;
/// the caller checks the device-bound file instead.
pub fn written_with(key: &FileKey, file: &[u8]) -> bool {
    file.starts_with(&key.header)
}

/// Whole file bytes: header, fresh nonce, body encrypted with the header as AAD.
pub fn seal(key: &FileKey, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
    let nonce = random::<NONCE>()?;
    let body = aead(key.dek.as_slice())?
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &key.header,
            },
        )
        .map_err(|_| Error::CorruptState)?;
    Ok([key.header.as_slice(), &nonce, &body].concat())
}

/// ADR-043: bytes a spool record adds to what it holds.
pub const RECORD_OVERHEAD: usize = NONCE + 16;
const RECORD_AAD: &[u8] = b"termchat-spool-v1";

/// ADR-043: one spool record under the state file's data key, the same AEAD
/// as the state file. `aad` names the record (transfer and part), so records
/// cannot be swapped within a transfer. A received transfer's id is chosen by
/// its sender, so two transfers with the same id could swap parts by someone
/// who can write the spool folder. Survives `rekey`.
pub fn seal_record(key: &FileKey, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
    let nonce = random::<NONCE>()?;
    let body = aead(key.dek.as_slice())?
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &[RECORD_AAD, aad].concat(),
            },
        )
        .map_err(|_| Error::CorruptState)?;
    Ok([nonce.as_slice(), &body].concat())
}

/// Tries the current DEK, then the replaced ones (ADR-070 amendment 1).
pub fn open_record(key: &FileKey, aad: &[u8], record: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    if record.len() < RECORD_OVERHEAD {
        return Err(Error::CorruptState);
    }
    let (nonce, body) = record.split_at(NONCE);
    let aad = [RECORD_AAD, aad].concat();
    for dek in std::iter::once(&key.dek).chain(&key.previous) {
        let opened = aead(dek.as_slice())?.decrypt(
            &XNonce::from(arr(nonce)),
            Payload {
                msg: body,
                aad: &aad,
            },
        );
        if let Ok(plain) = opened {
            return Ok(Zeroizing::new(plain));
        }
    }
    Err(Error::CorruptState)
}

/// The first slot's salt: random per file, so it tells one backup from another
/// without opening it (ADR-003). `None` if the file is too short.
pub fn file_id(file: &[u8]) -> Option<[u8; SALT]> {
    file.get(SLOTS_AT..SLOTS_AT + SALT)?.try_into().ok()
}

/// The local state format version (1 or 2), after the fixed-size checks that
/// make the header safe to split. No password or KDF work is involved.
pub fn state_version(file: &[u8]) -> Result<u16, Error> {
    if file.len() < HEADER + NONCE + 16 {
        return Err(Error::CorruptState);
    }
    match u16::from_le_bytes(arr(&file[..2])) {
        v @ (FORMAT_V1 | FORMAT_V2) => Ok(v),
        _ => Err(Error::CorruptState),
    }
}

/// The KDF parameters of a state file, if its header is one this version
/// opens; no password needed, so a picked file can be checked before use.
pub fn params(file: &[u8]) -> Result<KdfParams, Error> {
    state_version(file)?;
    let le = |i: usize| u32::from_le_bytes(arr(&file[i..i + 4]));
    let params = KdfParams {
        m_kib: le(2),
        t: le(6),
        p: le(10),
    };
    // Untrusted file (a backup from elsewhere): do not let it make us
    // allocate gigabytes or spin for minutes, on a phone least of all. Four
    // times the default memory leaves room to raise it later.
    if params.m_kib > 4 * KdfParams::DEFAULT.m_kib || params.t > 8 || params.p > 4 {
        return Err(Error::CorruptState);
    }
    Ok(params)
}

/// Parameters of a portable backup. Version 2 is local device-bound state and
/// is never accepted as a backup (ADR-070).
pub fn backup_params(file: &[u8]) -> Result<KdfParams, Error> {
    if state_version(file)? != FORMAT_V1 {
        return Err(Error::CorruptState);
    }
    params(file)
}

/// ADR-070: validate the fixed-size side file and return its platform payload
/// (`iv | ciphertext | tag`). The platform AEAD itself lives outside core.
pub fn parse_device_file(file: &[u8]) -> Result<&[u8], Error> {
    if file.len() != DEVICE_FILE || file.first() != Some(&DEVICE_FILE_VERSION) {
        return Err(Error::CorruptState);
    }
    Ok(&file[1..])
}

/// ADR-070: build the fixed-size side file around a platform payload.
pub fn device_file(payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() != DEVICE_PAYLOAD {
        return Err(Error::CorruptState);
    }
    Ok([&[DEVICE_FILE_VERSION], payload].concat())
}

/// The public AAD of the device-bound wrapper for this state file.
pub fn device_aad(file: &[u8]) -> Result<Vec<u8>, Error> {
    let id = file_id(file).ok_or(Error::CorruptState)?;
    Ok([DEVICE_AAD, &id].concat())
}

/// The public AAD of the device-bound wrapper for this key's public header.
pub fn device_aad_for_key(key: &FileKey) -> Result<Vec<u8>, Error> {
    device_aad(&key.header)
}

/// The real password slots. They are public inside a version-1 file, but
/// secret once version 2 has moved them into the device-bound wrapper.
pub fn slots(key: &FileKey) -> &[u8] {
    &key.slots
}

fn open_with_slots(
    password: &[u8],
    file: &[u8],
    slots: &[u8],
) -> Result<(FileKey, Zeroizing<Vec<u8>>), Error> {
    if slots.len() != DEVICE_SLOTS {
        return Err(Error::CorruptState);
    }
    let params = params(file)?;
    let (header, rest) = file.split_at(HEADER);
    let (nonce, body) = rest.split_at(NONCE);

    // Derive for both slots and decrypt the body exactly once on every path
    // (with a dummy key if needed): either password, or a wrong one, takes the
    // same time (ADR-003).
    let mut opened = Vec::with_capacity(2);
    for (i, slot) in slots.as_chunks::<SLOT>().0.iter().enumerate() {
        let (salt, rest) = slot.split_at(SALT);
        let (slot_nonce, wrapped) = rest.split_at(NONCE);
        let kek = derive(password, salt, params)?;
        if let Ok(inner) = aead(kek.as_slice())?.decrypt(&XNonce::from(arr(slot_nonce)), wrapped) {
            opened.push((i, Zeroizing::new(inner)));
        }
    }
    let duress = opened.iter().any(|(_, k)| k.as_slice() == DURESS);
    let real = opened.into_iter().find(|(_, k)| k.as_slice() != DURESS);
    let dek = real.as_ref().map_or(&[0u8; 32][..], |(_, k)| k.as_slice());
    let plain = aead(dek)?
        .decrypt(
            &XNonce::from(arr(nonce)),
            Payload {
                msg: body,
                aad: header,
            },
        )
        .ok();

    match (real, plain) {
        (Some((real, dek)), Some(plain)) => {
            let key = FileKey {
                header: header.to_vec(),
                slots: Zeroizing::new(slots.to_vec()),
                dek,
                previous: Vec::new(),
                real,
                params,
            };
            Ok((key, Zeroizing::new(plain)))
        }
        // The real password, but the body is damaged: never treat this as duress.
        (Some(_), None) => Err(Error::CorruptState),
        (None, _) if duress => Err(Error::Duress),
        (None, _) => Err(Error::WrongPassword),
    }
}

/// Open a portable version-1 file. Version 2 deliberately has no password
/// oracle in its public slots and needs [`open_device`].
pub fn open(password: &[u8], file: &[u8]) -> Result<(FileKey, Zeroizing<Vec<u8>>), Error> {
    if state_version(file)? != FORMAT_V1 {
        return Err(Error::CorruptState);
    }
    open_with_slots(password, file, &file[SLOTS_AT..HEADER])
}

/// Open version-2 device-bound state with the real slots returned by the
/// platform wrapper. `slots` is exactly 176 bytes; malformed input is an error.
pub fn open_device(
    password: &[u8],
    file: &[u8],
    slots: &[u8],
) -> Result<(FileKey, Zeroizing<Vec<u8>>), Error> {
    if state_version(file)? != FORMAT_V2 {
        return Err(Error::CorruptState);
    }
    open_with_slots(password, file, slots)
}

/// Decrypt a state body with an already unlocked key. Used for migration;
/// the header must be the one this key seals under.
pub fn open_body(key: &FileKey, file: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    state_version(file)?;
    let (header, rest) = file.split_at(HEADER);
    let (nonce, body) = rest.split_at(NONCE);
    if header != key.header {
        return Err(Error::CorruptState);
    }
    aead(key.dek.as_slice())?
        .decrypt(
            &XNonce::from(arr(nonce)),
            Payload {
                msg: body,
                aad: header,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::CorruptState)
}

/// ADR-070: the version-2 key for a version-1 one: random public
/// placeholder slots in the header; the real slots and the DEK move as they
/// are. The caller passes a key from `fresh_dek`, so a copy from before the
/// migration does not know that DEK (amendment 1), and seals the body under
/// the result.
pub fn device_key(key: &FileKey) -> Result<FileKey, Error> {
    if key_version(key) != FORMAT_V1 {
        return Err(Error::CorruptState);
    }
    let placeholders = [random::<SLOT>()?, random::<SLOT>()?];
    let mut header = Vec::with_capacity(HEADER);
    header.extend_from_slice(&FORMAT_V2.to_le_bytes());
    for v in [key.params.m_kib, key.params.t, key.params.p] {
        header.extend_from_slice(&v.to_le_bytes());
    }
    header.extend_from_slice(&placeholders[0]);
    header.extend_from_slice(&placeholders[1]);
    Ok(FileKey {
        header,
        slots: key.slots.clone(),
        dek: key.dek.clone(),
        previous: key.previous.clone(),
        real: key.real,
        params: key.params,
    })
}

/// `device_key` and the same plaintext sealed once under it.
pub fn migrate_to_device(key: &FileKey, plaintext: &[u8]) -> Result<(FileKey, Vec<u8>), Error> {
    let migrated = device_key(key)?;
    let file = seal(&migrated, plaintext)?;
    Ok((migrated, file))
}

fn derive(password: &[u8], salt: &[u8], p: KdfParams) -> Result<Zeroizing<[u8; 32]>, Error> {
    let params = Params::new(p.m_kib, p.t, p.p, Some(32)).map_err(|_| Error::CorruptState)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password, salt, key.as_mut_slice())
        .map_err(|_| Error::CorruptState)?;
    Ok(key)
}

fn aead(key: &[u8]) -> Result<XChaCha20Poly1305, Error> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::CorruptState)
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut buf = [0; N];
    getrandom::fill(&mut buf).map_err(|_| Error::Rng)?;
    Ok(buf)
}

/// Slices here always have the length the layout guarantees.
fn arr<const N: usize>(s: &[u8]) -> [u8; N] {
    let mut a = [0; N];
    a.copy_from_slice(s);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAST: KdfParams = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };

    #[test]
    fn adr_043_records_open_only_as_sealed() {
        let mut key = create(b"correct horse", FAST).unwrap();
        let rec = seal_record(&key, b"id1.0", b"part").unwrap();
        assert_eq!(rec.len(), 4 + RECORD_OVERHEAD);
        assert_eq!(
            open_record(&key, b"id1.0", &rec).unwrap().as_slice(),
            b"part"
        );
        // Another part's name, a flipped bit, a short record, another file.
        assert!(open_record(&key, b"id1.1", &rec).is_err());
        let mut bad = rec.clone();
        bad[30] ^= 1;
        assert!(open_record(&key, b"id1.0", &bad).is_err());
        assert!(open_record(&key, b"id1.0", &rec[..RECORD_OVERHEAD - 1]).is_err());
        let other = create(b"correct horse", FAST).unwrap();
        assert!(open_record(&other, b"id1.0", &rec).is_err());
        // A new password keeps the data key, so the spool stays readable.
        rekey(&mut key, b"battery staple").unwrap();
        assert_eq!(
            open_record(&key, b"id1.0", &rec).unwrap().as_slice(),
            b"part"
        );
    }

    #[test]
    fn roundtrip_and_wrong_password() {
        let key = create(b"correct horse", FAST).unwrap();
        let file = seal(&key, b"state").unwrap();
        let (key, plain) = open(b"correct horse", &file).unwrap();
        assert_eq!(plain.as_slice(), b"state");
        assert!(matches!(open(b"wrong", &file), Err(Error::WrongPassword)));
        // Resealing with the kept key needs no password and opens the same way.
        let file = seal(&key, b"state 2").unwrap();
        assert_eq!(
            open(b"correct horse", &file).unwrap().1.as_slice(),
            b"state 2"
        );
    }

    #[test]
    fn duress_password_is_recognised_and_main_still_works() {
        let mut key = create(b"main password", FAST).unwrap();
        let plain_len = seal(&key, b"state").unwrap().len();
        set_duress(&mut key, Some(b"duress password")).unwrap();
        let file = seal(&key, b"state").unwrap();
        assert_eq!(
            file.len(),
            plain_len,
            "duress must not change the file shape"
        );

        assert!(matches!(
            open(b"duress password", &file),
            Err(Error::Duress)
        ));
        assert!(matches!(open(b"wrong", &file), Err(Error::WrongPassword)));
        let (mut key, plain) = open(b"main password", &file).unwrap();
        assert_eq!(plain.as_slice(), b"state");

        // A damaged body with the real password is corruption, not duress.
        let mut bad = file.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(matches!(
            open(b"main password", &bad),
            Err(Error::CorruptState)
        ));

        set_duress(&mut key, None).unwrap();
        let file = seal(&key, b"state").unwrap();
        assert!(matches!(
            open(b"duress password", &file),
            Err(Error::WrongPassword)
        ));
    }

    #[test]
    fn rekey_changes_the_main_password_and_keeps_duress() {
        let mut key = create(b"old main", FAST).unwrap();
        set_duress(&mut key, Some(b"the duress one")).unwrap();
        assert!(opens_duress(&key, b"the duress one").unwrap());
        assert!(!opens_duress(&key, b"old main").unwrap());
        rekey(&mut key, b"new main").unwrap();
        let file = seal(&key, b"state").unwrap();
        assert!(matches!(
            open(b"old main", &file),
            Err(Error::WrongPassword)
        ));
        assert_eq!(open(b"new main", &file).unwrap().1.as_slice(), b"state");
        assert!(matches!(open(b"the duress one", &file), Err(Error::Duress)));
    }

    #[test]
    fn both_passwords_take_the_same_time() {
        use std::time::Instant;
        let params = KdfParams {
            m_kib: 8 * 1024,
            t: 1,
            p: 1,
        };
        let mut key = create(b"main password", params).unwrap();
        set_duress(&mut key, Some(b"duress password")).unwrap();
        // Argon2 dominates. Only a successful open also runs the ChaCha20 keystream
        // over the body, so huge bodies add a size-dependent difference (ADR-003).
        let file = seal(&key, &vec![0; 16 << 10]).unwrap();
        let time = |pw: &[u8]| {
            let t = Instant::now();
            let _ = open(pw, &file);
            t.elapsed().as_secs_f64()
        };
        let _ = time(b"warm up");
        let (main, duress, wrong) = (
            time(b"main password"),
            time(b"duress password"),
            time(b"wrong"),
        );
        for other in [duress, wrong] {
            let ratio = main / other;
            assert!((0.5..2.0).contains(&ratio), "main {main} vs {other}");
        }
    }

    #[test]
    fn costly_kdf_params_from_a_file_are_refused() {
        let file = seal(&create(b"pw", FAST).unwrap(), b"state").unwrap();
        // m_kib at 2, t at 6, p at 10: each past its cap, refused before any work.
        for (at, value) in [(2, 4 * 64 * 1024 + 1), (6, 9), (10, 5)] {
            let mut bad = file.clone();
            bad[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
            assert!(
                matches!(open(b"pw", &bad), Err(Error::CorruptState)),
                "offset {at}"
            );
        }
    }

    #[test]
    fn any_bit_flip_is_rejected() {
        let file = seal(&create(b"pw", FAST).unwrap(), b"state").unwrap();
        // Skip the KDF params: changing them only changes the derived key, also rejected,
        // but huge values would make the test slow.
        for i in (14..file.len()).step_by(7) {
            let mut bad = file.clone();
            bad[i] ^= 1;
            assert!(open(b"pw", &bad).is_err(), "byte {i}");
        }
        assert!(open(b"pw", &file[..file.len() - 1]).is_err());
    }

    #[test]
    fn version_2_moves_the_password_oracle_out_of_the_public_file() {
        let mut key = create(b"main password", FAST).unwrap();
        set_duress(&mut key, Some(b"duress password")).unwrap();
        let v1 = seal(&key, b"state").unwrap();
        let real_slots = slots(&key).to_vec();
        let plain = open(b"main password", &v1).unwrap().1;
        let (key, v2) = migrate_to_device(&key, &plain).unwrap();

        assert_eq!(state_version(&v2).unwrap(), 2);
        assert!(backup_params(&v2).is_err(), "v2 is never a portable backup");
        assert_ne!(&v2[SLOTS_AT..HEADER], real_slots.as_slice());
        assert!(matches!(
            open(b"main password", &v2),
            Err(Error::CorruptState)
        ));
        assert!(matches!(
            open_device(b"wrong", &v2, &real_slots),
            Err(Error::WrongPassword)
        ));
        assert!(matches!(
            open_device(b"duress password", &v2, &real_slots),
            Err(Error::Duress)
        ));
        assert_eq!(
            open_device(b"main password", &v2, &real_slots)
                .unwrap()
                .1
                .as_slice(),
            b"state"
        );
        assert_eq!(slots(&key), real_slots.as_slice());
    }

    #[test]
    fn version_2_password_slots_change_without_changing_the_public_header() {
        let key = create(b"old main", FAST).unwrap();
        let file = seal(&key, b"state").unwrap();
        let plain = open(b"old main", &file).unwrap().1;
        let (mut key, v2) = migrate_to_device(&key, &plain).unwrap();
        let public = v2[..HEADER].to_vec();

        rekey(&mut key, b"new main").unwrap();
        set_duress(&mut key, Some(b"the duress one")).unwrap();
        let resealed = seal(&key, b"state 2").unwrap();
        assert_eq!(&resealed[..HEADER], public.as_slice());
        assert!(matches!(
            open_device(b"old main", &resealed, slots(&key)),
            Err(Error::WrongPassword)
        ));
        assert_eq!(
            open_device(b"new main", &resealed, slots(&key))
                .unwrap()
                .1
                .as_slice(),
            b"state 2"
        );
        assert!(matches!(
            open_device(b"the duress one", &resealed, slots(&key)),
            Err(Error::Duress)
        ));
    }

    #[test]
    fn device_file_parser_is_exact_and_never_panics() {
        let payload = vec![7; DEVICE_PAYLOAD];
        let file = device_file(&payload).unwrap();
        assert_eq!(file.len(), DEVICE_FILE);
        assert_eq!(parse_device_file(&file).unwrap(), payload.as_slice());
        assert!(device_file(&payload[..DEVICE_PAYLOAD - 1]).is_err());
        assert!(device_file(&[payload.as_slice(), &[0]].concat()).is_err());
        assert!(parse_device_file(&file[..DEVICE_FILE - 1]).is_err());
        assert!(parse_device_file(&[file.as_slice(), &[0]].concat()).is_err());
        let mut wrong_version = file.clone();
        wrong_version[0] = 2;
        assert!(parse_device_file(&wrong_version).is_err());
    }
}

//! Public signatures outside chat (ADR-076).
use super::{Client, Ed25519Key, Ed25519PublicKey, Ed25519Signature, Error, fingerprint};

pub const MAX_DATA: usize = 1 << 20;
pub const MAX_BLOCK: usize = 512;
pub const MAX_CLEAR: usize = MAX_DATA + 1024;
const CONTEXT: &[u8] = b"termchat-sign-v1";
const BEGIN: &str = "-----BEGIN TERMCHAT SIGNED MESSAGE-----\n";
const SIGNATURE: &str = "-----BEGIN TERMCHAT SIGNATURE-----\n";

fn message(data: &[u8], detached: bool) -> Result<Vec<u8>, Error> {
    if data.len() > MAX_DATA
        || (!detached
            && (std::str::from_utf8(data).is_err()
                || data.contains(&0)
                || data.contains(&b'\r')
                || data
                    .split(|&b| b == b'\n')
                    .any(|line| line.len() > 65536 || line.starts_with(b"-----"))))
    {
        return Err(Error::BadSignature);
    }
    Ok([CONTEXT, &[u8::from(detached)], data].concat())
}

fn block(key: Ed25519PublicKey, signature: Ed25519Signature) -> String {
    format!(
        "{SIGNATURE}Version: 1\nKey: {}\nFingerprint: {}\nSignature: {}\n-----END TERMCHAT SIGNATURE-----\n",
        key.to_base64(),
        fingerprint(key.as_bytes()),
        signature.to_base64()
    )
}

impl Client {
    /// Return only the small signature block, including for daemon replies.
    pub fn sign_external(&self, data: &[u8], detached: bool) -> Result<String, Error> {
        let signature = self.account.sign(message(data, detached)?);
        Ok(block(self.account.ed25519_key(), signature))
    }
}

/// The framing LF is additional even if the text ended in LF.
pub fn clearsign(data: &[u8], signature: &str) -> Vec<u8> {
    [BEGIN.as_bytes(), data, b"\n", signature.as_bytes()].concat()
}

pub fn verify_clear(input: &[u8]) -> Result<Ed25519Key, Error> {
    if input.len() > MAX_CLEAR {
        return Err(Error::BadSignature);
    }
    let body = std::str::from_utf8(input)
        .ok()
        .and_then(|s| s.strip_prefix(BEGIN))
        .ok_or(Error::BadSignature)?;
    let delimiter = body.find("\n-----").ok_or(Error::BadSignature)?;
    let (text, tail) = body.split_at(delimiter);
    let armor = tail.strip_prefix('\n').ok_or(Error::BadSignature)?;
    verify(text.as_bytes(), armor.as_bytes(), false)
}

pub fn verify(data: &[u8], armor: &[u8], detached: bool) -> Result<Ed25519Key, Error> {
    if armor.len() > MAX_BLOCK {
        return Err(Error::BadSignature);
    }
    let mut lines = std::str::from_utf8(armor)
        .map_err(|_| Error::BadSignature)?
        .split('\n');
    let key = lines
        .nth(2)
        .and_then(|s| s.strip_prefix("Key: "))
        .filter(|s| s.len() == 43)
        .and_then(|s| Ed25519PublicKey::from_base64(s).ok())
        .ok_or(Error::BadSignature)?;
    let sig = lines
        .nth(1)
        .and_then(|s| s.strip_prefix("Signature: "))
        .filter(|s| s.len() == 86)
        .and_then(|s| Ed25519Signature::from_base64(s).ok())
        .ok_or(Error::BadSignature)?;
    // One canonical encoding checks all headers, fingerprint, padding and EOF.
    if block(key, sig).as_bytes() != armor {
        return Err(Error::BadSignature);
    }
    key.verify(&message(data, detached)?, &sig)
        .map_err(|_| Error::BadSignature)?;
    Ok(*key.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ADMINS_CONTEXT, DEVICES_CONTEXT, ID_CONTEXT, MODERATORS_CONTEXT, OTK_CONTEXT,
        RESIGN_CONTEXT, ROSTER_CONTEXT, proto,
    };

    #[test]
    fn exact_bytes_and_domains() -> Result<(), Error> {
        let mut c = Client::default();
        for bytes in [b"".as_slice(), b"x", b"x \n", b"\n\n"] {
            let s = c.sign_external(bytes, false)?;
            let clear = clearsign(bytes, &s);
            assert_eq!(verify_clear(&clear)?, c.ed25519());
            assert!(verify(bytes, s.as_bytes(), true).is_err());
            assert!(verify(b"y", s.as_bytes(), false).is_err());
            let d = c.sign_external(bytes, true)?;
            assert_eq!(verify(bytes, d.as_bytes(), true)?, c.ed25519());
            assert!(verify_clear(&clearsign(bytes, &d)).is_err());
        }
        let otk = c.one_time_keys(1).remove(0);
        let external = c.sign_external(&otk.key, true)?;
        let other = Client::default().account.ed25519_key();
        let raw = c.account.sign(message(&otk.key, true)?);
        assert!(
            super::super::verify(&c.ed25519(), OTK_CONTEXT, &otk.key, &raw.to_bytes()).is_err()
        );
        assert!(verify(&otk.key, block(other, raw).as_bytes(), true).is_err());
        let old = c.account.sign([OTK_CONTEXT, &otk.key].concat());
        assert!(
            verify(
                &otk.key,
                block(c.account.ed25519_key(), old).as_bytes(),
                true
            )
            .is_err()
        );
        assert!(
            verify(
                &otk.key,
                external
                    .replace("Fingerprint: ", "Fingerprint: 0")
                    .as_bytes(),
                true
            )
            .is_err()
        );
        for ctx in [
            ID_CONTEXT,
            OTK_CONTEXT,
            ROSTER_CONTEXT,
            ADMINS_CONTEXT,
            MODERATORS_CONTEXT,
            RESIGN_CONTEXT,
            proto::DEVICE_PROOF_CONTEXT,
            DEVICES_CONTEXT,
        ] {
            assert!(!ctx.starts_with(CONTEXT) && !CONTEXT.starts_with(ctx));
        }
        Ok(())
    }

    #[test]
    fn strict_input() -> Result<(), Error> {
        let c = Client::default();
        for data in [
            b"\xff".as_slice(),
            b"\0",
            b"x\r\n",
            b"x\n-----",
            &vec![b'x'; 65537],
        ] {
            assert!(c.sign_external(data, false).is_err());
            let d = c.sign_external(data, true)?;
            assert_eq!(verify(data, d.as_bytes(), true)?, c.ed25519());
        }
        c.sign_external(&[b'x'; 65536], false)?;
        c.sign_external(&vec![0; MAX_DATA], true)?;
        assert!(c.sign_external(&vec![0; MAX_DATA + 1], true).is_err());
        let sig = c.sign_external(b"x", false)?;
        for bad in [
            sig.trim_end().to_owned(),
            sig.replace("Version: 1", "Version: 2"),
            sig.replace("Key: ", "Extra: x\nKey: "),
            sig.replace('\n', "\r\n"),
            sig.replace("Key: ", "Key: !"),
            format!("{sig}x"),
            c.sign_external(b"z", false)?,
        ] {
            assert!(verify_clear(&clearsign(b"x", &bad)).is_err());
        }
        Ok(())
    }
}

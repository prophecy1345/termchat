//! ADR-076. Verify bytes locally. Only signing and contact lookup need an identity.
use super::{Args, Engine, Fail, Path, fail, lock, unlock};
use std::io::{Read, Write};
use termchat_core::{fingerprint, proto::Ed25519Key, signature};

#[cfg(unix)]
const DISABLED: &str = "signing disabled: restart termchat daemon with --allow-sign";

fn read(path: Option<&String>, limit: usize, code: i32) -> Result<Vec<u8>, Fail> {
    let input: Box<dyn Read> = match path {
        Some(p) => Box::new(std::fs::File::open(p).map_err(io)?),
        None => Box::new(std::io::stdin().lock()),
    };
    let mut bytes = Vec::new();
    input
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > limit {
        return fail(code, "signature input too large (data limit 1 MiB)");
    }
    Ok(bytes)
}

fn io(e: std::io::Error) -> Fail {
    Fail(1, e.to_string())
}

fn sign(e: &Engine, bytes: &[u8], detached: bool) -> Result<String, Fail> {
    if !e.is_primary() {
        return fail(1, "sign on your main device");
    }
    const TEXT_ERROR: &str =
        "need UTF-8 with LF, lines up to 64 KiB, no NUL or ----- prefix. Try --detached";
    e.core()
        .sign_external(bytes, detached)
        .map_err(|_| Fail(1, TEXT_ERROR.into()))
}

fn lookup(e: &Engine, key: &Ed25519Key) -> Option<(String, bool)> {
    let c = e.signature_contact(key)?;
    Some((e.name(c), c.verified))
}

#[cfg(unix)]
pub(super) fn answer(
    e: &Engine,
    request: &serde_json::Value,
    allow_sign: bool,
) -> Result<serde_json::Value, Fail> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::json;
    let invalid = || Fail(2, "invalid signature request".into());
    if request["cmd"] == "sign" {
        if !allow_sign {
            return fail(1, DISABLED);
        }
        let detached = request["detached"].as_bool().ok_or_else(invalid)?;
        let data = STANDARD
            .decode(request["data"].as_str().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        if data.len() > signature::MAX_DATA {
            return Err(invalid());
        }
        Ok(json!({"block":sign(e,&data,detached)?}))
    } else {
        let key: Ed25519Key =
            serde_json::from_value(request["key"].clone()).map_err(|_| invalid())?;
        Ok(json!({"contact":lookup(e,&key)}))
    }
}

#[cfg(unix)]
async fn remote(
    stream: tokio::net::UnixStream,
    request: serde_json::Value,
) -> Result<serde_json::Value, Fail> {
    let line = super::daemon::exchange(stream, &request)
        .await
        .map_err(|why| Fail(1, why))?;
    let v: serde_json::Value = serde_json::from_str(&line).map_err(|_| bad_reply())?;
    if v["ok"] != true {
        return fail(
            1,
            v["error"]
                .as_str()
                .unwrap_or("daemon refused signature request"),
        );
    }
    Ok(v)
}

#[cfg(unix)]
fn bad_reply() -> Fail {
    Fail(1, "invalid daemon response".into())
}

fn local<T>(a: &Args, path: &Path, f: impl FnOnce(&Engine) -> Result<T, Fail>) -> Result<T, Fail> {
    let _lock = lock(path).map_err(|err| {
        if a.command == "sign" {
            Fail(
                1,
                "identity busy. If using a daemon, restart termchat daemon with --allow-sign"
                    .into(),
            )
        } else {
            err
        }
    })?;
    if !path.exists() {
        return fail(1, "no identity here yet: run termchat init first");
    }
    let e = unlock(a, path)?;
    f(&e)
}

async fn sign_block(a: &Args, path: &Path, data: &[u8]) -> Result<String, Fail> {
    #[cfg(unix)]
    if let Ok(stream) = connect().await {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let v = remote(
            stream,
            serde_json::json!({"cmd":"sign","detached":a.detached,"data":STANDARD.encode(data)}),
        )
        .await?;
        let block = v["block"].as_str().ok_or_else(bad_reply)?;
        signature::verify(data, block.as_bytes(), a.detached).map_err(|_| bad_reply())?;
        return Ok(block.to_owned());
    }
    local(a, path, |e| sign(e, data, a.detached))
}

#[cfg(unix)]
async fn connect() -> std::io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(super::data::home().join(super::daemon::SOCKET)).await
}

async fn contact(a: &Args, path: &Path, key: &Ed25519Key) -> Result<Option<(String, bool)>, Fail> {
    #[cfg(unix)]
    if let Ok(stream) = connect().await {
        let v = remote(
            stream,
            serde_json::json!({"cmd":"signature_contact","key":key}),
        )
        .await?;
        return serde_json::from_value(v["contact"].clone()).map_err(|_| bad_reply());
    }
    local(a, path, |e| Ok(lookup(e, key)))
}

pub(super) async fn run(a: &Args, path: &Path) -> Result<(), Fail> {
    let files = &a.positional;
    if a.command == "sign" {
        let data = read(files.first(), signature::MAX_DATA, 1)?;
        let block = sign_block(a, path, &data).await?;
        return if a.detached {
            let file = files
                .first()
                .ok_or_else(|| Fail(2, "missing file".into()))?;
            std::fs::File::create_new(format!("{file}.tcsig"))
                .and_then(|mut f| f.write_all(block.as_bytes()))
                .map_err(io)
        } else {
            let mut out = std::io::stdout().lock();
            out.write_all(&signature::clearsign(&data, &block))
                .and_then(|()| out.flush())
                .map_err(io)
        };
    }
    let key = if let [file, sig] = files.as_slice() {
        signature::verify(
            &read(Some(file), signature::MAX_DATA, 7)?,
            &read(Some(sig), signature::MAX_BLOCK, 7)?,
            true,
        )
    } else {
        signature::verify_clear(&read(files.first(), signature::MAX_CLEAR, 7)?)
    }
    .map_err(|_| Fail(7, "bad signature or invalid format".into()))?;
    let (who, verified) = if a.contacts {
        match contact(a, path, &key).await? {
            Some((name, v)) => (
                format!(
                    " from {name:?} ({})",
                    if v { "verified" } else { "not verified" }
                ),
                v,
            ),
            None => (" (not a contact)".into(), false),
        }
    } else {
        (" (contacts not checked)".into(), false)
    };
    writeln!(
        std::io::stdout().lock(),
        "good signature{who}\nFingerprint: {}",
        fingerprint(&key)
    )
    .map_err(io)?;
    if verified { Ok(()) } else { fail(6, "") }
}

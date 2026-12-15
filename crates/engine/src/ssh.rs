//! ADR-082: OpenSSH public key lines in a message, and what adding one to
//! `~/.ssh` would change. No IO: the caller reads and writes the file.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use termchat_core::proto::{MAX_TEXT_BYTES, is_unsafe_char};

/// Keys offered from one message, at most.
pub const MAX_KEYS: usize = 8;
const MAX_BLOB: usize = 16 * 1024;
const MAX_COMMENT: usize = 256;
const KINDS: [&str; 7] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
    "ssh-rsa",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    AuthorizedKeys,
    KnownHosts,
}

impl File {
    /// The file under `~/.ssh`.
    pub fn name(self) -> &'static str {
        match self {
            File::AuthorizedKeys => "authorized_keys",
            File::KnownHosts => "known_hosts",
        }
    }
}

/// One recognised line. Public keys only: nothing here is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshKey {
    /// For known_hosts: the host field, comma-separated names.
    pub hosts: Option<String>,
    pub kind: &'static str,
    /// Canonical Base64 of the key blob.
    pub data: String,
    pub comment: Option<String>,
    blob: Vec<u8>,
}

impl SshKey {
    pub fn file(&self) -> File {
        match self.hosts {
            Some(_) => File::KnownHosts,
            None => File::AuthorizedKeys,
        }
    }

    /// The line to write, rebuilt from its parts: what the dialog shows.
    pub fn line(&self) -> String {
        let parts = [
            self.hosts.as_deref(),
            Some(self.kind),
            Some(&self.data),
            self.comment.as_deref(),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    }

    /// As `ssh` and `ssh-keygen -l` print it.
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.blob)
    }
}

fn fingerprint(blob: &[u8]) -> String {
    format!(
        "SHA256:{}",
        STANDARD_NO_PAD.encode(termchat_core::sha256(blob))
    )
}

/// The key lines of a message, each a whole line, in order, without repeats.
pub fn find(text: &str) -> Vec<SshKey> {
    let mut keys: Vec<SshKey> = Vec::new();
    if text.len() > MAX_TEXT_BYTES {
        return keys;
    }
    for key in text.lines().filter_map(|l| parse(l.trim_matches(' '))) {
        if keys.len() == MAX_KEYS {
            break;
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn parse(line: &str) -> Option<SshKey> {
    if line.chars().any(|c| c.is_control() || is_unsafe_char(c)) {
        return None;
    }
    let mut words = line.split(' ').filter(|w| !w.is_empty());
    let first = words.next()?;
    let (hosts, kind) = match KINDS.iter().find(|k| **k == first) {
        Some(kind) => (None, *kind),
        None => {
            hosts_ok(first).then_some(())?;
            let second = words.next()?;
            (
                Some(first.to_string()),
                *KINDS.iter().find(|k| **k == second)?,
            )
        }
    };
    let data = words.next()?;
    let blob = STANDARD.decode(data).ok()?;
    if blob.len() > MAX_BLOB || STANDARD.encode(&blob) != data || !names(&blob, kind) {
        return None;
    }
    let comment = words.collect::<Vec<_>>().join(" ");
    if comment.len() > MAX_COMMENT {
        return None;
    }
    Some(SshKey {
        hosts,
        kind,
        data: data.to_string(),
        comment: (!comment.is_empty()).then_some(comment),
        blob,
    })
}

/// The blob starts with its type as an SSH string, as `ssh-keygen` checks.
fn names(blob: &[u8], kind: &str) -> bool {
    let len = u32::try_from(kind.len()).map(u32::to_be_bytes);
    matches!(len, Ok(len) if blob.len() > 4 + kind.len()
        && blob[..4] == len
        && &blob[4..4 + kind.len()] == kind.as_bytes())
}

/// authorized_keys options without `=`: a line starting with one is a user
/// key with options, not a host key.
const OPTIONS: [&str; 14] = [
    "agent-forwarding",
    "cert-authority",
    "no-agent-forwarding",
    "no-port-forwarding",
    "no-pty",
    "no-touch-required",
    "no-user-rc",
    "no-x11-forwarding",
    "port-forwarding",
    "pty",
    "restrict",
    "user-rc",
    "verify-required",
    "x11-forwarding",
];

/// Plain names, addresses and `[host]:port`: no wildcards, hashes or markers.
fn hosts_ok(field: &str) -> bool {
    field.len() <= 1024
        && field.split(',').all(|host| {
            if OPTIONS.contains(&host.to_ascii_lowercase().as_str()) {
                return false;
            }
            let plain = |h: &str| {
                !h.is_empty()
                    && h.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
            };
            match host.strip_prefix('[') {
                None => plain(host),
                Some(rest) => rest.split_once("]:").is_some_and(|(name, port)| {
                    plain(name)
                        && !port.starts_with('0')
                        && port.parse::<u16>().is_ok_and(|p| p > 0)
                }),
            }
        })
}

/// What a message's menu offers for the keys in it.
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    None,
    /// Keys from an accepted contact that is not verified yet.
    Verify,
    Keys(Vec<SshKey>),
}

/// What adding `key` to the file's current content would do.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// Append these bytes.
    Append(String),
    /// The key is there already; nothing to write.
    Already,
    /// known_hosts holds another key of this type for the host: the old
    /// fingerprints, and the whole file with the new line in their place.
    Replace { old: Vec<String>, content: String },
}

pub fn change(existing: &str, key: &SshKey) -> Change {
    let mut append = String::new();
    if !existing.is_empty() && !existing.ends_with('\n') {
        append.push('\n');
    }
    append.push_str(&key.line());
    append.push('\n');
    let Some(hosts) = &key.hosts else {
        // A commented-out key is switched off, not present.
        let present = existing.lines().any(|l| {
            let words: Vec<_> = l.split_whitespace().collect();
            words.first().is_some_and(|w| !w.starts_with('#'))
                && words
                    .windows(2)
                    .any(|w| w[0] == key.kind && w[1] == key.data)
        });
        return if present {
            Change::Already
        } else {
            Change::Append(append)
        };
    };
    let ours: Vec<&str> = hosts.split(',').collect();
    let mut old = Vec::new();
    let mut kept = String::new();
    for line in existing.split_inclusive('\n') {
        let mut words = line.split_whitespace();
        let (Some(field), Some(kind), Some(data)) = (words.next(), words.next(), words.next())
        else {
            kept.push_str(line);
            continue;
        };
        let theirs: Vec<&str> = field.split(',').collect();
        // Comments, markers and hashed hosts never match a plain host.
        if kind != key.kind || !theirs.iter().any(|h| ours.contains(h)) {
            kept.push_str(line);
            continue;
        }
        if data == key.data {
            if ours.iter().all(|h| theirs.contains(h)) {
                return Change::Already;
            }
            kept.push_str(line);
            continue;
        }
        old.push(
            STANDARD
                .decode(data)
                .map_or_else(|_| "an unreadable key".into(), |b| fingerprint(&b)),
        );
        // A line that also names other hosts stays: their key is not ours to drop.
        if !theirs.iter().all(|h| ours.contains(h)) {
            kept.push_str(line);
        }
    }
    if old.is_empty() {
        return Change::Append(append);
    }
    if !kept.is_empty() && !kept.ends_with('\n') {
        kept.push('\n');
    }
    kept.push_str(&key.line());
    kept.push('\n');
    Change::Replace { old, content: kept }
}

/// `~/.ssh` of the person running the app.
pub fn ssh_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(|h| std::path::Path::new(&h).join(".ssh"))
}

const MAX_FILE: u64 = 4 << 20;

/// The file's content; empty if it is not there yet. Only a regular file,
/// or a link to one, is read.
pub fn read(dir: &std::path::Path, file: File) -> Result<String, String> {
    let path = dir.join(file.name());
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(format!(
            "{} is not a regular file of a sane size",
            path.display()
        ));
    }
    // A link may lead only to a file of the folder's owner (ADR-082).
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if std::fs::metadata(dir).map(|d| d.uid()).ok() != Some(meta.uid()) {
            return Err(format!("{} belongs to another user", path.display()));
        }
    }
    std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Writes `change` as planned from what `read` gave: appends one line, or
/// replaces the whole file through a temporary file and a rename.
pub fn write(dir: &std::path::Path, file: File, change: &Change) -> Result<(), String> {
    use std::io::Write as _;
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", dir.join(file.name()).display());
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    if !dir.is_dir() {
        builder.create(dir).map_err(fail)?;
    }
    let path = dir.join(file.name());
    let mut open = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    match change {
        Change::Already => Ok(()),
        Change::Append(more) => {
            let mut f = open.append(true).create(true).open(&path).map_err(fail)?;
            f.write_all(more.as_bytes())
                .and_then(|()| f.sync_all())
                .map_err(fail)
        }
        Change::Replace { content, .. } => {
            // The real file, so a link to it stays a link.
            let real = std::fs::canonicalize(&path).map_err(fail)?;
            let temp =
                real.with_file_name(format!(".{}.termchat-{}", file.name(), std::process::id()));
            let mut f = open
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(fail)?;
            let done = std::fs::metadata(&real)
                .and_then(|m| f.set_permissions(m.permissions()))
                .and_then(|()| f.write_all(content.as_bytes()))
                .and_then(|()| f.sync_all())
                .and_then(|()| std::fs::rename(&temp, &real));
            if done.is_err() {
                let _ = std::fs::remove_file(&temp);
            }
            done.map_err(fail)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAII2Iasfo7+3nM55javU7sVWd2KzuQIHoyo5mFi+SDHvU";
    const ED_FP: &str = "SHA256:iQmh2Bqi+35sZv2Ikn8ytPazOF86oew1D+EWz3i9NLU";
    const EC: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBFllbMevpoAZmQAbKCu8/6e29Q2QaR+3CuNkkuLd6Xls3QkL7LTOjApK8AN4XZ7tVqTMX9mDQSbdw8EVyceYTC0=";
    const EC_FP: &str = "SHA256:yNTRyP7ENvgq9MMD/6Kyiolg+vN5Pbq6v1viCTCJR3g";

    fn one(text: &str) -> SshKey {
        let keys = find(text);
        assert_eq!(keys.len(), 1, "{text}");
        keys.into_iter().next().unwrap()
    }

    #[test]
    fn user_and_host_keys_with_ssh_keygen_fingerprints() {
        let k = one(&format!("here:\n  {ED} alice@laptop  \nthanks"));
        assert_eq!(k.file(), File::AuthorizedKeys);
        assert_eq!(k.line(), format!("{ED} alice@laptop"));
        assert_eq!(k.fingerprint(), ED_FP);
        let h = one(&format!(
            "build.example.org,10.0.0.5,[git.example.org]:2222 {EC}"
        ));
        assert_eq!(h.file(), File::KnownHosts);
        assert_eq!(h.fingerprint(), EC_FP);
        assert_eq!(
            h.line(),
            format!("build.example.org,10.0.0.5,[git.example.org]:2222 {EC}")
        );
        assert_eq!(one(&format!("fe80::1 {ED}")).file(), File::KnownHosts);
    }

    #[test]
    fn refuses_what_it_must_not_offer() {
        let blob = ED.split(' ').nth(1).unwrap();
        for bad in [
            format!("command=\"rm -rf /\" {ED}"),
            format!("from=\"*\" {ED}"),
            format!("restrict {ED}"),
            format!("no-pty,no-X11-forwarding {ED}"),
            format!("* {ED}"),
            format!("*.example.org {ED}"),
            format!("!bad,good {ED}"),
            format!("@cert-authority *.example.org {ED}"),
            format!("@revoked host {ED}"),
            format!("|1|c2FsdA==|aGFzaA== {ED}"),
            format!("[host]:0 {ED}"),
            format!("[host]:99999 {ED}"),
            format!("[host] {ED}"),
            format!("a,,b {ED}"),
            format!("ssh-dss {blob}"),
            format!("ssh-ed25519-cert-v01@openssh.com {blob}"),
            format!("ecdsa-sha2-nistp256 {blob}"),
            format!("ssh-ed25519 {}", &blob[..blob.len() - 1]),
            format!("ssh-ed25519 {blob}="),
            format!("{ED}\tcomment"),
            format!("{ED} comment\u{202e}gpj"),
            format!("{ED} {}", "c".repeat(MAX_COMMENT + 1)),
            "ssh-ed25519".into(),
            format!("ssh-ed25519 {}", STANDARD.encode([0u8; 3])),
            format!("text before {ED}"),
        ] {
            assert!(find(&bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn at_most_eight_without_repeats() {
        let host = |n: usize| format!("h{n} {ED}");
        let text: Vec<String> = (0..12).map(host).chain([ED.into(), ED.into()]).collect();
        assert_eq!(find(&text.join("\n")).len(), MAX_KEYS);
        assert_eq!(find(&format!("{ED}\n{ED}")).len(), 1);
        assert!(find(&format!("{ED}\n{}", "x".repeat(MAX_TEXT_BYTES))).is_empty());
    }

    #[test]
    fn authorized_keys_appends_once() {
        let k = one(&format!("{ED} alice@laptop"));
        assert_eq!(
            change("", &k),
            Change::Append(format!("{ED} alice@laptop\n"))
        );
        assert_eq!(
            change("ssh-rsa AAAA x", &k),
            Change::Append(format!("\n{ED} alice@laptop\n"))
        );
        assert_eq!(
            change(&format!("# mine\nrestrict {ED} other\n"), &k),
            Change::Already
        );
        assert!(matches!(
            change(&format!("# {ED} off\n"), &k),
            Change::Append(_)
        ));
    }

    #[test]
    fn writes_append_and_replace_on_disk() {
        let dir = std::env::temp_dir().join(format!("termchat-ssh-io-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ssh = dir.join(".ssh");
        let user = one(&format!("{ED} alice@laptop"));
        assert_eq!(read(&ssh, File::AuthorizedKeys).unwrap(), "");
        let plan = change("", &user);
        write(&ssh, File::AuthorizedKeys, &plan).unwrap();
        let now = read(&ssh, File::AuthorizedKeys).unwrap();
        assert_eq!(now, format!("{ED} alice@laptop\n"));
        assert_eq!(change(&now, &user), Change::Already);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode =
                |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&ssh), 0o700);
            assert_eq!(mode(&ssh.join("authorized_keys")), 0o600);
        }
        let host = one(&format!("a.example {EC}"));
        std::fs::write(
            ssh.join("known_hosts"),
            "# x\na.example ecdsa-sha2-nistp256 AAAA\n",
        )
        .unwrap();
        let before = read(&ssh, File::KnownHosts).unwrap();
        let plan = change(&before, &host);
        assert!(matches!(plan, Change::Replace { .. }));
        write(&ssh, File::KnownHosts, &plan).unwrap();
        assert_eq!(
            read(&ssh, File::KnownHosts).unwrap(),
            format!("# x\na.example {EC}\n")
        );
        assert_eq!(
            std::fs::read_dir(&ssh).unwrap().count(),
            2,
            "no temporary file left"
        );
        std::fs::create_dir(ssh.join("dir")).unwrap();
        assert!(read(&ssh.join("dir"), File::KnownHosts).unwrap().is_empty());
        std::fs::create_dir(ssh.join("dir").join("known_hosts")).unwrap();
        assert!(read(&ssh.join("dir"), File::KnownHosts).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn known_hosts_appends_finds_and_replaces() {
        let k = one(&format!("a.example {ED}"));
        assert_eq!(
            change("b.example ssh-rsa AAAA\n", &k),
            Change::Append(format!("a.example {ED}\n"))
        );
        assert_eq!(change(&format!("a.example,a2 {ED}\n"), &k), Change::Already);
        // Another type for the same host is no conflict: ssh keeps one per type.
        assert!(matches!(
            change(&format!("a.example {EC}\n"), &k),
            Change::Append(_)
        ));
        let ec = one(&format!("a.example {EC}"));
        assert_eq!(
            change(&format!("# a.example\nb.example {EC}"), &ec),
            Change::Append(format!("\na.example {EC}\n"))
        );
        let changed = "# keep\na.example ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBAAA\na.example,b.example ecdsa-sha2-nistp256 AAAA\n|1|x|y ecdsa-sha2-nistp256 AAAA\n";
        let Change::Replace { old, content } = change(changed, &ec) else {
            panic!("a changed host key must be offered as a replacement");
        };
        assert_eq!(old.len(), 2);
        assert_eq!(
            content,
            format!(
                "# keep\na.example,b.example ecdsa-sha2-nistp256 AAAA\n|1|x|y ecdsa-sha2-nistp256 AAAA\na.example {EC}\n"
            )
        );
    }
}

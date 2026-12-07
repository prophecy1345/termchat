//! The new-message sound (ADR-008). Nothing from the message, not even the
//! sender's name, reaches another program.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// At most one sound this often, so a burst of messages is not noise.
pub const SOUND_GAP: Duration = Duration::from_secs(2);

/// A custom sound is accepted up to this size (ADR-008, amendment 1).
pub const SOUND_FILE_MAX: u64 = 1024 * 1024;

/// A custom sound already playing suppresses the next one; no queue forms.
static CUSTOM_PLAYING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SoundFileError {
    #[error("the sound file must be an absolute path")]
    NotAbsolute,
    #[error("the sound file name cannot be saved in settings")]
    NotText,
    #[error("the sound file must be on a local drive")]
    NotLocal,
    #[error("the sound file is missing")]
    Missing,
    #[error("the sound file is not a regular file")]
    NotRegular,
    #[error("the sound file is larger than 1 MiB")]
    TooLarge,
    #[error("this sound file type is not supported on this system")]
    UnsupportedType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SoundOs {
    Mac,
    Linux,
    Windows,
}

impl SoundOs {
    fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Checks the custom sound path without decoding the file. Errors are fixed
/// strings: the path may name its owner and never appears here (ADR-008).
pub fn validate_sound_file(path: &Path) -> Result<(), SoundFileError> {
    validate_path_syntax(path, SoundOs::current())?;
    let meta = std::fs::metadata(path).map_err(|_| SoundFileError::Missing)?;
    if !meta.is_file() {
        return Err(SoundFileError::NotRegular);
    }
    if meta.len() > SOUND_FILE_MAX {
        return Err(SoundFileError::TooLarge);
    }
    if !extension_allowed(SoundOs::current(), path) {
        return Err(SoundFileError::UnsupportedType);
    }
    Ok(())
}

fn validate_path_syntax(path: &Path, os: SoundOs) -> Result<(), SoundFileError> {
    let text = path.to_str().ok_or(SoundFileError::NotText)?;
    match os {
        SoundOs::Windows if !windows_drive_path(text) => Err(SoundFileError::NotLocal),
        SoundOs::Windows => Ok(()),
        _ if path.is_absolute() => Ok(()),
        _ => Err(SoundFileError::NotAbsolute),
    }
}

/// Windows accepts only a path that starts with an ASCII drive letter. UNC and
/// `\\?\UNC` forms can make SMB send the user's NTLM authentication data away.
fn windows_drive_path(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// Sound file extensions this system's player takes (ADR-008, amendment 1).
pub fn sound_extensions() -> &'static [&'static str] {
    extensions(SoundOs::current())
}

fn extensions(os: SoundOs) -> &'static [&'static str] {
    match os {
        SoundOs::Mac => &["aiff", "aif", "wav", "mp3", "m4a"],
        SoundOs::Linux => &["wav", "ogg", "oga", "flac", "mp3"],
        SoundOs::Windows => &["wav"],
    }
}

fn extension_allowed(os: SoundOs, path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(OsStr::to_str) else {
        return false;
    };
    extensions(os).contains(&ext.to_ascii_lowercase().as_str())
}

/// Plays the fixed system sound. False when no player could be started.
pub fn sound() -> bool {
    system_sound()
}

/// Plays the custom sound, or the fixed system sound when there is none or it
/// cannot be used. False only when no player at all could be started.
pub fn sound_custom(custom: Option<&Path>) -> bool {
    let Some(path) = custom_sound_path(custom) else {
        return system_sound();
    };
    if CUSTOM_PLAYING.swap(true, Ordering::SeqCst) {
        return true;
    }
    let mut command = custom_command(path, SoundOs::current());
    let child = quiet(&mut command).spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let failed = child.wait().map(|status| !status.success()).unwrap_or(true);
                CUSTOM_PLAYING.store(false, Ordering::SeqCst);
                if failed {
                    system_sound();
                }
            });
            true
        }
        Err(_) => {
            CUSTOM_PLAYING.store(false, Ordering::SeqCst);
            system_sound()
        }
    }
}

fn custom_sound_path(custom: Option<&Path>) -> Option<&Path> {
    custom.filter(|path| validate_sound_file(path).is_ok())
}

fn custom_command(path: &Path, os: SoundOs) -> Command {
    match os {
        SoundOs::Mac => {
            let mut command = Command::new("afplay");
            command.arg(path);
            command
        }
        SoundOs::Linux => {
            let mut command = Command::new("paplay");
            command.arg(path);
            command
        }
        SoundOs::Windows => {
            let mut command = Command::new("powershell");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.Media; (New-Object -TypeName System.Media.SoundPlayer -ArgumentList $env:TERMCHAT_SOUND).PlaySync()",
            ]);
            command.env("TERMCHAT_SOUND", path);
            command
        }
    }
}

fn quiet(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// Plays the system's notification sound in the background. The commands are
/// fixed: no outside input. False if no player could be started.
fn system_sound() -> bool {
    let players: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("afplay", &["/System/Library/Sounds/Glass.aiff"])]
    } else if cfg!(windows) {
        &[(
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[System.Media.SystemSounds]::Asterisk.Play(); Start-Sleep -Milliseconds 800",
            ],
        )]
    } else {
        &[
            ("canberra-gtk-play", &["-i", "message-new-instant"]),
            (
                "paplay",
                &["/usr/share/sounds/freedesktop/stereo/message-new-instant.oga"],
            ),
        ]
    };
    for (program, args) in players {
        let child = quiet(Command::new(program).args(*args)).spawn();
        if let Ok(mut child) = child {
            // Reaped in the background so it never lingers as a zombie.
            std::thread::spawn(move || child.wait());
            return true;
        }
    }
    false
}

/// A system notification that always says "New message": no name, no text.
/// macOS and Linux (`notify-send`); false where none could be started.
pub fn system() -> bool {
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        (
            "osascript",
            &[
                "-e",
                "display notification \"New message\" with title \"termchat.app\"",
            ],
        )
    } else if cfg!(windows) {
        return false;
    } else {
        (
            "notify-send",
            &["--app-name=termchat.app", "termchat.app", "New message"],
        )
    };
    let child = quiet(Command::new(program).args(args)).spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn fixture(name: &str, ext: &str, bytes: usize) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("termchat-sound-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.{ext}"));
        std::fs::write(&path, vec![0; bytes]).unwrap();
        path
    }

    #[test]
    fn extensions_follow_the_os_player() {
        let wav = Path::new("/tmp/sound.WAV");
        assert!(extension_allowed(SoundOs::Mac, wav));
        assert!(extension_allowed(SoundOs::Linux, wav));
        assert!(extension_allowed(SoundOs::Windows, wav));
        for (os, good, bad) in [
            (
                SoundOs::Mac,
                &["aiff", "aif", "wav", "mp3", "m4a"][..],
                &["ogg", "flac"][..],
            ),
            (
                SoundOs::Linux,
                &["wav", "ogg", "oga", "flac", "mp3"][..],
                &["aiff", "m4a"][..],
            ),
            (SoundOs::Windows, &["wav"][..], &["mp3", "ogg"][..]),
        ] {
            for ext in good {
                assert!(extension_allowed(
                    os,
                    Path::new(&format!("/tmp/sound.{ext}"))
                ));
            }
            for ext in bad {
                assert!(!extension_allowed(
                    os,
                    Path::new(&format!("/tmp/sound.{ext}"))
                ));
            }
        }
        assert!(!extension_allowed(SoundOs::Mac, Path::new("/tmp/sound")));
    }

    #[test]
    fn windows_accepts_only_local_drive_paths() {
        for bad in [
            "\\\\server\\share\\sound.wav",
            "\\\\?\\UNC\\server\\share\\sound.wav",
            "//server/share/sound.wav",
            "C:relative-sound.wav",
            "sound.wav",
        ] {
            let err = validate_path_syntax(Path::new(bad), SoundOs::Windows).unwrap_err();
            assert_eq!(err, SoundFileError::NotLocal);
            assert!(!err.to_string().contains("server"));
        }
        for good in ["C:\\sound.wav", "c:/sound.wav"] {
            assert_eq!(
                validate_path_syntax(Path::new(good), SoundOs::Windows),
                Ok(())
            );
        }
    }

    #[test]
    fn wrong_type_size_shape_and_missing_file_are_fixed_errors() {
        let wrong = fixture("wrong", "txt", 1);
        let err = validate_sound_file(&wrong).unwrap_err();
        assert_eq!(err, SoundFileError::UnsupportedType);
        assert!(
            !err.to_string()
                .contains(&wrong.to_string_lossy().into_owned())
        );

        let big = fixture("big", "wav", usize::try_from(SOUND_FILE_MAX).unwrap() + 1);
        let err = validate_sound_file(&big).unwrap_err();
        assert_eq!(err, SoundFileError::TooLarge);
        assert!(
            !err.to_string()
                .contains(&big.to_string_lossy().into_owned())
        );

        let missing = wrong.with_file_name("missing.wav");
        assert_eq!(validate_sound_file(&missing), Err(SoundFileError::Missing));
        assert_eq!(custom_sound_path(Some(&missing)), None);
        assert_eq!(custom_sound_path(None), None);

        let dir = wrong.with_file_name("shape.wav");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(validate_sound_file(&dir), Err(SoundFileError::NotRegular));

        let _ = std::fs::remove_dir_all(wrong.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_json_text_is_rejected_without_naming_it() {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = b"/tmp/sound-".to_vec();
        bytes.push(0xff);
        bytes.extend_from_slice(b".wav");
        let path = PathBuf::from(OsString::from_vec(bytes));
        let err = validate_sound_file(&path).unwrap_err();
        assert_eq!(err, SoundFileError::NotText);
        assert!(!err.to_string().contains("/tmp"));
    }

    #[test]
    fn player_arguments_keep_hostile_text_as_data() {
        let path = Path::new("/tmp/-a sound ' ;.wav");
        for os in [SoundOs::Mac, SoundOs::Linux] {
            let command = custom_command(path, os);
            let program = command.get_program().to_string_lossy();
            assert!(matches!(program.as_ref(), "afplay" | "paplay"));
            assert_ne!(program.as_ref(), "sh");
            assert_eq!(command.get_args().collect::<Vec<_>>(), [path.as_os_str()]);
        }

        let command = custom_command(path, SoundOs::Windows);
        assert_eq!(command.get_program(), "powershell");
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(args.len(), 4);
        assert!(args.iter().all(|arg| arg.to_str() != path.to_str()));
        let script = args[3].to_string_lossy();
        assert!(!script.contains(&path.to_string_lossy().into_owned()));
        assert!(script.contains("$env:TERMCHAT_SOUND"));
        assert!(!script.contains("Invoke-Expression"));
        let envs = command.get_envs().collect::<Vec<_>>();
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].0, OsStr::new("TERMCHAT_SOUND"));
        assert_eq!(envs[0].1, Some(path.as_os_str()));
    }

    #[test]
    fn valid_sound_file_accepts_a_small_supported_file() {
        let good = fixture("good", "wav", 1);
        assert_eq!(validate_sound_file(&good), Ok(()));
        let _ = std::fs::remove_dir_all(good.parent().unwrap());
    }
}

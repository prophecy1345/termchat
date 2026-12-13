//! Multi-field forms: setup, restore, backup, duress password, wipe.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use zeroize::Zeroizing;

use crate::input::Input;
use crate::password;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Setup,
    Restore,
    Backup,
    Duress,
    Password,
    Wipe,
    SendFile,
    SaveFile,
    SaveBlock,
    Export,
    Ai,
    AiEdit,
    AiKey,
}

pub use termchat_engine::engine::{DEFAULT_ONION, DEFAULT_RELAY};

pub struct Form {
    pub kind: Kind,
    pub fields: Vec<Input>,
    pub field: usize,
    pub error: String,
    /// A passphrase we generated, shown once so it can be written down.
    pub generated: Option<Zeroizing<String>>,
    pub blocks: Vec<crate::markdown::SavedBlock>,
    pub ai_index: Option<usize>,
}

pub enum Action {
    Stay,
    Submit,
    Cancel,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Setup => " termchat.app setup ",
            Self::Restore => " restore from backup ",
            Self::Backup => " back up your identity ",
            Self::Duress => " duress password ",
            Self::Password => " change password ",
            Self::Wipe => " wipe everything ",
            Self::SendFile => " send a file ",
            Self::SaveBlock => " Save block ",
            Self::SaveFile => " save a file ",
            Self::Export => " export this chat ",
            Self::Ai => " AI contact ",
            Self::AiEdit => " edit AI contact ",
            Self::AiKey => " AI API key ",
        }
    }

    /// Label and whether the field is secret.
    pub fn labels(self) -> &'static [(&'static str, bool)] {
        match self {
            Self::Setup => &[
                ("Relay URL", false),
                ("Relay onion URL (optional, ws://….onion/)", false),
                ("Use Tor? y/n (hides your IP; needs the onion URL)", false),
                ("Nickname (the only thing others learn about you)", false),
                ("Password", true),
                ("Repeat password", true),
            ],
            Self::Restore => &[("Backup file", false), ("Backup password", true)],
            Self::Backup => &[
                ("Save to", false),
                ("Backup password", true),
                ("Repeat", true),
                ("Duress password (optional)", true),
                ("Repeat duress password", true),
            ],
            Self::Duress => &[
                ("Current password", true),
                ("Duress password (empty: turn it off)", true),
                ("Repeat", true),
            ],
            Self::Password => &[
                ("Current password", true),
                ("New password", true),
                ("Repeat", true),
            ],
            Self::Wipe => &[("Type WIPE or MOVED", false)],
            Self::SendFile => &[("File", false)],
            Self::SaveFile => &[("Save into folder, or type DISCARD", false)],
            Self::SaveBlock | Self::Export => &[("Save into folder", false)],
            Self::Ai => &[
                ("Base URL", false),
                ("Model", false),
                ("API key (optional)", true),
            ],
            Self::AiEdit => &[("Base URL", false), ("Model", false)],
            Self::AiKey => &[("API key", true)],
        }
    }

    pub fn info(self) -> &'static str {
        match self {
            Self::Setup => {
                "No names, phones or emails: just a nickname. The relay below is the\nproject's public one; keep it or type your own.\nCtrl+G: generate a passphrase   Ctrl+B: restore from a backup\nCtrl+L: link to my main device instead (no nickname needed)"
            }
            Self::Restore => {
                "The backup opens at once. Chats start fresh; contacts see that\nyou restarted the conversation.   Esc: back"
            }
            Self::Backup => {
                "Your identity and contacts, no messages. Keep it OFF this device\n(USB stick, another computer). A duress password is optional:\ntyping it on restore erases this copy. Ctrl+G: generate a password"
            }
            Self::Duress => {
                "Entering the duress password at unlock silently erases everything\nand shows the first-run screen. It does NOT help if someone copied\nthe disk first. The code is public, so they may know the feature.\nDestroying data after seizure can be a crime where you live."
            }
            Self::Password => {
                "The data stays as it is; only the key slot changes.\nIf you set a duress password, keep the new one far from it:\na typo that hits the duress password erases everything.   Ctrl+G: generate"
            }
            Self::SendFile => {
                "In a chat or group: up to 25 MiB, end-to-end encrypted like a message. Up to\n1 MiB it goes at once; a larger one is offered. Groups: up to 1 MiB. For an\nAI contact only supported text and images are prepared, then shown for\nconfirmation before anything is sent."
            }
            Self::SaveBlock => "Existing files are never overwritten.",
            Self::SaveFile => {
                "The newest unsaved file in this chat. Files from contacts can be\nharmful: termchat never opens them, check before you do.\nAn existing file is never overwritten. Esc: keep it for later."
            }
            Self::Export => {
                "The open chat as a plain text file, with times in UTC.\nTHE FILE IS NOT ENCRYPTED: anyone who reads the folder reads the\nchat, disappearing messages included. Delete it when done."
            }
            Self::Wipe => {
                "Erases keys, contacts and history from this device. No undo.\nWIPE deletes the account: contacts are told you left and the\nrelay deletes your queues. MOVED (restored on another device):\nerases only this device and tells nobody."
            }
            Self::Ai => {
                "AI is not a person. Everything you send here goes to the provider\nat the base URL, without termchat end-to-end encryption.\nHTTPS is required except on this device's localhost. Use a key\nwith the smallest spending limit the provider offers."
            }
            Self::AiEdit => {
                "A new model or path keeps the key and memory. A new host or port\nis another provider: saving removes the stored key and clears\nmemory. The provider may keep what was already sent."
            }
            Self::AiKey => {
                "The key is stored only inside the encrypted state on this device.\nIt is never shown whole again, never backed up and never synced."
            }
        }
    }

    /// Which secret field Ctrl+G fills (with the next one as its repeat).
    fn generated_field(self, at: usize) -> Option<usize> {
        match self {
            Self::Setup => Some(4),
            Self::Backup if at >= 3 => Some(3),
            Self::Backup | Self::Duress | Self::Password => Some(1),
            Self::Restore
            | Self::Wipe
            | Self::SendFile
            | Self::SaveBlock
            | Self::SaveFile
            | Self::Export
            | Self::Ai
            | Self::AiEdit
            | Self::AiKey => None,
        }
    }
}

impl Form {
    pub fn new(kind: Kind) -> Self {
        let mut fields: Vec<Input> = kind.labels().iter().map(|_| Input::default()).collect();
        if kind == Kind::Setup {
            fields[0] = DEFAULT_RELAY.into();
            fields[1] = DEFAULT_ONION.into();
            fields[2] = "y".into();
        }
        if matches!(kind, Kind::SaveFile | Kind::SaveBlock | Kind::Export) {
            fields[0] = "~/Downloads".into();
        }
        Self {
            kind,
            fields,
            field: 0,
            error: String::new(),
            generated: None,
            blocks: Vec::new(),
            ai_index: None,
        }
    }

    pub fn ai(base_url: &str, model: &str) -> Self {
        let mut form = Self::new(Kind::Ai);
        form.fields[0] = base_url.into();
        form.fields[1] = model.into();
        form
    }

    pub fn ai_edit(index: usize, base_url: &str, model: &str) -> Self {
        let mut form = Self::new(Kind::AiEdit);
        form.fields[0] = base_url.into();
        form.fields[1] = model.into();
        form.ai_index = Some(index);
        form
    }

    pub fn ai_key(index: usize) -> Self {
        let mut form = Self::new(Kind::AiKey);
        form.ai_index = Some(index);
        form
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Action {
        let n = self.fields.len();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => return Action::Cancel,
            KeyCode::Down if self.blocks.len() > 1 => self.blocks.rotate_left(1),
            KeyCode::Up if self.blocks.len() > 1 => self.blocks.rotate_right(1),
            KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % n,
            KeyCode::BackTab | KeyCode::Up => self.field = (self.field + n - 1) % n,
            KeyCode::Char('g') if ctrl => {
                if let Some(i) = self.kind.generated_field(self.field) {
                    let phrase = password::generate();
                    self.fields[i] = phrase.as_str().into();
                    self.fields[i + 1] = phrase.as_str().into();
                    self.generated = Some(phrase);
                }
            }
            KeyCode::Enter if self.field + 1 < n => self.field += 1,
            KeyCode::Enter => return Action::Submit,
            _ => {
                self.fields[self.field].on_key(k);
            }
        }
        Action::Stay
    }

    pub fn paste(&mut self, text: &str) {
        self.fields[self.field].insert(text);
    }

    /// A new password and its repeat must match; the engine judges its strength.
    pub fn new_password(&self, at: usize) -> Result<&str, String> {
        let (pw, repeat) = (&self.fields[at], &self.fields[at + 1]);
        if pw != repeat {
            return Err("passwords do not match".into());
        }
        Ok(pw)
    }
}

pub use crate::data::expand;

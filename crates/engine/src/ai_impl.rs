use super::*;
use crate::ai::{Dial as AiDial, Endpoint, Preset, Request};
use crate::data::{AiConfig, AiKey, new_ai_key};
use zeroize::Zeroize;

/// Audit 2026-12-12, finding 5: a change the disk did not take is not done.
const AI_SAVE_FAILED: &str = "could not save the change; try again";

pub struct AiPayload {
    pub name: String,
    pub size: u32,
    pub text: Option<Zeroizing<String>>,
    pub image: Option<crate::picture::AiImage>,
}

#[derive(Default)]
pub struct AiCancel {
    canceled: AtomicBool,
    handle: Mutex<Option<tokio::task::AbortHandle>>,
}

impl AiCancel {
    fn cancel(&self) {
        self.canceled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(handle) = self.handle.lock().ok().and_then(|h| h.clone()) {
            handle.abort();
        }
    }

    fn arm(&self, handle: tokio::task::AbortHandle) {
        if self.canceled.load(std::sync::atomic::Ordering::SeqCst) {
            handle.abort();
            return;
        }
        if let Ok(mut slot) = self.handle.lock() {
            *slot = Some(handle.clone());
            if self.canceled.load(std::sync::atomic::Ordering::SeqCst) {
                handle.abort();
            }
        }
    }
}

/// ADR-059 amendment 3: another scheme, host or port is another provider;
/// a new path or model is not.
fn another_provider(old: &str, new: &Endpoint) -> bool {
    crate::ai::parse_endpoint(old).map_or(true, |o| {
        o.https != new.https || o.port != new.port || !o.host.eq_ignore_ascii_case(&new.host)
    })
}

/// A request must not outlive the unlocked engine: locking ends it (Codex
/// review 2026-12-05, 4).
impl Drop for Engine {
    fn drop(&mut self) {
        for cancel in self.ai_cancel.values() {
            cancel.cancel();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiFilePreview {
    pub token: u64,
    pub name: String,
    pub size: u32,
    pub image: bool,
    pub output_mime: Option<String>,
    pub output_size: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiSettings {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub key_stored: bool,
}

impl Engine {
    fn ai_config_index(&self, index: usize) -> Option<usize> {
        let contact = self.data.contacts.get(index)?;
        if !contact.ai {
            return None;
        }
        self.data
            .ai_contacts
            .iter()
            .position(|c| c.contact == contact.key)
    }

    fn ai_index_by_key(&self, key: &Ed25519Key) -> Option<usize> {
        self.data
            .contacts
            .iter()
            .position(|c| c.ai && c.key == *key)
    }

    /// Rule 18: AI menus and buttons show when the setting is on or an AI
    /// contact already exists, so an update hides nothing someone uses.
    pub fn ai_shown(&self) -> bool {
        self.ai_setting || self.data.contacts.iter().any(|c| c.ai)
    }

    pub fn ai_contacts(&self) -> Vec<(usize, AiSettings)> {
        self.data
            .contacts
            .iter()
            .enumerate()
            .filter_map(|(i, _)| self.ai_settings_at(i).map(|s| (i, s)))
            .collect()
    }

    pub fn ai_settings_at(&self, index: usize) -> Option<AiSettings> {
        let at = self.ai_config_index(index)?;
        self.data.ai_contacts.get(at).map(|c| AiSettings {
            enabled: c.enabled,
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            key_stored: c.key.is_some(),
        })
    }

    pub fn preset_url(preset: Preset) -> &'static str {
        preset.base_url()
    }

    pub fn validate_ai_endpoint(base_url: &str) -> Result<Endpoint, String> {
        crate::ai::parse_endpoint(base_url)
    }

    fn validate_ai_input(base_url: &str, model: &str) -> Result<(Endpoint, String), String> {
        let endpoint = crate::ai::parse_endpoint(base_url)?;
        let model = model.trim();
        if model.is_empty() {
            return Err("model is empty".into());
        }
        if model.len() > 200 || model.chars().any(|c| c.is_control()) {
            return Err("model is invalid".into());
        }
        Ok((endpoint, model.into()))
    }

    pub fn add_ai(&mut self, base_url: &str, model: &str) -> Result<usize, String> {
        let (endpoint, model) = Self::validate_ai_input(base_url, model)?;
        if self.data.ai_contacts.len() >= crate::ai::MAX_CONTACTS {
            return Err("at most 8 AI contacts".into());
        }
        let keys: Vec<_> = self.data.contacts.iter().map(|c| c.key).collect();
        let key = new_ai_key(&keys);
        let petname = Some(crate::ai::default_name(&endpoint.base, &model));
        let index = self.data.push_person(Contact {
            key,
            ai: true,
            petname,
            understands: u16::MAX,
            ..Default::default()
        });
        self.data.ai_contacts.push(AiConfig {
            contact: key,
            enabled: true,
            base_url: endpoint.base,
            model,
            key: None,
        });
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(index)
    }

    /// `true`: another provider (ADR-059 amendment 3), so the stored key is
    /// gone and memory starts over.
    pub fn edit_ai(&mut self, index: usize, base_url: &str, model: &str) -> Result<bool, String> {
        let (endpoint, model) = Self::validate_ai_input(base_url, model)?;
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        let config = &mut self.data.ai_contacts[at];
        let moved = config.base_url != endpoint.base;
        let another = another_provider(&config.base_url, &endpoint);
        config.base_url = endpoint.base;
        config.model = model;
        // ADR-059 amendment 2: a file is confirmed for one host; at another
        // address it waits for a new confirmation (Codex review 2026-12-05, 3).
        if moved {
            let key = self.data.contacts[index].key;
            self.ai_pending.retain(|_, (k, _)| *k != key);
            for m in &mut self.data.contacts[index].messages {
                if m.mine && m.file.is_some() && m.status == Status::Queued {
                    m.status = Status::Failed("the AI address changed; attach it again".into());
                    if let Some(id) = m.id {
                        self.ai_payloads.remove(&id);
                    }
                }
            }
            // Audit 2026-12-13, finding 2: a send for later was meant for the
            // old address. Keep its text in the chat, unsent, to send again.
            let c = &mut self.data.contacts[index];
            let (held, kept) = std::mem::take(&mut c.later)
                .into_iter()
                .partition(|l| !l.remind);
            c.later = kept;
            for mut l in held {
                c.messages.push(Msg {
                    mine: true,
                    text: std::mem::take(&mut l.text),
                    at: now(),
                    status: Status::Failed("the AI address changed; send it again".into()),
                    file: None,
                    poll: None,
                    event: None,
                    once: None,
                    ..Default::default()
                });
            }
        }
        // ADR-059 amendment 3: the old provider's key and what was said to
        // it never reach a new one.
        if another {
            self.data.ai_contacts[at].key = None;
            self.clear_ai_memory_at(index)?;
        }
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(another)
    }

    pub fn set_ai_enabled_at(&mut self, index: usize, enabled: bool) -> Result<(), String> {
        let key = self
            .data
            .contacts
            .get(index)
            .filter(|c| c.ai)
            .map(|c| c.key)
            .ok_or("no such AI contact")?;
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        self.data.ai_contacts[at].enabled = enabled;
        if !enabled {
            self.cancel_ai_key(&key, "AI is disabled");
        }
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        if enabled {
            self.start_ai(index);
        }
        Ok(())
    }

    pub fn replace_ai_key_at(&mut self, index: usize, mut key: String) -> Result<(), String> {
        if key.trim().is_empty() {
            key.zeroize();
            return Err("API key is empty".into());
        }
        let trimmed = key.trim().to_string();
        key.zeroize();
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        self.data.ai_contacts[at].key = Some(AiKey(trimmed));
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(())
    }

    pub fn remove_ai_key_at(&mut self, index: usize) -> Result<(), String> {
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        self.data.ai_contacts[at].key = None;
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(())
    }

    pub fn clear_ai_memory_at(&mut self, index: usize) -> Result<(), String> {
        let key = self
            .data
            .contacts
            .get(index)
            .filter(|c| c.ai)
            .map(|c| c.key)
            .ok_or("no such AI contact")?;
        self.cancel_ai_key(&key, "cancelled");
        // What waits behind the cutoff does not go after it either (Codex
        // review 2026-12-05, 4).
        self.ai_pending.retain(|_, (k, _)| *k != key);
        for m in &mut self.data.contacts[index].messages {
            m.ai_before_clear = true;
            if m.mine && m.status == Status::Queued {
                m.status = Status::Failed("cancelled".into());
                if let Some(id) = m.id {
                    self.ai_payloads.remove(&id);
                }
            }
        }
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(())
    }

    pub fn delete_ai_at(&mut self, index: usize) -> Result<(), String> {
        let key = self
            .data
            .contacts
            .get(index)
            .filter(|c| c.ai)
            .map(|c| c.key)
            .ok_or("no such AI contact")?;
        self.cancel_ai_key(&key, "cancelled");
        if let Some(at) = self.data.ai_contacts.iter().position(|c| c.contact == key) {
            self.data.ai_contacts.remove(at);
        }
        self.ai_in_flight.remove(&key);
        self.ai_generations.remove(&key);
        self.ai_pending.retain(|_, (k, _)| k != &key);
        for m in &self.data.contacts[index].messages {
            if let Some(id) = m.id {
                self.ai_payloads.remove(&id);
            }
        }
        self.data.contacts.remove(index);
        if !self.persist() {
            return Err(AI_SAVE_FAILED.into());
        }
        Ok(())
    }

    fn next_ai_generation(&mut self, key: Ed25519Key) -> u64 {
        let generation = self.ai_generations.entry(key).or_insert(0);
        *generation = generation.wrapping_add(1);
        *generation
    }

    fn cancel_ai_key(&mut self, key: &Ed25519Key, why: &str) {
        self.next_ai_generation(*key);
        if let Some(cancel) = self.ai_cancel.remove(key) {
            cancel.cancel();
        }
        if let Some(id) = self.ai_in_flight.remove(key) {
            self.drop_ai_payload(id);
            if let Some(i) = self.ai_index_by_key(key)
                && let Some(m) = self.data.contacts[i]
                    .messages
                    .iter_mut()
                    .find(|m| m.mine && m.id == Some(id))
            {
                m.status = Status::Failed(why.into());
            }
        }
    }

    pub fn ai_in_flight_at(&self, index: usize) -> bool {
        self.data
            .contacts
            .get(index)
            .is_some_and(|c| self.ai_in_flight.contains_key(&c.key))
    }

    fn ai_file_busy(&self, key: &Ed25519Key) -> bool {
        self.ai_pending.values().any(|(k, _)| k == key)
            || self
                .data
                .contacts
                .iter()
                .filter(|c| c.key == *key)
                .flat_map(|c| &c.messages)
                .any(|m| {
                    m.file.is_some()
                        && m.mine
                        && matches!(m.status, Status::Queued | Status::Sending(_))
                })
    }

    pub fn prepare_ai_file(
        &mut self,
        i: usize,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<AiFilePreview, String> {
        let c = self.writable(i)?;
        if !c.ai {
            return Err("not an AI contact".into());
        }
        let key = c.key;
        if self.ai_file_busy(&key) {
            return Err("wait until the previous attachment is answered".into());
        }
        let name = clean(name.trim());
        termchat_proto::check_file_name(&name).map_err(|_| "this file name cannot be sent")?;
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty() {
            return Err("the file is empty".into());
        }
        let size = bytes.len() as u32;
        let mut text = None;
        let mut image = None;
        if crate::picture::is_image(&bytes) {
            if bytes.len() > crate::picture::AI_INPUT {
                return Err("images are at most 10 MiB".into());
            }
            image = Some(crate::picture::prepare_ai(&bytes)?);
        } else if bytes.starts_with(b"%PDF-") {
            return Err("PDF files are not supported yet".into());
        } else {
            if bytes.len() > 256 << 10 {
                return Err("text files are at most 256 KiB".into());
            }
            if bytes.contains(&0) {
                return Err("binary files are not supported".into());
            }
            let value = std::str::from_utf8(&bytes)
                .map_err(|_| "only UTF-8 text files are supported".to_string())?;
            text = Some(Zeroizing::new(value.to_string()));
        }
        let output_mime = image.as_ref().map(|i| i.mime.to_string());
        let output_size = image.as_ref().map(|i| i.bytes.len());
        let token = getrandom::u64().map_err(|e| e.to_string())?;
        let payload = AiPayload {
            name: name.clone(),
            size,
            text,
            image,
        };
        self.ai_pending.insert(token, (key, payload));
        Ok(AiFilePreview {
            token,
            name,
            size,
            image: output_mime.is_some(),
            output_mime,
            output_size,
        })
    }

    pub fn cancel_ai_file(&mut self, token: u64) {
        self.ai_pending.remove(&token);
    }

    pub fn send_ai_file(&mut self, i: usize, token: u64, text: &str) -> Result<(), String> {
        if text.len() > proto::MAX_TEXT_BYTES {
            return Err("message too long".into());
        }
        let c = self.writable(i)?;
        let (key, expires_in) = (c.key, c.expires_in);
        let (pending_key, payload) = self
            .ai_pending
            .remove(&token)
            .ok_or("prepare the file again")?;
        if pending_key != key {
            self.ai_pending.insert(token, (pending_key, payload));
            return Err("prepare the file again".into());
        }
        let mut file = FileMsg::new(&payload.name, payload.size, None, None)?;
        file.picture = payload.image.is_some();
        file.done = file.parts() as u16;
        let id = getrandom::u64().map_err(|e| e.to_string())?;
        let at = now();
        self.data.contacts[i].messages.push(Msg {
            mine: true,
            text: text.to_string(),
            at,
            expires_at: expires_in.map(|s| at + u64::from(s)),
            status: Status::Queued,
            file: Some(file),
            poll: None,
            event: None,
            id: Some(id),
            once: None,
            ..Default::default()
        });
        self.ai_payloads.insert(id, payload);
        self.persist();
        self.deliver(i);
        Ok(())
    }

    fn drop_ai_payload(&mut self, id: u64) {
        self.ai_payloads.remove(&id);
    }

    pub(super) fn start_ai(&mut self, i: usize) {
        let Some(key) = self.data.contacts.get(i).filter(|c| c.ai).map(|c| c.key) else {
            return;
        };
        if self.ai_in_flight.contains_key(&key) {
            return;
        }
        let Some(config) = self
            .data
            .ai_contacts
            .iter()
            .find(|c| c.contact == key)
            .cloned()
        else {
            return;
        };
        if !config.enabled {
            return;
        }
        let (row, id, text, file_name, has_file) = loop {
            let found = self.data.contacts[i]
                .messages
                .iter()
                .enumerate()
                .find(|(_, m)| m.mine && m.status == Status::Queued)
                .map(|(n, m)| {
                    let file = m.file.as_ref();
                    (
                        n,
                        m.id.unwrap_or(0),
                        m.text.clone(),
                        file.map(|f| f.name.clone()).unwrap_or_default(),
                        file.is_some(),
                    )
                });
            let Some((row, id, text, file_name, has_file)) = found else {
                return;
            };
            if has_file && !self.ai_payloads.contains_key(&id) {
                self.data.contacts[i].messages[row].status =
                    Status::Failed("attachment is gone; attach it again".into());
                self.persist();
                continue;
            }
            break (row, id, text, file_name, has_file);
        };
        let endpoint = match crate::ai::parse_endpoint(&config.base_url) {
            Ok(endpoint) => endpoint,
            Err(e) => {
                self.data.contacts[i].messages[row].status =
                    Status::Failed(format!("AI at {}: {e}", config.base_url));
                self.persist();
                return;
            }
        };
        let mut messages: Vec<crate::ai::ChatMessage> =
            crate::ai::memory_messages(&self.data.contacts[i].messages)
                .into_iter()
                .map(|(user, text)| crate::ai::ChatMessage {
                    user,
                    text,
                    image: None,
                })
                .collect();
        let payload = if has_file {
            self.ai_payloads.remove(&id)
        } else {
            None
        };
        let mut current = text;
        let mut image = None;
        if let Some(payload) = payload {
            if let Some(file_text) = payload.text {
                let block = format!(
                    "File: {file_name}
--- begin file ---
{}
--- end file ---",
                    file_text.as_str()
                );
                current = if current.is_empty() {
                    block
                } else {
                    format!(
                        "{current}

{block}"
                    )
                };
            }
            if let Some(prepared) = payload.image {
                image = Some(crate::ai::ImagePart {
                    mime: prepared.mime.into(),
                    bytes: prepared.bytes,
                });
            }
        }
        messages.push(crate::ai::ChatMessage {
            user: true,
            text: current,
            image,
        });
        let request = Request {
            endpoint,
            key: config
                .key
                .as_ref()
                .map(|k| Zeroizing::new(k.as_str().to_string())),
            model: config.model,
            messages,
        };
        let dial = if self.data.tor {
            AiDial::Tor(
                data::tor_dir_for(&self.path, self.data.tor_generation),
                Bridges {
                    lines: self.data.bridges.clone(),
                    program: pt_program(&self.data),
                },
            )
        } else {
            AiDial::Direct
        };
        let generation = self.next_ai_generation(key);
        self.ai_in_flight.insert(key, id);
        let cancel = Arc::new(AiCancel::default());
        self.ai_cancel.insert(key, cancel.clone());
        self.data.contacts[i].messages[row].status = Status::Sending(0);
        self.persist();
        let tx = self.ai_results_tx.clone();
        std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(_) => {
                    let _ = tx.send((key, generation, Err("AI runtime failed".to_string())));
                    return;
                }
            };
            rt.block_on(async move {
                let task = tokio::spawn(async move {
                    let result = crate::ai::completion(request, dial).await;
                    let _ = tx.send((key, generation, result));
                });
                cancel.arm(task.abort_handle());
                let _ = task.await;
            });
        });
    }

    pub(crate) fn finish_ai(&mut self) {
        while let Ok((key, generation, result)) = self.ai_results.try_recv() {
            if self.ai_generations.get(&key) != Some(&generation) {
                continue;
            }
            let Some(id) = self.ai_in_flight.remove(&key) else {
                continue;
            };
            self.ai_cancel.remove(&key);
            self.ai_finished = self.ai_finished.wrapping_add(1);
            self.drop_ai_payload(id);
            let Some(i) = self.ai_index_by_key(&key) else {
                continue;
            };
            let row = self.data.contacts[i]
                .messages
                .iter()
                .position(|m| m.mine && m.id == Some(id));
            match result {
                Ok(parts) if !parts.is_empty() => {
                    if let Some(row) = row {
                        self.data.contacts[i].messages[row].status = Status::Sent;
                    }
                    let unread = self.open != Some(key);
                    // Before any question queued meanwhile, so memory pairs
                    // the answer with its own question (Codex review
                    // 2026-12-05, 6).
                    let messages = &mut self.data.contacts[i].messages;
                    let mut at = row
                        .and_then(|r| {
                            let later = messages.iter().skip(r + 1).position(|m| m.mine);
                            later.map(|p| r + 1 + p)
                        })
                        .unwrap_or(messages.len());
                    let first = at;
                    for text in parts {
                        let mut answer = Msg::default();
                        answer.mine = false;
                        answer.text = text;
                        answer.at = now();
                        answer.status = Status::Received;
                        messages.insert(at, answer);
                        at += 1;
                    }
                    if unread {
                        self.data.contacts[i].unread += at - first;
                    }
                    if unread {
                        self.happened.push(Happened::Alert {
                            key,
                            request: false,
                        });
                    }
                }
                Ok(_) => {
                    if let Some(row) = row {
                        self.data.contacts[i].messages[row].status =
                            Status::Failed("empty response".into());
                    }
                }
                Err(e) => {
                    if let Some(row) = row {
                        let where_to = self
                            .data
                            .ai_contacts
                            .iter()
                            .find(|c| c.contact == key)
                            .map(|c| c.base_url.as_str())
                            .unwrap_or("the configured endpoint");
                        self.data.contacts[i].messages[row].status =
                            Status::Failed(format!("AI at {where_to}: {e}"));
                    }
                }
            }
            self.persist();
            self.start_ai(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Barrier};
    use std::thread::JoinHandle;
    use std::time::Duration;

    fn offline(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("termchat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        (Engine::setup(&dir.join("state"), &setup).unwrap(), dir)
    }

    fn cleanup(dir: std::path::PathBuf) {
        let _ = std::fs::remove_dir_all(dir);
    }

    fn prior(e: &mut Engine, index: usize, user: &str, answer: &str) {
        let mut question = Msg::default();
        question.mine = true;
        question.text = user.into();
        question.at = 1;
        question.status = Status::Sent;
        let mut response = Msg::default();
        response.text = answer.into();
        response.at = 2;
        response.status = Status::Received;
        e.data.contacts[index].messages.push(question);
        e.data.contacts[index].messages.push(response);
    }

    fn server_once(barrier: Option<Arc<Barrier>>) -> (u16, Receiver<String>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = channel();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut part = [0; 4096];
            loop {
                let n = stream.read(&mut part).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&part[..n]);
                if let Some(head) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head_end = head + 4;
                    let text = String::from_utf8_lossy(&bytes[..head_end]);
                    let len = text
                        .split("\r\n")
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .and_then(|n| n.parse::<usize>().ok())
                        .unwrap_or(0);
                    if bytes.len() >= head_end + len {
                        break;
                    }
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
            if let Some(barrier) = barrier {
                barrier.wait();
            }
            let body = br#"{"choices":[{"message":{"role":"assistant","content":"answer"}}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                String::from_utf8_lossy(body)
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        (port, rx, thread)
    }

    fn wait_finish(e: &mut Engine, indexes: &[usize]) {
        for _ in 0..500 {
            e.tick();
            if indexes.iter().all(|&i| {
                e.data.contacts[i]
                    .messages
                    .iter()
                    .any(|m| !m.mine && m.text == "answer")
            }) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("AI answers did not finish");
    }

    #[tokio::test]
    async fn two_contacts_use_their_own_endpoints_keys_and_memory() {
        let (mut e, dir) = offline("ai-two");
        let barrier = Arc::new(Barrier::new(2));
        let (port1, rx1, thread1) = server_once(Some(barrier.clone()));
        let (port2, rx2, thread2) = server_once(Some(barrier));
        let one = e
            .add_ai(
                &format!("http://127.0.0.1:{port1}/v1"),
                "deepseek/deepseek-chat",
            )
            .unwrap();
        let two = e
            .add_ai(&format!("http://127.0.0.1:{port2}/v1"), "llama")
            .unwrap();
        assert_ne!(e.data.contacts[one].key, e.data.contacts[two].key);
        e.replace_ai_key_at(one, "key-one".into()).unwrap();
        e.replace_ai_key_at(two, "key-two".into()).unwrap();
        prior(&mut e, one, "old one", "answer one");
        prior(&mut e, two, "old two", "answer two");
        e.send(one, "new one").unwrap();
        e.send(two, "new two").unwrap();
        let request1 = rx1.recv_timeout(Duration::from_secs(5)).unwrap();
        let request2 = rx2.recv_timeout(Duration::from_secs(5)).unwrap();
        wait_finish(&mut e, &[one, two]);
        thread1.join().unwrap();
        thread2.join().unwrap();
        assert!(request1.contains("authorization: Bearer key-one"));
        assert!(request2.contains("authorization: Bearer key-two"));
        assert!(request1.contains("old one") && request1.contains("new one"));
        assert!(!request1.contains("old two") && !request1.contains("new two"));
        assert!(request2.contains("old two") && request2.contains("new two"));
        assert!(!request2.contains("old one") && !request2.contains("new one"));
        cleanup(dir);
    }

    #[tokio::test]
    async fn editing_keeps_the_key_and_bad_input_keeps_the_old_config() {
        let (mut e, dir) = offline("ai-edit");
        let index = e.add_ai("http://127.0.0.1:11434/v1", "first").unwrap();
        e.replace_ai_key_at(index, "provider-secret".into())
            .unwrap();
        assert!(e.edit_ai(index, "http://example.com/v1", "bad").is_err());
        assert_eq!(
            e.ai_settings_at(index).unwrap().base_url,
            "http://127.0.0.1:11434/v1"
        );
        // A new path and model: the same provider.
        assert!(
            !e.edit_ai(index, "http://127.0.0.1:11434/api/v1", "second")
                .unwrap()
        );
        let settings = e.ai_settings_at(index).unwrap();
        assert_eq!(settings.base_url, "http://127.0.0.1:11434/api/v1");
        assert_eq!(settings.model, "second");
        let at = e
            .data
            .ai_contacts
            .iter()
            .position(|c| c.contact == e.data.contacts[index].key)
            .unwrap();
        assert_eq!(
            e.data.ai_contacts[at].key.as_ref().map(AiKey::as_str),
            Some("provider-secret")
        );
        // ADR-059 amendment 3: another host is another provider.
        prior(&mut e, index, "said before", "heard before");
        assert!(
            e.edit_ai(index, "http://localhost:11434/v1", "second")
                .unwrap()
        );
        assert!(e.data.ai_contacts[at].key.is_none());
        assert!(crate::ai::memory_messages(&e.data.contacts[index].messages).is_empty());
        cleanup(dir);
    }

    /// An AI contact that sends nothing, so a test drives every step itself.
    fn idle_ai(e: &mut Engine) -> (usize, Ed25519Key) {
        let index = e.add_ai("http://127.0.0.1:11434/v1", "m").unwrap();
        let key = e.data.contacts[index].key;
        for c in &mut e.data.ai_contacts {
            c.enabled = false;
        }
        (index, key)
    }

    fn mine(text: &str, id: u64, status: Status) -> Msg {
        let mut m = Msg::default();
        m.mine = true;
        m.text = text.into();
        m.id = Some(id);
        m.status = status;
        m
    }

    /// Codex review 2026-12-05, 6.
    #[tokio::test]
    async fn an_answer_stays_with_its_question_when_another_waits() {
        let (mut e, dir) = offline("ai-pair");
        let (i, key) = idle_ai(&mut e);
        e.data.contacts[i]
            .messages
            .push(mine("A", 1, Status::Sending(0)));
        e.data.contacts[i]
            .messages
            .push(mine("B", 2, Status::Queued));
        e.ai_in_flight.insert(key, 1);
        let generation = e.next_ai_generation(key);
        e.ai_results_tx
            .send((key, generation, Ok(vec!["answer A".into()])))
            .unwrap();
        e.finish_ai();
        let messages = &e.data.contacts[i].messages;
        let texts: Vec<&str> = messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["A", "answer A", "B"]);
        assert_eq!(
            crate::ai::memory_messages(messages),
            [(true, "A".to_string()), (false, "answer A".to_string())]
        );
        assert_eq!(e.ai_finished, 1);
        cleanup(dir);
    }

    /// Codex review 2026-12-05, 4.
    #[tokio::test]
    async fn clearing_memory_stops_what_waits() {
        let (mut e, dir) = offline("ai-clear-queue");
        let (i, _) = idle_ai(&mut e);
        e.data.contacts[i]
            .messages
            .push(mine("before", 1, Status::Queued));
        e.clear_ai_memory_at(i).unwrap();
        assert!(matches!(
            e.data.contacts[i].messages[0].status,
            Status::Failed(_)
        ));
        cleanup(dir);
    }

    /// Codex review 2026-12-05, 3: a file confirmed for one host does not go
    /// to another; a new model alone keeps it.
    #[tokio::test]
    async fn a_new_address_drops_a_confirmed_file() {
        let (mut e, dir) = offline("ai-moved");
        let (i, _) = idle_ai(&mut e);
        let mut m = mine("look", 7, Status::Queued);
        m.file = Some(FileMsg::default());
        e.data.contacts[i].messages.push(m);
        let payload = || AiPayload {
            name: "a.txt".into(),
            size: 1,
            text: Some(Zeroizing::new("x".into())),
            image: None,
        };
        e.ai_payloads.insert(7, payload());
        e.send_later(i, "for the old host", now() + 3600).unwrap();
        e.edit_ai(i, "http://127.0.0.1:11434/v1", "other").unwrap();
        assert_eq!(e.data.contacts[i].messages[0].status, Status::Queued);
        assert_eq!(e.data.contacts[i].later.len(), 1, "same address keeps it");
        e.edit_ai(i, "http://localhost:11434/v1", "other").unwrap();
        // Audit 2026-12-13, finding 2: the send for later stays unsent.
        assert!(e.data.contacts[i].later.is_empty());
        let held = e.data.contacts[i].messages.last().unwrap();
        assert_eq!(held.text, "for the old host");
        assert!(matches!(held.status, Status::Failed(_)));
        assert!(matches!(
            e.data.contacts[i].messages[0].status,
            Status::Failed(_)
        ));
        assert!(e.ai_payloads.is_empty());
        cleanup(dir);
    }

    /// Codex review 2026-12-05, 7: an edit in an AI chat queues nothing.
    #[tokio::test]
    async fn an_ai_edit_leaves_no_outbox() {
        let (mut e, dir) = offline("ai-edit-outbox");
        let (i, _) = idle_ai(&mut e);
        e.data.contacts[i]
            .messages
            .push(mine("old", 3, Status::Sent));
        e.edit_message(i, 0, "new").unwrap();
        e.react(i, 0, Some(0)).unwrap();
        assert_eq!(e.data.contacts[i].messages[0].text, "new");
        assert!(e.data.contacts[i].outbox.is_empty());
        cleanup(dir);
    }

    #[tokio::test]
    async fn deleting_one_leaves_the_other() {
        let (mut e, dir) = offline("ai-delete-one");
        let one = e.add_ai("http://127.0.0.1:11434/v1", "one").unwrap();
        let two = e.add_ai("http://localhost:11434/v1", "two").unwrap();
        let key_two = e.data.contacts[two].key;
        e.replace_ai_key_at(two, "kept".into()).unwrap();
        prior(&mut e, two, "question", "answer");
        e.delete_ai_at(one).unwrap();
        let remaining = e.ai_index_by_key(&key_two).unwrap();
        assert_eq!(e.data.ai_contacts.len(), 1);
        assert_eq!(e.data.ai_contacts[0].contact, key_two);
        assert_eq!(e.data.contacts[remaining].messages.len(), 2);
        assert_eq!(
            e.data.ai_contacts[0].key.as_ref().map(AiKey::as_str),
            Some("kept")
        );
        cleanup(dir);
    }

    #[tokio::test]
    async fn at_most_eight_contacts() {
        let (mut e, dir) = offline("ai-eight");
        for _ in 0..8 {
            e.add_ai("http://127.0.0.1:11434/v1", "model").unwrap();
        }
        assert!(e.add_ai("http://127.0.0.1:11434/v1", "model").is_err());
        assert_eq!(e.data.ai_contacts.len(), 8);
        assert_eq!(e.data.contacts.iter().filter(|c| c.ai).count(), 8);
        cleanup(dir);
    }

    fn tiny_png() -> Vec<u8> {
        use image::ImageEncoder;
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(&[255, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn response_json(request: &str) -> serde_json::Value {
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        serde_json::from_str(body).unwrap()
    }

    #[tokio::test]
    async fn image_attachment_has_no_name_and_bytes_are_volatile() {
        let (mut e, dir) = offline("ai-image-file");
        let (port, rx, thread) = server_once(None);
        let index = e
            .add_ai(&format!("http://127.0.0.1:{port}/v1"), "vision")
            .unwrap();
        let preview = e
            .prepare_ai_file(index, "secret-name.png", tiny_png())
            .unwrap();
        assert!(preview.image);
        assert_eq!(preview.output_mime.as_deref(), Some("image/jpeg"));
        e.send_ai_file(index, preview.token, "look").unwrap();
        let raw = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!raw.contains("secret-name.png"));
        let json = response_json(&raw);
        let content = &json["messages"][1]["content"];
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "look");
        assert_eq!(content[1]["type"], "image_url");
        assert!(
            content[1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/jpeg;base64,")
        );
        wait_finish(&mut e, &[index]);
        thread.join().unwrap();
        assert!(e.ai_payloads.is_empty());
        assert!(e.ai_pending.is_empty());
        let sent = e.data.contacts[index]
            .messages
            .iter()
            .find(|m| m.mine)
            .unwrap();
        let file = sent.file.as_ref().unwrap();
        assert!(file.picture);
        assert!(file.complete());
        assert!(file.data.is_none());
        cleanup(dir);
    }

    #[tokio::test]
    async fn text_attachment_is_a_file_block_and_not_stored() {
        let (mut e, dir) = offline("ai-text-file");
        let (port, rx, thread) = server_once(None);
        let index = e
            .add_ai(&format!("http://127.0.0.1:{port}/v1"), "model")
            .unwrap();
        let preview = e
            .prepare_ai_file(index, "error.log", b"first\nsecond\n".to_vec())
            .unwrap();
        assert!(!preview.image);
        assert_eq!(preview.size, 13);
        e.send_ai_file(index, preview.token, "").unwrap();
        let raw = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let json = response_json(&raw);
        let text = json["messages"][1]["content"].as_str().unwrap();
        assert_eq!(
            text,
            "File: error.log\n--- begin file ---\nfirst\nsecond\n\n--- end file ---"
        );
        wait_finish(&mut e, &[index]);
        thread.join().unwrap();
        let sent = e.data.contacts[index]
            .messages
            .iter()
            .find(|m| m.mine)
            .unwrap();
        let file = sent.file.as_ref().unwrap();
        assert!(!file.picture);
        assert!(file.data.is_none());
        assert!(e.ai_payloads.is_empty());
        cleanup(dir);
    }

    #[tokio::test]
    async fn attachment_input_validation_and_one_at_a_time() {
        let (mut e, dir) = offline("ai-file-validation");
        let index = e.add_ai("http://127.0.0.1:11434/v1", "model").unwrap();
        assert!(
            e.prepare_ai_file(index, "x.pdf", b"%PDF-1.7".to_vec())
                .is_err()
        );
        assert!(e.prepare_ai_file(index, "x.bin", b"a\0b".to_vec()).is_err());
        assert!(e.prepare_ai_file(index, "x.txt", vec![0xff]).is_err());
        assert!(e.prepare_ai_file(index, "x.txt", Vec::new()).is_err());
        let first = e.prepare_ai_file(index, "a.txt", b"ok".to_vec()).unwrap();
        assert!(e.prepare_ai_file(index, "b.txt", b"ok".to_vec()).is_err());
        e.cancel_ai_file(first.token);
        assert!(e.prepare_ai_file(index, "b.txt", b"ok".to_vec()).is_ok());
        cleanup(dir);
    }

    #[tokio::test]
    async fn canceling_an_attachment_closes_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = channel();
        let (closed_tx, closed_rx) = channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = Vec::new();
            let mut part = [0; 8192];
            loop {
                let n = stream.read(&mut part).unwrap();
                if n == 0 {
                    return;
                }
                bytes.extend_from_slice(&part[..n]);
                if let Some(head) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let end = head + 4;
                    let text = String::from_utf8_lossy(&bytes[..end]);
                    let len = text
                        .split("\r\n")
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .and_then(|n| n.parse::<usize>().ok())
                        .unwrap_or(0);
                    if bytes.len() >= end + len {
                        break;
                    }
                }
            }
            let _ = ready_tx.send(());
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let closed = match stream.read(&mut part) {
                Ok(0) => true,
                Ok(_) => false,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    false
                }
                Err(_) => true,
            };
            let _ = closed_tx.send(closed);
        });
        let (mut e, dir) = offline("ai-file-cancel");
        let index = e
            .add_ai(&format!("http://127.0.0.1:{port}/v1"), "model")
            .unwrap();
        let preview = e.prepare_ai_file(index, "a.txt", b"ok".to_vec()).unwrap();
        e.send_ai_file(index, preview.token, "").unwrap();
        for _ in 0..100 {
            e.tick();
            if e.ai_in_flight_at(index) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(e.ai_in_flight_at(index));
        ready_rx.recv_timeout(Duration::from_secs(4)).unwrap();
        e.set_ai_enabled_at(index, false).unwrap();
        assert!(closed_rx.recv_timeout(Duration::from_secs(4)).unwrap());
        assert!(!e.ai_in_flight_at(index));
        assert!(e.ai_payloads.is_empty());
        assert!(e.ai_cancel.is_empty());
        server.join().unwrap();
        cleanup(dir);
    }

    #[tokio::test]
    async fn restart_marks_a_queued_attachment_failed() {
        let (mut e, dir) = offline("ai-file-restart");
        let index = e.add_ai("http://127.0.0.1:11434/v1", "model").unwrap();
        e.set_ai_enabled_at(index, false).unwrap();
        let preview = e.prepare_ai_file(index, "a.txt", b"ok".to_vec()).unwrap();
        e.send_ai_file(index, preview.token, "").unwrap();
        drop(e);
        let opened =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap();
        let Unlocked::Open(e) = opened else {
            panic!("state did not open");
        };
        let m = e.data.contacts[index]
            .messages
            .iter()
            .find(|m| m.mine)
            .unwrap();
        assert!(matches!(m.status, Status::Failed(_)));
        cleanup(dir);
    }

    #[test]
    fn default_names_are_useful() {
        assert_eq!(
            crate::ai::default_name(crate::ai::Preset::Ollama.base_url(), "llama"),
            "Ollama"
        );
        assert_eq!(
            crate::ai::default_name(
                crate::ai::Preset::OpenRouter.base_url(),
                "deepseek/deepseek-chat"
            ),
            "DeepSeek"
        );
        assert_eq!(
            crate::ai::default_name(crate::ai::Preset::Gemini.base_url(), "gemini-2.5-flash"),
            "Gemini"
        );
    }
}

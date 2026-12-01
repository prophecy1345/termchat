use super::*;
use crate::ai::{Dial as AiDial, Endpoint, Preset, Request};
use crate::data::{AiConfig, AiKey, new_ai_key};
use zeroize::Zeroize;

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

    pub fn ai_contacts(&self) -> Vec<(usize, AiSettings)> {
        self.data
            .contacts
            .iter()
            .enumerate()
            .filter_map(|(i, _)| self.ai_settings_at(i).map(|s| (i, s)))
            .collect()
    }

    pub fn ai(&self) -> Option<usize> {
        self.ai_contacts().first().map(|(i, _)| *i)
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

    pub fn ai_settings(&self) -> Option<AiSettings> {
        self.ai().and_then(|i| self.ai_settings_at(i))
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
        self.persist();
        Ok(index)
    }

    pub fn edit_ai(&mut self, index: usize, base_url: &str, model: &str) -> Result<(), String> {
        let (endpoint, model) = Self::validate_ai_input(base_url, model)?;
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        let config = &mut self.data.ai_contacts[at];
        config.base_url = endpoint.base;
        config.model = model;
        self.persist();
        Ok(())
    }

    pub fn configure_ai(&mut self, base_url: &str, model: &str) -> Result<usize, String> {
        self.add_ai(base_url, model)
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
        self.persist();
        if enabled {
            self.start_ai(index);
        }
        Ok(())
    }

    pub fn set_ai_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let index = self.ai().ok_or("AI is not configured")?;
        self.set_ai_enabled_at(index, enabled)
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
        self.persist();
        Ok(())
    }

    pub fn replace_ai_key(&mut self, key: String) -> Result<(), String> {
        let index = self.ai().ok_or("AI is not configured")?;
        self.replace_ai_key_at(index, key)
    }

    pub fn remove_ai_key_at(&mut self, index: usize) -> Result<(), String> {
        let at = self.ai_config_index(index).ok_or("no such AI contact")?;
        self.data.ai_contacts[at].key = None;
        self.persist();
        Ok(())
    }

    pub fn remove_ai_key(&mut self) -> Result<(), String> {
        let index = self.ai().ok_or("AI is not configured")?;
        self.remove_ai_key_at(index)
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
        for m in &mut self.data.contacts[index].messages {
            m.ai_before_clear = true;
        }
        self.persist();
        Ok(())
    }

    pub fn clear_ai_memory(&mut self) -> Result<(), String> {
        let index = self.ai().ok_or("no AI contact")?;
        self.clear_ai_memory_at(index)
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
        self.data.contacts.remove(index);
        self.persist();
        Ok(())
    }

    pub fn delete_ai(&mut self) {
        if let Some(index) = self.ai() {
            let _ = self.delete_ai_at(index);
        }
    }

    fn next_ai_generation(&mut self, key: Ed25519Key) -> u64 {
        let generation = self.ai_generations.entry(key).or_insert(0);
        *generation = generation.wrapping_add(1);
        *generation
    }

    fn cancel_ai_key(&mut self, key: &Ed25519Key, why: &str) {
        self.next_ai_generation(*key);
        if let Some(id) = self.ai_in_flight.remove(key)
            && let Some(i) = self.ai_index_by_key(key)
            && let Some(m) = self.data.contacts[i]
                .messages
                .iter_mut()
                .find(|m| m.mine && m.id == Some(id))
        {
            m.status = Status::Failed(why.into());
        }
    }

    pub fn ai_in_flight_at(&self, index: usize) -> bool {
        self.data
            .contacts
            .get(index)
            .is_some_and(|c| self.ai_in_flight.contains_key(&c.key))
    }

    pub fn ai_in_flight(&self) -> bool {
        !self.ai_in_flight.is_empty()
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
        let Some((row, id, text)) = self.data.contacts[i]
            .messages
            .iter()
            .enumerate()
            .find(|(_, m)| m.mine && m.status == Status::Queued)
            .map(|(n, m)| (n, m.id.unwrap_or(0), m.text.clone()))
        else {
            return;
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
        let mut messages = crate::ai::memory_messages(&self.data.contacts[i].messages);
        messages.push((true, text));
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
        self.data.contacts[i].messages[row].status = Status::Sending(0);
        self.persist();
        let tx = self.ai_results_tx.clone();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "AI runtime failed".to_string())
                .and_then(|rt| rt.block_on(crate::ai::completion(request, dial)));
            let _ = tx.send((key, generation, result));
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
                    for text in parts {
                        let mut answer = Msg::default();
                        answer.mine = false;
                        answer.text = text;
                        answer.at = now();
                        answer.status = Status::Received;
                        self.data.contacts[i].messages.push(answer);
                        if unread {
                            self.data.contacts[i].unread += 1;
                        }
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
        e.edit_ai(index, "http://localhost:11434/v1", "second")
            .unwrap();
        let settings = e.ai_settings_at(index).unwrap();
        assert_eq!(settings.base_url, "http://localhost:11434/v1");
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

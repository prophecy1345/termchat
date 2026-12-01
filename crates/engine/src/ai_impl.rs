use super::*;
use crate::ai::{AI_KEY, Dial as AiDial, Endpoint, Preset, Request};
use crate::data::{AiConfig, AiKey};
use zeroize::Zeroize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiSettings {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub key_stored: bool,
}

impl Engine {
    pub fn ai(&self) -> Option<usize> {
        self.data.contacts.iter().position(|c| c.ai)
    }

    pub fn ai_settings(&self) -> Option<AiSettings> {
        self.data.ai.as_ref().map(|c| AiSettings {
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

    pub fn configure_ai(&mut self, base_url: &str, model: &str) -> Result<usize, String> {
        let endpoint = crate::ai::parse_endpoint(base_url)?;
        let model = model.trim();
        if model.is_empty() {
            return Err("model is empty".into());
        }
        if model.len() > 200 || model.chars().any(|c| c.is_control()) {
            return Err("model is invalid".into());
        }
        let config = self.data.ai.get_or_insert_with(AiConfig::default);
        config.enabled = true;
        config.base_url = endpoint.base;
        config.model = model.into();
        let index = match self.ai() {
            Some(i) => i,
            None => {
                let at = self.data.people();
                self.data.contacts.insert(
                    at,
                    Contact {
                        key: AI_KEY,
                        ai: true,
                        understands: u16::MAX,
                        ..Default::default()
                    },
                );
                at
            }
        };
        self.persist();
        Ok(index)
    }

    pub fn set_ai_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let config = self.data.ai.as_mut().ok_or("AI is not configured")?;
        config.enabled = enabled;
        if !enabled {
            self.cancel_ai("AI is disabled");
        }
        self.persist();
        Ok(())
    }

    pub fn replace_ai_key(&mut self, mut key: String) -> Result<(), String> {
        if key.trim().is_empty() {
            key.zeroize();
            return Err("API key is empty".into());
        }
        let trimmed = key.trim().to_string();
        key.zeroize();
        let config = self.data.ai.as_mut().ok_or("AI is not configured")?;
        config.key = Some(AiKey(trimmed));
        self.persist();
        Ok(())
    }

    pub fn remove_ai_key(&mut self) -> Result<(), String> {
        let config = self.data.ai.as_mut().ok_or("AI is not configured")?;
        config.key = None;
        self.persist();
        Ok(())
    }

    pub fn clear_ai_memory(&mut self) -> Result<(), String> {
        let i = self.ai().ok_or("no AI contact")?;
        self.cancel_ai("cancelled");
        for m in &mut self.data.contacts[i].messages {
            m.ai_before_clear = true;
        }
        self.persist();
        Ok(())
    }

    pub fn delete_ai(&mut self) {
        self.ai_generation = self.ai_generation.wrapping_add(1);
        self.ai_in_flight = None;
        if let Some(i) = self.ai() {
            self.data.contacts.remove(i);
        }
        self.data.ai = None;
        self.persist();
    }

    fn cancel_ai(&mut self, why: &str) {
        self.ai_generation = self.ai_generation.wrapping_add(1);
        if let Some(id) = self.ai_in_flight.take()
            && let Some(i) = self.ai()
            && let Some(m) = self.data.contacts[i]
                .messages
                .iter_mut()
                .find(|m| m.mine && m.id == Some(id))
        {
            m.status = Status::Failed(why.into());
        }
    }

    pub fn ai_in_flight(&self) -> bool {
        self.ai_in_flight.is_some()
    }

    pub(super) fn start_ai(&mut self, i: usize) {
        if self.ai_in_flight.is_some() {
            return;
        }
        let Some(config) = self.data.ai.clone() else {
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
        self.ai_generation = self.ai_generation.wrapping_add(1);
        let generation = self.ai_generation;
        self.ai_in_flight = (id != 0).then_some(id);
        self.data.contacts[i].messages[row].status = Status::Sending(0);
        self.persist();
        let tx = self.ai_results_tx.clone();
        std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| "AI runtime failed".to_string())
                .and_then(|rt| rt.block_on(crate::ai::completion(request, dial)));
            let _ = tx.send((generation, result));
        });
    }

    pub(crate) fn finish_ai(&mut self) {
        while let Ok((generation, result)) = self.ai_results.try_recv() {
            if generation != self.ai_generation {
                continue;
            }
            let Some(id) = self.ai_in_flight.take() else {
                continue;
            };
            let Some(i) = self.ai() else {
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
                    let unread = self.open != Some(AI_KEY);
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
                            key: AI_KEY,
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
                            .ai
                            .as_ref()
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

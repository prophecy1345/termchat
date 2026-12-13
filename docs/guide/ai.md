---
title: "termchat.app AI contact: your endpoint, your key, explicit consent"
description: "The optional AI contact in termchat.app: OpenAI-compatible endpoints, API keys, Tor, memory, forwarding, deletion, and what the provider can see."
---

# AI contact

Русская версия: [ai.ru.md](ai.ru.md).

AI contacts are optional and none exists by default. Each one is a local pseudo-contact for a model endpoint you choose: a local Ollama server, OpenRouter, Gemini, or another OpenAI-compatible Chat Completions endpoint. You can keep up to eight, each with its own name, endpoint, model, key, memory boundary and history. An AI contact is **not a person**, has no termchat identity or safety number, and nothing sent to it is end-to-end encrypted by termchat.

The boundary is strict: the AI never reads your other chats. Only text you type in its chat, one message you explicitly forward there, or one file you explicitly attach and confirm there goes to the provider. There is no whole-chat export to AI, no automatic summary, and no audio input in this version.

## Turning it on

Until you turn on **AI contacts** in the settings, the apps show no AI menu, tab or button: terminal **Ctrl+P → s**, tab **interface**; desktop **Settings → Appearance**; Android ⋮ → **Settings → Appearance**. Once an AI contact exists, everything stays visible even with the setting off. Then:

- **Terminal:** **Ctrl+P**, then **q** for the AI settings, or **d** in the same menu to add one directly. (`i` already means an incognito invite.)
- **Desktop:** **Settings → AI → Add AI contact**, or **Add → AI contact** at the bottom left. **Fill in** puts a preset address into the form.
- **Android:** ⋮ → **Settings → AI**, or **Add AI contact** on the **Add contact** screen.

Fill in the base URL, model and optional API key. New contacts are named after the provider or model by default; the name can be changed like any local contact name. **Edit endpoint and model** opens the current values, so a model or address can be changed without retyping everything. A new model or path keeps the key and memory. A new host or port is another provider: saving removes the stored key and clears memory, so the new server never gets the old key or the old conversation; add its key afterwards. The key is never shown and is replaced only through its separate action. Presets are for a new contact, not a hidden overwrite of an existing one.

Presets fill only the base URL:

- Ollama local: `http://127.0.0.1:11434/v1`
- OpenRouter: `https://openrouter.ai/api/v1`
- Gemini: `https://generativelanguage.googleapis.com/v1beta/openai`

The model is never hard-coded; type the exact model your endpoint offers. HTTPS is required. Plain HTTP is accepted only for `localhost`, `127.0.0.1` or `::1` on the same device. Userinfo, query strings, fragments and redirects are rejected.

On Android a localhost endpoint normally means the phone itself, not your computer. Run the model server there or tunnel it deliberately; otherwise choose a remote HTTPS endpoint.

## The key

Paste an API key only if the endpoint needs one. Use the smallest spending limit and lifetime the provider offers, and revoke the key if the device is lost. The key is stored inside the encrypted termchat state on that one device. It is never shown whole again, never written to a backup, and never synchronized to linked devices. **Replace API key** and **Remove API key** are in the same settings tab.

## Memory and deletion

Every request is stateless to the provider. termchat sends its fixed system prompt, your new input, and at most the last 6 complete question/answer exchanges, limited to 24,000 bytes of plaintext. Deleted, expired and redacted messages are not included.

**Clear memory** on one AI contact stops future requests to it from using earlier local messages. **Delete AI contact** removes that pseudo-contact, its local history, settings and stored key from that device, without touching another AI contact. Neither can take back what the provider already received; the provider keeps it under its own policy.

## Files and images

An AI contact accepts one attachment at a time, only through the attach action and its confirmation. Supported input is deliberately narrow:

- UTF-8 text without NUL bytes, at most 256 KiB. It is sent inside the chat request in a marked `File:` block.
- PNG, JPEG, WebP or GIF images, at most 10 MiB. Only the first GIF frame is used. The image is decoded by termchat's Rust decoder, orientated, limited to 2048 pixels on its longest side and encoded again as JPEG or PNG. All metadata is stripped; the source image's file name is never sent.
- PDF and every other type are rejected before any request.

Before anything is sent, the confirmation shows the file name, source size, type, exact AI contact and host, the plaintext-at-provider warning, and for an image the exact outgoing MIME type and re-encoded size. Escape or Cancel destroys the prepared bytes; nothing has left the device.

The bytes are volatile. They are not written to the state file, a backup or a spool, and they are destroyed after success, failure, cancellation or deletion. If the app restarts before the answer, the attachment fails locally and must be attached again. Only one file-bearing message per AI contact may be waiting or in flight.

The request does not use a provider file-upload API and does not advertise an image-detail knob. Whether a model can use images depends entirely on the endpoint and model you configured. Pick a vision model: OpenRouter lists them with image input ([models](https://openrouter.ai/models?input_modalities=image)), Gemini models take images through its [OpenAI-compatible endpoint](https://ai.google.dev/gemini-api/docs/openai#image-understanding), and Ollama needs a [vision model](https://docs.ollama.com/capabilities/vision) such as one of the Gemma 3 or Qwen VL families. A model without image input answers with an ordinary error.

## Forwarding

Forwarding to AI is deliberately separate:

1. open one text message's actions and choose **Forward**;
2. the AI row is marked as sent to the model provider;
3. a confirmation names the destination again;
4. only then the text is sent.

A text message asks for the forwarding confirmation described above. A document or image that is still held locally can be forwarded only through the same attachment confirmation as a newly picked file. A disappearing local copy is still plain text at the provider; the provider does not inherit termchat's deletion timer.

## Network and Tor

Requests do not pass through the termchat relay. With Tor off, the provider sees your IP address and the local network sees the destination and timing, though TLS hides the content. With Tor on, the request uses an isolated Arti circuit: the provider normally sees a Tor exit instead of your IP, while the local network sees Tor use.

A loopback endpoint always connects directly on the device itself. A private LAN address is not loopback: with Tor on it fails rather than making a local-network exception. If a provider blocks Tor exits, the request fails; there is no silent direct fallback.

Tor never makes the provider blind. The provider still sees the API key or account, model, prompt content, timing, sizes and rate.

## Errors and answers

Each AI contact runs one request at a time; different AI contacts may answer concurrently. Failure is local to that AI chat: unauthorized, rate-limited, unreachable, timed out or malformed responses do not affect real contacts, another AI contact or the relay. Retries are manual. Raw provider error bodies are not copied into the chat.

Answers are untrusted text. They are cleaned, capped at 12,000 bytes and split into at most three messages. termchat never executes commands, opens links, fetches images, changes settings or sends messages because a model asked.

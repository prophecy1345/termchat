---
title: "An AI in your contact list, without a server or a chat-app account: termchat.app 0.54"
description: "termchat.app 0.54 adds AI contacts: up to eight local pseudo-contacts that talk to an OpenAI-compatible endpoint you choose, a local Ollama, OpenRouter or Gemini. The AI never reads your other chats, the key never goes into a backup, and the chat says plainly that it is not end-to-end encrypted."
date: 2026-12-02
lang: en
---

I ask a model something a dozen times a day. Translate this message from a friend. Explain this line from a lab report. Help me answer a landlord without sounding rude. And every time it meant switching to another app, signed in with an email, where every question I ever asked sits in a history tied to my account.

0.54 puts the model where the rest of my conversations already are: in the contact list.

## What it is

An AI contact is a chat with a model at an address you choose. Ollama on your own laptop, OpenRouter, Gemini, or any other endpoint that speaks the OpenAI Chat Completions format. You give it a base URL, a model name and, if the provider needs one, an API key. That's the whole setup. You can keep up to eight side by side: a local model for private things, a big cloud model for hard questions, a cheap fast one for translations.

On the desktop it's Add → AI contact. On Android, Settings → AI. In the terminal, Ctrl+P and then d. None exists until you add one.

## Why not just use the AI app

The chat apps are good. But each one is its own account, usually an email or a phone number, and by default your whole history lives on the vendor's servers under that account. Switching to another model means another app and another account. Your questions about health, money and family end up in a profile somewhere.

With an AI contact there is no chat-app account. The provider gets an API request: the text you sent, the model, the key. The history lives on your device, inside termchat's encrypted state, not in a profile on the vendor's site. With Tor turned on, the request goes through an isolated Tor circuit, so the provider normally sees a Tor exit instead of your IP address. And with a local Ollama, nothing leaves your machine at all.

It also kills a whole category of switching. The friend's message in Portuguese is already in termchat. You forward that one message to the AI contact, confirm, and the translation shows up next to it.

## What it is not

I want to be precise here, because "AI in a privacy messenger" sounds like a contradiction.

An AI contact is not end-to-end encrypted. A remote provider receives your text in the clear and keeps it under its own policy, which termchat cannot check. That's why the chat carries one line that doesn't go away: `AI · NOT END-TO-END ENCRYPTED` and the host your text goes to. It has no fingerprint and no safety number, so it can't be mistaken for a person.

The AI never reads your other chats. There is no "summarize this conversation", no automatic replies, no access to contacts, notes or files. Only two things reach the model: what you type in its chat, and one text message at a time that you forward there yourself, after a confirmation that names the destination. Documents and pictures can't be forwarded to it.

Its answers are treated like text from a stranger. They're cleaned, capped at 12,000 bytes, and shown through the same restricted Markdown as everything else. termchat never opens a link, runs a command or changes a setting because a model said so.

## Small decisions that matter

The API key is stored inside the encrypted state on that one device. It's never shown whole again, never written into a backup and never copied to a linked device. If you restore a backup, you paste the key again. Give it the smallest spending limit your provider offers.

Memory is short on purpose: each request carries at most the last six question-and-answer pairs, no more than 24,000 bytes. Clear memory cuts it off for the future. Deleting an AI contact removes its history, settings and key from the device. Neither can take back what a remote provider already received, and the app says so.

Requests don't go through the termchat relay at all, so the relay sees nothing new. If the provider is down or rejects your key, only that AI chat shows an error. Messages to real people keep flowing.

No new libraries came with it. One small HTTP client over the TLS and Tor stack the app already had, and no vendor SDKs.

## Before this

Back in November there was already a way to have an AI as a contact: a Python bot running next to `termchat daemon` on your own server. It still works, and it's still the option if you want a bot that answers while your laptop sleeps. But it needed a machine that stays on, a second identity and a handful of environment variables. Now it's a form with three fields.

The full details, including what each provider can see, are in the [AI contact guide](/docs/ai/) and the decision record, ADR-059.

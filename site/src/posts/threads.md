---
title: "Threads that old versions can read: termchat.app 0.59"
description: "termchat.app 0.59 adds threads: a message with answers shows \"N replies\" and opens one flat list of everything said to it. Nothing new goes over the wire, so a friend on an older version still reads every answer."
date: 2026-12-06
lang: en
---

A group chat about Friday lunch goes like this. Someone asks where, three people answer, someone answers an answer, and in between there's a photo of a cat and a question about the deploy. Ten minutes later nobody can find the place everyone agreed on.

Answers have been in termchat.app for a while: every message can point at the one it answers, and the chat shows a quote above it. 0.59 adds the obvious next step. Under a message with answers there's now a line like "3 replies · last 2m", and opening it shows the message on top and every answer under it, oldest first, with its own field to write in.

## A thread is only a way of looking

The tempting design is the one from big chat apps: a thread is its own little room, and its messages leave the main chat. I didn't do that, and the reason is your friend who hasn't updated yet.

An older app knows nothing about threads. If answers vanished from the main chat on the new app, two people in the same group would see two different conversations. So a thread here adds nothing on the wire. It is built on your device from the answers that already exist: a thread reply is an ordinary answer to the thread's first message. The older app shows it as a quote, the newer one also counts it under the first message. The main chat keeps every message in its place.

The same reason decides where an answer in a thread points. It always points at the thread's first message, not at the newest answer. On an older app the quote then reads "lunch on friday?" and not "ok", which is the more useful thing to see.

Answers to answers go into the same thread. There's one level: no tree inside, no thread inside a thread.

## Built from what the other side sends

The thread is put together by walking up the "this answers that" links to the first message. Those links come from other people's devices, and a modified app can send anything: a message that answers itself, two messages that answer each other, a chain ten thousand long, or a link to a message ID that two people in the group both used. All of those end without a thread and without a hang. The walk visits each message once, so a long chat costs one pass over it. A group ID that appears twice is treated as unknown instead of guessed.

## The bug the review caught

The desktop app keeps the thread list between frames and rebuilds it when something happens. "When something happens" was the engine's list of events: a new message, a reaction, a send. A message that disappears on its timer doesn't make an event: it just goes. The rows below it moved up, and the cached list still pointed at the old row numbers, so "2 replies" could show up under the wrong message until the next event. Now the list is also rebuilt when the number of messages changes, and there's a test that removes a row behind the app's back.

## Where to find it

- **Terminal:** pick a message with Shift+↑ and press **t**. The thread takes the whole window; Esc goes back and keeps what you typed.
- **Desktop:** right-click, **Open thread**, or click the replies line. The thread opens as a panel on the right.
- **Android:** tap the replies line. Back returns to the chat.

## The fine print

The replies line counts all answers, not unread ones; unread stays per chat, as before. If the first message is deleted, its thread stays and you can still answer. If it disappeared on its timer or you cleared the history, the thread goes with it, and what's left are ordinary answers. Notes and AI chats have no threads. A long thread scrolls its first message off the top for now.

The details are in the guide: [Messages: threads](https://termchat.app/docs/messages/#threads).

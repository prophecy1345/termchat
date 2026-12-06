---
title: "Threads that keep a group chat readable: termchat.app 0.59"
description: "termchat.app 0.59 adds threads to groups: answers to a message move into its thread, and the chat shows only \"N replies\" under it. Direct chats keep plain answers. Nothing new goes over the wire."
date: 2026-12-06
lang: en
---

A group chat about Friday lunch goes like this. Someone asks where, three people answer, someone answers an answer, and in between there's a photo of a cat and a question about the deploy. Ten minutes later nobody can find the place everyone agreed on, and the deploy question is buried under pizza.

Answers have been in termchat.app for a while: every message can point at the one it answers, and the chat shows a quote above it. That's fine between two people. In a group, every side conversation lands in the same stream. So 0.59 adds threads, and only to groups.

## What changes in a group

Under a message with answers there's now a line like "3 replies · last 2m". The answers themselves are no longer in the group's chat. They are in the thread: the message on top, every answer under it, oldest first, and a field to write in. The chat itself keeps only the messages that start something.

Answering a message in a group opens its thread. It doesn't matter whether anyone answered yet: the first answer starts it. Answers to answers go into the same thread too. There's one level, with no tree inside and no thread inside a thread.

The first release of this, 0.59.0, kept every answer in the chat as well and only added the thread on top. In use that was the worst of both: the chat stayed exactly as cluttered, and the same messages showed up twice. 0.59.1 moves the answers out.

## Why direct chats have none

Between two people a thread is overhead. There's one conversation, and a quote above an answer is enough to follow it. So a direct chat keeps plain answers, as before.

## Nothing new on the wire

A thread is put together on your device from the answers that already exist. An answer in a thread is an ordinary answer pointing at the thread's first message. Nothing else is sent, and the relay sees nothing new.

That has one visible effect. A member who hasn't updated yet has an app that knows nothing about threads, so they see every answer in the chat, with its quote, as they always did. Nobody misses a message. Only the view differs.

The thread's first message is also why an answer in a thread points at it, not at the newest answer. On an older app the quote then reads "lunch on friday?" and not "ok", which is the more useful thing to see.

## Built from what other people send

The thread is found by walking up the "this answers that" links to the first message. Those links come from other people's devices, and a modified app can send anything: a message that answers itself, two messages that answer each other, a chain ten thousand long, or a link to a message ID that two members both used. All of those end without a thread and without a hang. The walk visits each message once, so a long group costs one pass. An ID that appears twice is treated as unknown instead of guessed.

## The bug the review caught

The desktop app keeps the thread list between frames and rebuilds it when something happens. "When something happens" was the engine's list of events: a new message, a reaction, a send. A message that disappears on its timer doesn't make an event: it just goes. The rows below it moved up, and the cached list still pointed at the old row numbers, so "2 replies" could show up under the wrong message until the next event. Now the list is also rebuilt when the number of messages changes, and there's a test that removes a row behind the app's back.

## Where to find it

- **Terminal:** pick a message with Shift+↑ and press Enter. The thread takes the whole window; Esc goes back and keeps what you typed.
- **Desktop:** **Answer**, a double-click, or the replies line. The thread opens as a panel on the right.
- **Android:** **Answer** in the long-press menu, or a tap on the replies line. Back returns to the group.

## The fine print

The replies line counts all answers, not unread ones; unread stays per group, as before. If the first message is deleted, its thread stays and you can still answer. If it disappeared on its timer, the thread comes apart and its answers show up in the chat again. A document is answered in the chat, not in a thread. A long thread scrolls its first message off the top for now.

The details are in the guide: [Messages: threads](https://termchat.app/docs/messages/#threads).

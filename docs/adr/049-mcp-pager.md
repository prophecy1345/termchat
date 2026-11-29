# ADR-049: `termchat mcp`, a pager for coding agents

Status: **accepted** (owner, 2026-11-29), with Notes as a target in the first version. Русская версия: [049-mcp-pager.ru.md](049-mcp-pager.ru.md). Builds on [ADR-029](029-daemon.md) (daemon), [ADR-032](032-ask.md) (`ask`) and D3 in the plan. Encryption and the protocol do not change.

## Context

A coding agent (Claude Code, Codex, Cursor and others) can work for an hour on its own. The owner is not at the computer. They want the phone to say "done", or to ask "may I drop this migration?" and take a yes or no, without opening the laptop.

These agents speak MCP (Model Context Protocol). A local MCP server is a program the agent starts, talking JSON-RPC over stdin and stdout. One config line adds it, for example `claude mcp add termchat -- termchat mcp --to alice`.

termchat already has all the parts: a daemon that holds the unlocked state (ADR-029), `send`, and `ask` with a one-time code (ADR-032). What is missing is the MCP face.

The risk is new. An agent reads untrusted text: web pages, issues, files of other people. Text like that can steer it (prompt injection). Whatever the agent may do through termchat, an attacker who steers the agent may do too.

## Decision

### 1. A command, not a daemon entry

`termchat mcp (--to <contact> | --notes) [--expires <time>]` is a client of the running daemon, like `send` and `ask`. It speaks MCP over stdio and uses the daemon's existing `send` and `ask` requests. The daemon gets no new socket. Its `send` and `ask` requests learn one new target, Notes (section 2). It runs on Linux and macOS, as the daemon does.

The MCP process never sees the password. If no daemon runs for its `TERMCHAT_HOME`, every tool answers "termchat daemon is not running".

### 2. One recipient, fixed in the config line

`--to` names one contact, set by the owner in the config line. The agent cannot choose or change it. The contact must be accepted and fingerprint-verified: the same check as `ask`.

`--notes` instead writes to the owner's own Notes (ADR-046): the daemon runs the owner's identity, and the phone is one of its linked devices. The agent's messages appear in Notes on every device of the owner.

- An `ask` in Notes takes its reply from a note written on any of the owner's own linked devices: `yes <code>` or `no <code>`, the same exact form as ADR-032. Our own devices were linked by the owner and check each other's keys (ADR-028), so here, unlike a contact's linked devices, they count. A reply that arrives as an edit, a copy of a chat, a group message or from anyone else does not count.
- `--notes` needs at least one linked device that takes notes; otherwise `ask` answers "no device to ask" at once.
- `--to` and `--notes` exclude each other.

Two setups, the owner picks:
- **Notes**: no second identity, nothing to verify, the questions sit among the owner's notes.
- **Own identity for the agent** (its own `TERMCHAT_HOME`, as the relay-box bot on the VPS), the owner's phone its only contact: every message from the agent shows in a chat of its own.

### 3. Two tools, nothing else

- **`notify(text)`**: sends `text` to the contact. At most 4,000 bytes. The answer is "sent" or why not.
- **`ask(question, minutes)`**: sends the question with a one-time code, exactly as `termchat ask`, and waits. `minutes` is 1 to 60, default 10. The answer is `yes`, `no` or `no answer`.

There is no tool to read messages, list contacts, send files, join groups or change settings. The agent learns only "sent" and the answers to its own questions.

`--expires` (as in `send`) makes every message from this server disappear after that time. Only the owner sets it, in the config line.

### 4. Limits

- At most 10 messages a minute and 60 an hour, `notify` and `ask` together, per MCP process. Over it the tool answers "rate limit, try later".
- One `ask` waits at a time per contact; the daemon already refuses a second (ADR-032).
- Text is sent as typed. The receiving apps clean control and bidi characters and show Markdown as ADR-048 says, as for any message.
- The process writes no message text, question or code to stderr, which MCP clients keep in their logs.

### 5. What a "yes" means here

In ADR-032 the script decides in advance what `yes` allows; the person only confirms that step. Here the agent decides what to do after a `yes`. A `yes` is advice to the agent, not a guard: the agent's own permission settings still decide what it may run. The guide says this plainly.

## Threat model

- **A steered agent** can send the owner up to 60 messages an hour, with any text, including a misleading question. It reaches no one else, reads nothing and learns nothing but `yes`, `no` or `no answer`. A question that looks harmless can hide what the agent will do after a `yes`: the owner should answer only questions they understand, as with any agent permission prompt.
- **The code in `ask`** binds a reply to one question. Another contact cannot answer it (ADR-032).
- **Anyone on the owner's computer** who can reach the daemon's socket can already send as the owner (ADR-029). The MCP server adds nothing to that.
- **Content leaves the machine** only to the chosen contact, end-to-end encrypted. The relay sees what it sees for any message. What the agent writes into `notify` may include code or secrets it read; `--expires` limits how long it stays on the phone.

## Rejected

- **A remote HTTPS MCP server** (Delta supports only those): it needs a listening port, TLS and authentication, and puts the pager on the network. Claude Code inside Delta can still use the local one.
- **Reading incoming messages as a tool**: it would let a steered agent read the owner's chats, and turn the phone into a remote control for the agent. D2 says no commands by message.
- **A new request in the daemon**: `send` and `ask`, with Notes as a target, cover both tools.
- **An MCP SDK crate**: the subset we need (initialize, tools/list, tools/call, ping) is about 150 lines over `serde_json`, which we already use. No new dependency.

## Acceptance

- Against a local relay: `notify` and `ask` (`yes`, `no`, timeout) from a real MCP client (Claude Code), and from a test that speaks JSON-RPC to the process.
- Tests: an `ask` in Notes is answered from our linked device and not from a contact, an edit or a group; the recipient cannot be changed by tool arguments; the rate limit; the text limit; no daemon; unknown tools and malformed JSON-RPC get errors, not crashes; nothing secret on stderr.
- Guide: a section in `docs/guide/scripts.md` and `.ru.md`, with the setup for Claude Code and Codex and the warning of section 5.

## Amendment 1 (2026-11-29, accepted by the owner): ask on the computer first

The owner's wish: a question should reach the phone only when nobody answers it on the computer for a while.

### Decision

- **`--phone-after <time>`** in the config line, for example `5m`, from `0s` to `60m`. Without it, `ask` works as before: straight to the phone.
- With it, `ask` first shows the question **in the MCP client on the computer**, through MCP elicitation (`elicitation/create`, protocol `2025-06-18`): the question and two choices, yes and no. Only when the client declared the `elicitation` capability at `initialize`. A client without it gets the phone at once, as before.
- If the computer gives no answer within `--phone-after`, the same question goes to the phone with its one-time code, as `ask` does now. **The first answer wins**, from either place. The other one is withdrawn: the pending elicitation gets `notifications/cancelled`, and a phone question still open gets a note "answered on the computer: yes" (or no). A `yes <code>` from the phone after that counts for nothing, since the daemon no longer waits for that code.
- On the computer: accept with yes is `yes`, accept with no and decline are `no`, cancel (the dialog closed) sends the question to the phone at once.
- The `minutes` argument stays the whole wait. If `--phone-after` is not shorter than it, the phone is never asked.
- Rate limit: the question counts once (section 4), however many places it is shown.

### Threat model

- **Who answers on the computer.** Whoever sits at it, in the agent's own window, where Claude Code already asks for permissions. The elicitation adds no one who could not already answer those. The phone keeps the one-time code, so another contact still cannot answer (ADR-032).
- **A steered agent** can still only ask; it does not choose where or when the phone is asked, which the owner sets in the config line.
- **The spec says servers must not ask for sensitive information through elicitation.** We ask only yes or no, and the agent's question text is shown as text.
- **Nothing new leaves the machine**: the phone gets the same question as before, or a short "answered on the computer" note.

### Rejected

- **Watching Claude Code's own permission prompts** and forwarding them: the MCP server cannot see them, and answering them from the phone would make the phone a remote control for the computer (D2). The guide's `Notification` hook recipe sends a nudge instead.
- **Sending to the phone at once and also asking on the computer**: two answers for one question, and a buzz in the pocket for every question asked while the owner sits at the computer.

### Acceptance

- A test that speaks JSON-RPC: with the capability, the elicitation comes first; an accept answers without touching the daemon; no answer in time sends the phone question; a phone answer cancels the elicitation; a client without the capability goes straight to the phone.
- With Claude Code: the dialog shows, and the phone is asked after the wait.

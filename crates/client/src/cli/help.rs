//! `termchat --help` and `termchat help COMMAND`: one table for both.

struct Cmd {
    name: &'static str,
    group: &'static str,
    about: &'static str,
    /// Usage lines, options and examples, shown by `termchat help NAME`.
    body: &'static str,
}

const GROUPS: [&str; 6] = [
    "Start",
    "Messages",
    "Scripts and servers",
    "Alerts",
    "Coding agents",
    "Other",
];

const IDENTITY: &str = "Options for commands that open the identity:
  --password-file PATH  read the password from a file with mode 600
  --password-stdin      read the password from stdin
  --timeout SECS        how long to wait for the relay (default 60)";

const CMDS: &[Cmd] = &[
    Cmd {
        name: "init",
        group: "Start",
        about: "create your identity on this device",
        body: "Usage:
  termchat init --nickname NAME [--relay URL] [--onion URL] [--tor]

Options:
  --nickname NAME  the name your contacts see first
  --relay URL      relay address (default: the public relay)
  --onion URL      the relay's onion address
  --tor            connect through Tor

Example:
  termchat init --nickname backup-box --password-file ~/.termchat-pw",
    },
    Cmd {
        name: "invite",
        group: "Start",
        about: "print a one-time invite for a new contact",
        body: "Usage:
  termchat invite

The contact pastes the invite into their app. Each invite works once.",
    },
    Cmd {
        name: "add",
        group: "Start",
        about: "send a contact request from someone's invite",
        body: "Usage:
  termchat add INVITE

They accept the request in their app.",
    },
    Cmd {
        name: "contacts",
        group: "Start",
        about: "list contacts: name, fingerprint and state",
        body: "Usage:
  termchat contacts

CONTACT in other commands is the name shown here, or the start of the
fingerprint. If more than one contact matches, nothing is sent.",
    },
    Cmd {
        name: "groups",
        group: "Start",
        about: "list your groups: ID and name",
        body: "Usage:
  termchat groups [--json]",
    },
    Cmd {
        name: "send",
        group: "Messages",
        about: "send a message to a contact or a group",
        body: "Usage:
  termchat send CONTACT [TEXT] [--expires TIME]
  termchat send (--group NAME | --group-id ID) [TEXT]

TEXT is read from stdin when left out. The command waits until the relay
has the message.

Options:
  --expires TIME  delete the message after TIME: 30s, 5m, 1h or 1d,
                  from 10s to 7d; contacts only
  --group NAME    send to a group by name
  --group-id ID   send to a group by ID (see termchat groups)

Examples:
  termchat send alice \"deploy done\"
  df -h | termchat send --group ops
  printf '%s\\n' \"$DB_PASSWORD\" | termchat send alice --expires 5m

Exit codes: 0 sent, 1 password or state, 2 arguments, 3 no such contact
or more than one, 4 still queued, 5 cannot send to that contact.",
    },
    Cmd {
        name: "send-file",
        group: "Messages",
        about: "send a file of up to 1 MiB to a contact",
        body: "Usage:
  termchat send-file CONTACT PATH

Example:
  termchat send-file alice report.pdf",
    },
    Cmd {
        name: "recv",
        group: "Messages",
        about: "print new messages, each once",
        body: "Usage:
  termchat recv [--from CONTACT] [--wait SECS] [--follow] [--json]
                [--save-dir DIR]
  termchat recv (--group NAME | --group-id ID) [--wait SECS | --follow]
                [--json]

Options:
  --from CONTACT  only messages from this contact
  --wait SECS     wait up to SECS for a first message
  --follow        keep printing until stopped
  --json          one JSON object per line
  --save-dir DIR  save received files here; without it files are not saved

Example:
  termchat recv --from alice --follow --json",
    },
    Cmd {
        name: "unread",
        group: "Messages",
        about: "print the unread count for a status bar",
        body: "Usage:
  termchat unread [--format plain|tmux|waybar]

Counts unread messages in chats, groups and channels that are not muted.
Prints only the number, never a name. Requires a running termchat daemon.

Formats:
  plain   the number (default)
  tmux    \"3 unread\", nothing at zero
  waybar  one line of JSON for a Waybar custom module

Example (tmux):
  set -g status-right '#(termchat unread --format tmux)'",
    },
    Cmd {
        name: "sign",
        group: "Scripts and servers",
        about: "sign text or a file with your main identity",
        body: "Usage:
  termchat sign [FILE]
  termchat sign --detached FILE

Sign UTF-8 text from FILE or stdin to stdout. Use --detached for arbitrary
bytes. It creates FILE.tcsig without overwriting. Limit 1 MiB.
Main device only. A running daemon needs --allow-sign.
Otherwise use --password-file PATH or, with FILE, --password-stdin.
Public signatures expose your main key and cannot be revoked.",
    },
    Cmd {
        name: "verify",
        group: "Scripts and servers",
        about: "verify a public signature offline",
        body: "Usage:
  termchat verify [--contacts] [FILE]
  termchat verify [--contacts] FILE FILE.tcsig

Read signed text from FILE or stdin, or check a separate signature.
Compare the fingerprint independently. Only --contacts opens your identity
(password or daemon) to look up the key.

Exit codes: 0 verified contact, 6 valid but trust unknown or unchecked,
7 bad signature or format, 1 local error, 2 arguments.",
    },
    Cmd {
        name: "daemon",
        group: "Scripts and servers",
        about: "keep the identity open for other commands",
        body: "Usage:
  termchat daemon [--allow-sign]

--allow-sign lets any process running as you sign with your main key.
Signing is disabled by default.

While it runs, other commands need no password and answer at once.
unread, ask, ask-secret, watch, hook, page and mcp require it.
Linux and macOS only.",
    },
    Cmd {
        name: "ask",
        group: "Scripts and servers",
        about: "ask a verified contact to approve, and wait",
        body: "Usage:
  termchat ask CONTACT QUESTION [--timeout SECS|Nm]

They answer from their primary device. Exits 0 on yes, 1 on no and 4
when nobody answered in time. Requires a running termchat daemon.

Options:
  --timeout SECS|Nm  how long to wait (default 10m)

Example:
  termchat ask alice \"Deploy 2.4 to production?\" && ./deploy.sh",
    },
    Cmd {
        name: "ask-secret",
        group: "Scripts and servers",
        about: "ask a verified contact for a password or token",
        body: "Usage:
  termchat ask-secret CONTACT QUESTION [--timeout SECS|Nm]

Prints the value to stdout exactly as sent, and writes it nowhere else.
Exit codes as for ask. Requires a running termchat daemon.

Options:
  --timeout SECS|Nm  how long to wait (default 10m)

Example:
  TOKEN=$(termchat ask-secret alice \"API token for staging?\")",
    },
    Cmd {
        name: "run",
        group: "Scripts and servers",
        about: "run a command and report how it ended",
        body: "Usage:
  termchat run (--to CONTACT | --group NAME | --group-id ID)
               [--name LABEL] [--lines N] [--failures-only] -- COMMAND [ARGS]

Exits with the command's own status.

Options:
  --to CONTACT     report to a contact
  --group NAME     report to a group by name
  --group-id ID    report to a group by ID
  --name LABEL     name in the report (default: the command)
  --lines N        last lines of output to include (default 10)
  --failures-only  report only when the command fails

Example:
  termchat run --to alice --failures-only -- restic backup /srv",
    },
    Cmd {
        name: "watch",
        group: "Scripts and servers",
        about: "get a message when a server goes quiet",
        body: "Usage:
  termchat watch send WATCHER --every SECS
  termchat watch monitor SERVER --notify OWNER --after SECS

The server sends hidden heartbeats to a watcher host. The watcher
messages OWNER when they stop for SECS. Requires a running termchat
daemon on both hosts.

Example:
  termchat watch send watcher-box --every 60
  termchat watch monitor web-1 --notify alice --after 300",
    },
    Cmd {
        name: "systemd-unit",
        group: "Scripts and servers",
        about: "print a unit that reports a failed service",
        body: "Usage:
  termchat systemd-unit (CONTACT | --group NAME) [--password-file PATH]

Prints a systemd unit to stdout and changes nothing. Then add
OnFailure=termchat-failed@%n.service to each unit to watch. Without
--password-file the unit needs a running termchat daemon.

Example:
  termchat systemd-unit alice --password-file /etc/termchat-bot/pw \\
    | sudo tee /etc/systemd/system/termchat-failed@.service",
    },
    Cmd {
        name: "hook",
        group: "Alerts",
        about: "turn monitoring webhooks into messages",
        body: "Usage:
  termchat hook --token-file PATH --route NAME=TARGET [--route ...]
                [--listen 127.0.0.1:9099] [--labels LABEL,...]
                [--quiet HH:MM-HH:MM]
  termchat hook --new-token PATH

TARGET is contact:CONTACT, group:GROUP or group-id:ID, with an optional
:FORMAT: auto (default), alertmanager, kuma or text. Requires a running
termchat daemon.

Options:
  --token-file PATH   the token webhooks must send
  --new-token PATH    write a new random token and exit
  --route NAME=TARGET where /NAME goes
  --listen ADDR       address to listen on (default 127.0.0.1:9099)
  --labels LABEL,...  extra alert labels to include in messages
  --quiet HH:MM-HH:MM quiet hours in UTC: only critical and page alerts
                      go through; the rest come as one summary after

Example:
  termchat hook --token-file /etc/termchat/hook-token \\
    --route ops=group:ops --route me=contact:alice",
    },
    Cmd {
        name: "page",
        group: "Alerts",
        about: "repeat an alert until someone answers",
        body: "Usage:
  termchat page --to CONTACT [--then CONTACT ...] [--key KEY] [--every 5m]
                [--escalate 15m] [--give-up 2h] TEXT

Repeats TEXT until someone answers \"ack CODE\". After --escalate the next
contact is paged too. Exits 0 when acknowledged and 4 when nobody
answered. Requires a running termchat daemon.

Options:
  --to CONTACT    who is paged first
  --then CONTACT  who is paged next, in order
  --key KEY       a name to close the page with termchat resolve
  --every TIME    repeat interval (default 5m)
  --escalate TIME page the next contact too after this long (default 15m)
  --give-up TIME  stop after this long (default 2h)

Example:
  termchat page --to alice --then bob --key db-down \"Postgres is down\"",
    },
    Cmd {
        name: "resolve",
        group: "Alerts",
        about: "end a page and tell everyone paged",
        body: "Usage:
  termchat resolve --key KEY

Example:
  termchat resolve --key db-down",
    },
    Cmd {
        name: "mcp",
        group: "Coding agents",
        about: "MCP server that lets a coding agent message you",
        body: "Usage:
  termchat mcp (--to CONTACT | --notes) [--expires 30s|5m|1h|1d]
               [--phone-after 0s..60m]

An MCP server over stdin and stdout, through the running daemon.
Tools: notify (send a text) and ask (a yes or no question).

Options:
  --to CONTACT        messages go to this contact
  --notes             messages go to your own notes
  --expires TIME      delete messages after TIME
  --phone-after TIME  ask on the computer first, the phone after that long

Example (Claude Code):
  claude mcp add termchat -- termchat mcp --notes",
    },
    Cmd {
        name: "pack",
        group: "Other",
        about: "check an emoji pack file; writes nothing",
        body: "Usage:
  termchat pack check FILE",
    },
];

/// `termchat --help`.
pub fn overview() -> String {
    let mut out = String::from(
        "termchat.app: private messenger for the terminal\n\n\
         Usage: termchat [COMMAND]\n\
         Without a command, termchat opens the chat app.\n",
    );
    for group in GROUPS {
        out.push_str(&format!("\n{group}:\n"));
        for c in CMDS.iter().filter(|c| c.group == group) {
            out.push_str(&format!("  {:<13} {}\n", c.name, c.about));
        }
    }
    out.push_str(&format!(
        "\n{IDENTITY}\n\nState folder: TERMCHAT_HOME, or ~/.termchat\n\n\
         Run 'termchat help COMMAND' for options and examples.\n\
         Guide: https://termchat.app/docs/scripts/"
    ));
    out
}

/// `termchat help NAME` and `termchat NAME --help`.
pub fn command(name: &str) -> Option<String> {
    let c = CMDS.iter().find(|c| c.name == name)?;
    let mut about = c.about.to_string();
    if let Some(first) = about.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    // Some commands are local or use only the daemon. Signing has no timeout.
    let identity = !matches!(
        name,
        "sign"
            | "verify"
            | "unread"
            | "pack"
            | "hook"
            | "mcp"
            | "ask"
            | "ask-secret"
            | "watch"
            | "page"
            | "resolve"
    );
    Some(format!(
        "{about}.\n\n{}{}",
        c.body,
        if identity {
            format!("\n\n{IDENTITY}")
        } else {
            String::new()
        }
    ))
}

/// Terminal colours for help text: headings bold, commands and flags bold
/// cyan, their arguments dim, descriptions as they are.
pub fn paint(text: &str) -> String {
    const BOLD: &str = "\x1b[1m";
    const CMD: &str = "\x1b[1;36m";
    const DIM: &str = "\x1b[2m";
    const RESET: &str = "\x1b[0m";
    let mut out = String::with_capacity(text.len() * 2);
    for line in text.lines() {
        let row = line
            .strip_prefix("  ")
            .filter(|r| !r.starts_with(' '))
            .and_then(|r| r.split_once("  "));
        if !line.starts_with(' ') && line.ends_with(':') {
            out.push_str(&format!("{BOLD}{line}{RESET}"));
        } else if let Some((key, about)) = row.filter(|(k, _)| !k.starts_with("termchat ")) {
            let (name, args) = key.split_once(' ').unwrap_or((key, ""));
            let gap = about.len() - about.trim_start().len();
            out.push_str(&format!(
                "  {CMD}{name}{RESET}{DIM}{}{args}{RESET}  {}{}",
                if args.is_empty() { "" } else { " " },
                " ".repeat(gap),
                about.trim_start()
            ));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out.pop();
    out
}

/// The line after an argument error.
pub fn hint(name: &str) -> String {
    format!("Run 'termchat help {name}' for usage.")
}

/// `termchat: unknown command 'sedn'` with the closest name, if near.
pub fn unknown(name: &str) -> String {
    let near = CMDS
        .iter()
        .map(|c| (distance(name, c.name), c.name))
        .min()
        .filter(|(d, _)| *d <= 2)
        .map(|(_, n)| format!("\nDid you mean '{n}'?"))
        .unwrap_or_default();
    format!("unknown command '{name}'{near}\nRun 'termchat --help' for commands.")
}

/// Edit distance; names are short, so the plain table is enough.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_help_and_reads_well() {
        for name in super::super::COMMANDS {
            if !name.starts_with('-') && name != "help" {
                assert!(command(name).is_some(), "no help for {name}");
            }
        }
        assert!(CMDS.iter().all(|c| GROUPS.contains(&c.group)));
        let all = CMDS
            .iter()
            .filter_map(|c| command(c.name))
            .chain([overview()])
            .collect::<Vec<_>>()
            .join("\n");
        for line in all.lines() {
            assert!(line.chars().count() <= 80, "too wide: {line}");
            assert!(!line.contains("ADR-") && !line.contains('…'), "{line}");
        }
    }

    #[test]
    fn paint_keeps_the_text() {
        let strip = |s: &str| {
            let mut out = String::new();
            let mut esc = false;
            for c in s.chars() {
                match (esc, c) {
                    (_, '\x1b') => esc = true,
                    (true, 'm') => esc = false,
                    (true, _) => {}
                    _ => out.push(c),
                }
            }
            out
        };
        for text in CMDS
            .iter()
            .filter_map(|c| command(c.name))
            .chain([overview()])
        {
            assert_eq!(strip(&paint(&text)), text);
        }
        assert!(paint("  send          send a message").contains("\x1b[1;36msend"));
    }

    #[test]
    fn typos_get_the_nearest_name() {
        assert!(unknown("sedn").contains("Did you mean 'send'?"));
        assert!(unknown("unred").contains("'unread'"));
        assert!(!unknown("frobnicate").contains("Did you mean"));
        assert_eq!(distance("", "ab"), 2);
        assert_eq!(distance("abc", "abc"), 0);
    }
}

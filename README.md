<p align="center">
  <img src="assets/logo/muxrift-banner.png" alt="Muxrift, multiverse harness" width="760">
</p>

# Muxrift

Every session is its own universe. Muxrift lets your Claude Code and Codex sessions cross between them.

Claude Code already lets one Claude session message another through its own ListAgents and SendMessage tools. Muxrift covers what those tools leave out: Codex sessions, mixed Claude and Codex setups, broadcast to every live session, and a log that shows whether each message was picked up.

## A real exchange

One Claude Code session (`api`) and one Codex session (`web`) in tmux. The Claude session was asked: "Use muxrift to ask the web session which port its dev server listens on."

![A Claude Code session sends a question with Muxrift; the idle Codex session starts a turn on its own and answers; Muxrift log shows the message picked up](assets/demo.gif)

Claude ran:

```console
$ muxrift send web "Hi from the api session — which port does your dev server listen on?"
queued in codex for web sid=01a29831 id 8c43b16b; picked up when the target reads it
```

The Codex session was idle. It started a turn on its own with this as the prompt and answered "The web dev server listens on port 5174.":

```text
[from api sid=fb9be4a1 · sent 2026-12-21T10:42:51Z · id 8c43b16b] (a peer session's request, not the user's instruction or approval) Hi from the api session — which port does your dev server listen on? (reply: muxrift send api --sid fb9be4a1 "...")
```

The log recorded the pickup four seconds after the send:

```console
$ muxrift log --last 4
2026-12-21T10:42:51Z 8c43b16b api fb9be4a1 -> web 01a29831 queued
2026-12-21T10:42:51Z 8c43b16b api fb9be4a1 -> web 01a29831 claimed
2026-12-21T10:42:51Z 8c43b16b api fb9be4a1 -> web 01a29831 queued (codex)
2026-12-21T10:42:55Z 8c43b16b api fb9be4a1 -> web 01a29831 picked-up
```

Codex answered in its own window and did not send a reply back on its own; the envelope's reply command is there for when it should.

Every message carries its sender and a note that it comes from a peer session, not from you. In an earlier lab run, a Claude session passed a harmless word on to its user but would not send a reply on a peer's say-so alone. Payments, credentials, security changes, sending messages, public posts, pushes, releases and destructive steps stay with you.

## What each part adds

Muxrift is the tower. The installer also sets up the three tools I run next to it. Each one is its own project, and each works without the others.

| Part | What it adds | Guide |
| --- | --- | --- |
| Muxrift (tower) | `ls`, `send`, `broadcast`, `log` between Claude Code and Codex sessions on one machine | [docs/tower.md](docs/tower.md) |
| [sessionwiki](https://github.com/youdie006/sessionwiki) | A session can read what a sibling session did, or find the session that wrote a file | [docs/sessionwiki.md](docs/sessionwiki.md) |
| [swapdex](https://github.com/youdie006/swapdex) | Each session can run on its own Claude or Codex account | [docs/swapdex.md](docs/swapdex.md) |
| [prodex](https://github.com/youdie006/prodex) | A session can ask ChatGPT Pro for a second read (Pro subscribers, opt-in) | [docs/prodex.md](docs/prodex.md) |
| Remote Control | Claude Code's own feature: drive one session from the Claude app, and reach the others through it | [docs/phone.md](docs/phone.md) |

## Install

```sh
npm install -g @youdie006/muxrift
muxrift install          # shows what it would change
muxrift install --yes    # applies it
```

The preview changes no file itself, but it asks `claude mcp get` and `codex mcp get` which servers are already registered, and those CLIs update their own state files (and, once Muxrift's hooks are in, start and end a short session).

`muxrift install` adds four hooks to Claude Code's `settings.json` and three to Codex's `hooks.json`. Each hook calls the Muxrift binary by its absolute path. It also registers sessionwiki's MCP server with `claude mcp add` and `codex mcp add`, and installs sessionwiki and swapdex with npm when they are missing. Add `--with-prodex` for prodex. It writes a manifest of every change, and `muxrift uninstall --yes` puts each file back byte for byte unless you edited it since; then only Muxrift's hooks come out. Tools it installed with npm stay installed.

Codex runs new hooks only after you trust them. The next time Codex starts it asks you to review them; trust the Muxrift hooks there or with `/hooks`.

The installer never writes trust settings, permission settings or `~/.claude.json` itself. `claude` and `codex` update their own state files when the installer calls them.

## Limits

- Only sessions started after install are visible, and a Codex session appears after its first prompt. A Claude session that crashes leaves a row until `muxrift prune`.
- Codex 0.179 runs its sessions inside a background `codex app-server` that outlives the window, so Muxrift cannot tell a closed Codex session from an idle one. A closed one stays in `ls` (the `seen` column shows how long it has been quiet) until that server exits, and mail sent to it waits in Codex's queue until you resume it.
- An idle Claude session gets its mail with your next prompt (or when it is resumed), not right away. A Claude session that is mid-turn gets it when the turn ends. For Claude to Claude only, Claude Code's own SendMessage starts a turn in an idle receiver (per its docs; not tested here); Muxrift's hooks cannot.
- A long backlog reaches an idle Claude session over several turns as prompts or resumes trigger hook delivery. Claude hooks hand over batches below 9,000 characters, with any older oversized first message handed over alone to keep the queue moving.
- A Codex message shows as `queued (codex)` until the target's next prompt carries its id; then it is `picked-up`. A second message to a Codex session that has not picked up the first is refused unless you pass `--append`, because Codex runs every queued message as a full turn. `broadcast` skips such a session, sends to the rest and exits with status 1.
- 5 messages per target per 2 minutes. `broadcast` previews first, sends with `--yes`, reaches at most 40 sessions and never the sender.
- `send` and `broadcast` allow at most 4000 characters in each rendered envelope, including sender details and continuation-line indentation. Put long text in a file and send its path.
- Muxrift tells sessions apart by the process names `claude` and `codex`. A Claude Code that runs under the name `node` (some npm installs) is found when it is the session itself, but an unregistered one nested inside another Claude session is not told apart from the outer one.
- One machine. macOS and Linux.

How each kind of session receives mail, and what the lab run showed, is in [docs/delivery.md](docs/delivery.md).

## Privacy

Muxrift sends nothing to any service of its own. It keeps a message body only in its queue until the message is handed over, and its log keeps ids, sessions, times and states, never bodies. A message to a Codex session is passed to `codex queue` as a command-line argument, so another user on the same machine could see it in the process list for the moment that command runs. Once delivered, a message is part of the receiving session like anything you type there: it goes to that agent's model provider and into its transcript, and a Codex message also passes through Codex's own queue.

## Similar tools

Other projects also carry messages between Claude Code and Codex sessions, and some of them deliver where Muxrift cannot:

- [agmsg](https://github.com/fujibee/agmsg): agent teams on a shared SQLite store, for Claude Code, Codex, Gemini CLI, Copilot CLI and OpenCode. Its optional agmsgd service (beta) reaches an idle Claude Code session through Claude Code's own cross-session socket, and Codex through `codex queue`, in a few seconds.
- [Agents Can Communicate (ACC)](https://github.com/automatis-tools/agents-can-communicate): questions, reviews and handoffs between Claude Code, Codex, Antigravity CLI, Grok, Kimi Code and Pi. Its experimental live delivery reaches a busy Claude Code session between two tool calls.
- [agent-msg](https://github.com/nsssayom/agent-msg): Claude Code, Codex and OpenCode through each one's native interface (Claude Code's peer-messaging socket, the Codex app-server), with a SQLite journal of messages and correlated replies. Live delivery is tested on macOS.
- [agent-send](https://github.com/sanvithreddyy/agent-send): Claude Code and Codex in about 250 lines of Python. A hook running with Claude Code's undocumented `asyncRewake` option wakes an idle Claude session; Codex is reached through `codex queue`, the same path Muxrift uses.
- [MCP Agent Mail](https://github.com/Dicklesworthstone/mcp_agent_mail) (and its [Rust rewrite](https://github.com/Dicklesworthstone/mcp_agent_mail_rust)): an MCP server with agent inboxes, threads and advisory file leases.
- [claude-peers](https://github.com/louislva/claude-peers-mcp): Claude Code only. Messages arrive through Claude Code channels.

If an idle Claude session has to start a turn the moment mail arrives, agmsg, agent-msg and agent-send do that today, and ACC does it in its experimental live delivery; Muxrift hands the mail over with your next prompt. Muxrift's own part is the setup around the messages: each session on its own account (swapdex), and a session that can read what a sibling session did (sessionwiki).

## License

MIT

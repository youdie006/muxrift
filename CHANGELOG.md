# Changelog

## 0.2.0 - 2026-12-22

- An idle Claude Code session in a terminal now wakes and starts a turn within
  about a second of a message arriving; before, the message waited for your next
  prompt. A busy session can get it after the command it is running. This uses
  Claude Code's documented `asyncRewake` hooks. `claude -p`, desktop app and IDE
  sessions are not woken.
- A wake spends tokens, so a session wakes at most 10 times between prompts you
  type; after that, mail waits as before. `muxrift install --no-wake --yes`
  turns waking off.
- Run `muxrift install --yes` once after upgrading: it adds three background
  handlers to Claude Code's settings.
- A new Claude Code or Codex session is told in one sentence that `muxrift`
  exists and how to send with it. Before, an agent asked to "ask the web
  session" could answer that it had no such tool. `claude -p` and SDK runs are
  not told.
- The note on every message no longer tells the receiver to leave "sending
  messages" to its user, which made Codex ask before every answer. It now says
  that answering with the reply command is fine and that messages to people are
  not.
- `muxrift install --codex-replies --yes` adds an optional Codex rule so replies
  through `muxrift send` do not need command approval each time. Uninstall or
  `install --no-codex-replies --yes` removes it if it is still unchanged.
- `muxrift wiki`, `muxrift account` and `muxrift pro` pass commands through to
  sessionwiki, swapdex and prodex, including help flags and exit status.
- `muxrift doctor` checks hooks, tools and sessions without changing files.
  `muxrift update` previews npm updates; `--yes` applies and verifies them,
  leaving tools installed another way alone.
- `muxrift send` says whether the message will wake the target.
- Fixed: on macOS a hook running with a PATH that lacks `/bin` could see every
  session as dead.
- README: a new recording made with this version. The example folders are now
  `backend` and `frontend`; `api` and `web` read as if they meant Claude's API and
  Codex on the web.
- README: a new picture of what is installed alongside, now with prodex, in
  which the message crosses the tear in the logo's X.
- README: the install section tells ChatGPT Pro subscribers about
  `--with-prodex`, which was only mentioned in a table further down.
- README: says that Windows works through WSL2, with Claude Code and Codex
  inside WSL too. The limits only named macOS and Linux.

## 0.1.1 - 2026-12-22

- Fixed: `muxrift send <project>` refused with "ambiguous project" when an older
  session of the same project had closed without a SessionEnd (Codex sessions
  never send one), although `muxrift ls` showed only one. Dead sessions no longer
  count as candidates or appear in the "live projects" hint; if every match is
  dead, `send` says the latest one is not running.
- README: a "Similar tools" section names agmsg, ACC, agent-msg, agent-send,
  MCP Agent Mail and claude-peers, and says that agmsg, agent-msg, agent-send
  and ACC (experimental live delivery) wake an idle Claude session when mail
  arrives, while Muxrift hands it over with the next prompt.
- README: rearranged so the demo and the install steps come first, with a table
  of when each kind of session gets a message, a picture of what is installed
  alongside, and the finer print folded. The demo is a new recording with
  readable text, in which the answer travels back to the asking session.
- Docs: how to let a Codex session send its answer back (docs/tower.md). Codex
  does not reply on a peer's request until its own user allows it.
- Docs: the project name is written Muxrift in prose, as in the logo. The
  command, the npm packages and file names stay lowercase (`muxrift`).

## 0.1.0 - 2026-12-21

First release. Claude Code and Codex sessions on one machine can message each
other.

- `muxrift ls` lists live Claude Code and Codex sessions with project, age, last
  activity and waiting mail.
- `muxrift send <project> "<message>"` delivers to one session. Every message
  carries its sender, the time, an id and a note that it is a peer session's
  request, not the user's instruction or approval, plus the reply command.
- Claude Code sessions get mail at their next turn boundary through documented
  hooks: when a turn ends (Stop), with the next prompt (UserPromptSubmit), or on
  resume (SessionStart). A busy session is never interrupted and a Stop hook
  never loops.
- Codex sessions get mail through `codex queue`; an idle Codex session starts a
  turn on it right away. A second message waits for the first to be picked up
  unless `--append` is given, and pickup is logged when the target's prompt
  carries the message id. If `codex queue` fails, Codex's Stop hook hands the
  message over.
- `muxrift broadcast` previews first and sends with `--yes`, to at most 40 live
  sessions and never the sender. `muxrift log` shows ids, sessions, times and
  states, never message bodies. `muxrift inbox --take` pulls mail by hand, and
  `muxrift prune` removes ended or dead sessions.
- Limits: 5 messages per target per 2 minutes, 4000 characters per rendered
  message, 100 waiting messages per target, 7 days of retention.
- `muxrift install` previews, then with `--yes` adds the hooks to Claude Code's
  `settings.json` and Codex's `hooks.json` (through symlinks, keeping other
  settings), registers sessionwiki (and prodex with `--with-prodex`) as MCP
  servers, and installs missing companion tools with npm. `muxrift uninstall`
  restores every file it changed byte for byte, or removes only muxrift's hooks
  from a file you edited since.
- Prebuilt binaries for Linux x86_64 (glibc 2.17 and later) and macOS arm64 and
  x86_64, an npm package and an install script.
- Usage guides for the tower, delivery details with a lab run, and how
  sessionwiki, swapdex, prodex and Claude Code's Remote Control fit around it.

Known limits: a closed Codex session stays listed while Codex's background
app-server runs; Codex senders are identified by `CODEX_THREAD_ID`, which Codex
sets but does not document.

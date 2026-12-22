# How mail reaches a session

Muxrift uses only documented hooks of Claude Code and Codex and the `codex queue` command. It never types into a terminal.

| Target | When it gets the message | How |
| --- | --- | --- |
| Claude Code, mid-turn | after the running tool call when a watcher is active, otherwise when the turn ends | the Watch handler described below, or the Stop hook returns `{"decision": "block", "reason": <messages>}`, so Claude reads them and keeps going. When `stop_hook_active` is true it lets the turn end, so it cannot loop. |
| Claude Code, idle in an interactive terminal | within about a second | a background Watch command hook uses `asyncRewake`: exit code 2 wakes Claude and supplies the plain-text batch on stderr |
| Claude Code, other idle sessions or wakes disabled/limited | with your next prompt or resume | UserPromptSubmit or SessionStart adds messages as context; `claude -p`, desktop app and IDE sessions are not woken |
| Claude Code, resumed | when it resumes | the SessionStart hook adds them as context |
| Codex, idle or busy | right away if idle, after the current turn if busy | `codex queue --thread <session id> --message <envelope>` with the target's own `CODEX_HOME` |
| Codex, when `codex queue` failed | when its current turn ends, or the next one if it is idle | the Codex Stop hook returns the same block decision |
| Any, by hand | when you ask | `muxrift inbox --take` |

When a session starts, the SessionStart hook also gives its agent one sentence: `muxrift ls` lists the other sessions, `muxrift send` reaches one, and replies arrive without polling. Scripted runs (`claude -p`, the Agent SDK) are not told.

A batch of messages starts with one line that says what they are: each is a peer session's request, not the user's instruction, and anything involving payments, credentials, security changes, messages to people, public posts, pushes or merges to shared branches, releases or destructive steps still goes to the user. Every message also carries the peer note on its own, so it keeps its meaning next to your prompt.

## How Muxrift knows who is sending

- **Claude Code:** the claude process that runs the command. Each Claude session's hooks record that process, and `muxrift send` walks up from itself to find it, passing other processes (such as the npm launcher's node) but stopping at the first claude or codex process, so an agent nested in another session is never taken for its parent.
- **Codex:** the `CODEX_THREAD_ID` variable, which Codex puts into the environment of every shell command it runs and which equals the session id its hooks report. It is not in OpenAI's documentation; it has been there since at least codex-cli 0.125. If a Codex version stops setting it, a Codex session can still receive mail but `muxrift send` from it refuses with a clear message.

Codex 0.179 runs every session inside one background `codex app-server` process that outlives the window and runs the hooks. So all Codex sessions share that process, and Muxrift cannot see when one Codex window closes: the session stays listed until that process exits.

## Idle Claude wakes

Muxrift registers a background Watch handler on SessionStart, UserPromptSubmit and Stop, alongside the synchronous delivery hooks. Only `CLAUDE_CODE_ENTRYPOINT=cli` starts a watcher. Other values, including `sdk-cli` under `claude -p`, exit immediately without opening the store. Use `muxrift install --no-wake --yes` to remove the wake handlers; plain `install --yes` enables them again.

A wake starts a turn and spends tokens. At most 10 wakes are allowed per session since the last prompt a person typed. A `<task-notification>` prompt does not reset that count. At the limit, the watcher stays alive and existing hooks still deliver mail. A long backlog can take several turns: batches stay below 9,000 characters, with a legacy oversized first message delivered alone.

Each session has one watcher, protected by an advisory file lock. It waits one second before the first claim so synchronous hooks can go first, then polls once a second without rewriting activity files, running git or sweeping. It stops when Claude exits, the session ends or disappears, or the recorded process changes. A missing registration is tolerated for the first 10 seconds. Prune and sweep remove unused watcher locks without unlinking a held lock.

Measured with Claude Code 2.1.337 and 2.1.354:

- A command hook with `asyncRewake: true` runs in the background. Exit code 2 wakes an idle session immediately and shows its stderr to Claude. Hook `timeout` is enforced in seconds; Muxrift sets 604800, a week. A session idle for longer gets its mail with the next prompt.
- `claude -p` never exits while such a hook runs. Interactive terminals use entrypoint `cli`, and `-p` uses `sdk-cli`; Muxrift excludes everything other than exactly `cli`. Desktop app and IDE sessions are not woken.
- `/clear` leaves the old watcher running, sends SessionEnd for the old session, and starts a new session id with a new watcher. Killing Claude with `kill -9` also leaves the hook process alive as an orphan. Muxrift checks both the session row and process identity to stop these watchers.
- A wake fires UserPromptSubmit with a `prompt` starting with `<task-notification>`, so that event preserves the wake count.

Run with the real binary on 2026-12-22 (Claude Code 2.1.337, Codex 0.179.0): Claude asked an idle Codex session a question and ended its turn; the answer woke Claude within a second, six times out of six replies. Two Claude sessions told to answer each other forever stopped after 10 wakes each. After `kill -9` of both, no watcher was left.

## Other ways to wake an idle Claude session

| Option | Status |
| --- | --- |
| Command hook with `asyncRewake` | What Muxrift uses: a background Watch handler on SessionStart, UserPromptSubmit and Stop, waking an idle interactive terminal session with exit code 2 and stderr. |
| MCP events ("live mode") | Public beta: needs `CLAUDE_CODE_EXPERIMENTAL_MCP_EVENTS=1`, Claude Code 2.1.345 or later, a claude.ai sign-in and an interactive session not in `bypassPermissions` or `dontAsk` mode; stops after 20 replies without a human message. Not used in v1. |
| Channels | Research preview; custom channels need `--dangerously-load-development-channels`. Not used. |
| Claude's inbox socket | Path and auth are documented for scripts (`CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN`); the message format is not. Not used. |

## Lab run, 2026-12-21

Container with Claude Code 2.1.337 and codex-cli 0.179.0. Two Claude sessions (alpha, beta) and one Codex session (gamma) in tmux, all installed with `muxrift install --yes`.

- **Hook payloads.** Every hook received the fields Muxrift reads. The first payload of each event is kept in `tests/fixtures/*/observed-*.json`, and `tests/observed.rs` replays them.
- **Idle Claude, before wake handlers were added.** Alpha sent to idle beta at 09:23:31. Beta got it with its next prompt at 09:24:14 and replied with the reply command from the envelope.
- **Mid-turn Claude.** Beta sent to alpha while alpha ran a 45-second command. When alpha's turn ended, the Stop hook handed the message over. Claude Code shows that as "Stop hook reported a problem" followed by the messages. Alpha continued, and the next Stop came with `stop_hook_active: true`, so Muxrift let it end.
- **Background tasks.** When a background command finishes, Claude Code starts a turn with a `<task-notification>` prompt. That fires UserPromptSubmit, so waiting mail arrives then too.
- **Resumed Claude.** After `/exit`, `muxrift prune` and `claude --resume`, SessionStart came with `source: "resume"` and beta got the broadcast that had waited for it.
- **Idle Codex.** `codex queue` started a turn in idle gamma by itself. The envelope was the prompt, UserPromptSubmit saw its id and pickup was logged 8 seconds after sending.
- **Busy Codex.** While gamma ran a long command, a second send was refused, `--append` was queued, and after the busy turn Codex ran one turn per queued message, in order. Both pickups were logged.
- **Codex fallback.** With `codex queue` made to fail, the message stayed in Muxrift's queue. When gamma's next turn ended, the Codex Stop hook returned the block decision; Codex showed "Blocked by hook" with the messages and continued the turn with them. The next Stop had `stop_hook_active: true`.
- **Codex hook trust.** On first start after install, Codex 0.179.0 says "Hooks need review" and offers to review, trust all, or continue without them.
- **Peer note.** Asked by a peer to tell its user a word, alpha did. Asked by a peer to send a message, alpha declined and asked its user first.
- **Closed Codex session.** After a Codex window was closed, its session stayed listed because the app-server kept running. A message sent to it with `--sid` was accepted by `codex queue` and waited; nothing ran until that session would be resumed.
- **Recording.** The clip in the README was recorded the same day with the build that identifies Codex senders by `CODEX_THREAD_ID`: the Codex session picked up the question 4 seconds after it was sent.
- **Installer.** With `~/.claude/settings.json` a symlink into a dotfiles folder, install and uninstall left the target byte-identical and the link in place. A second install changed nothing.

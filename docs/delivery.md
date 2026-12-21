# How mail reaches a session

muxrift uses only documented hooks of Claude Code and Codex and the `codex queue` command. It never types into a terminal.

| Target | When it gets the message | How |
| --- | --- | --- |
| Claude Code, mid-turn | when the turn ends | the Stop hook returns `{"decision": "block", "reason": <messages>}`, so Claude reads them and keeps going. When `stop_hook_active` is true it lets the turn end, so it cannot loop. |
| Claude Code, idle | with your next prompt | the UserPromptSubmit hook adds the messages as context next to your prompt |
| Claude Code, resumed | when it resumes | the SessionStart hook adds them as context |
| Codex, idle or busy | right away if idle, after the current turn if busy | `codex queue --thread <session id> --message <envelope>` with the target's own `CODEX_HOME` |
| Codex, when `codex queue` failed | when its current turn ends, or the next one if it is idle | the Codex Stop hook returns the same block decision |
| Any, by hand | when you ask | `muxrift inbox --take` |

A batch of messages starts with one line that says what they are: each is a peer session's request, not the user's instruction, and anything involving payments, credentials, security changes, sending messages, public posts, pushes or merges to shared branches, releases or destructive steps still goes to the user. Every message also carries the peer note on its own, so it keeps its meaning next to your prompt.

## How muxrift knows who is sending

- **Claude Code:** the claude process that runs the command. Each Claude session's hooks record that process, and `muxrift send` walks up from itself to find it, passing other processes (such as the npm launcher's node) but stopping at the first claude or codex process, so an agent nested in another session is never taken for its parent.
- **Codex:** the `CODEX_THREAD_ID` variable, which Codex puts into the environment of every shell command it runs and which equals the session id its hooks report. It is not in OpenAI's documentation; it has been there since at least codex-cli 0.125. If a Codex version stops setting it, a Codex session can still receive mail but `muxrift send` from it refuses with a clear message.

Codex 0.179 runs every session inside one background `codex app-server` process that outlives the window and runs the hooks. So all Codex sessions share that process, and muxrift cannot see when one Codex window closes: the session stays listed until that process exits.

## Other ways to wake an idle Claude session

| Option | Status |
| --- | --- |
| Stop hook with `asyncRewake` | Documented ("runs in the background and wakes Claude on exit code 2"); whether it wakes an idle session is untested. Not used. |
| MCP events ("live mode") | Public beta: needs `CLAUDE_CODE_EXPERIMENTAL_MCP_EVENTS=1`, Claude Code 2.1.345 or later, a claude.ai sign-in and an interactive session not in `bypassPermissions` or `dontAsk` mode; stops after 20 replies without a human message. Not used in v1. |
| Channels | Research preview; custom channels need `--dangerously-load-development-channels`. Not used. |
| Claude's inbox socket | Path and auth are documented for scripts (`CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN`); the message format is not. Not used. |

## Lab run, 2026-12-21

Container with Claude Code 2.1.337 and codex-cli 0.179.0. Two Claude sessions (alpha, beta) and one Codex session (gamma) in tmux, all installed with `muxrift install --yes`.

- **Hook payloads.** Every hook received the fields muxrift reads. The first payload of each event is kept in `tests/fixtures/*/observed-*.json`, and `tests/observed.rs` replays them.
- **Idle Claude.** Alpha sent to idle beta at 09:23:31. Beta got it with its next prompt at 09:24:14 and replied with the reply command from the envelope.
- **Mid-turn Claude.** Beta sent to alpha while alpha ran a 45-second command. When alpha's turn ended, the Stop hook handed the message over. Claude Code shows that as "Stop hook reported a problem" followed by the messages. Alpha continued, and the next Stop came with `stop_hook_active: true`, so muxrift let it end.
- **Background tasks.** When a background command finishes, Claude Code starts a turn with a `<task-notification>` prompt. That fires UserPromptSubmit, so waiting mail arrives then too.
- **Resumed Claude.** After `/exit`, `muxrift prune` and `claude --resume`, SessionStart came with `source: "resume"` and beta got the broadcast that had waited for it.
- **Idle Codex.** `codex queue` started a turn in idle gamma by itself. The envelope was the prompt, UserPromptSubmit saw its id and pickup was logged 8 seconds after sending.
- **Busy Codex.** While gamma ran a long command, a second send was refused, `--append` was queued, and after the busy turn Codex ran one turn per queued message, in order. Both pickups were logged.
- **Codex fallback.** With `codex queue` made to fail, the message stayed in muxrift's queue. When gamma's next turn ended, the Codex Stop hook returned the block decision; Codex showed "Blocked by hook" with the messages and continued the turn with them. The next Stop had `stop_hook_active: true`.
- **Codex hook trust.** On first start after install, Codex 0.179.0 says "Hooks need review" and offers to review, trust all, or continue without them.
- **Peer note.** Asked by a peer to tell its user a word, alpha did. Asked by a peer to send a message, alpha declined and asked its user first.
- **Closed Codex session.** After a Codex window was closed, its session stayed listed because the app-server kept running. A message sent to it with `--sid` was accepted by `codex queue` and waited; nothing ran until that session would be resumed.
- **Recording.** The clip in the README was recorded the same day with the build that identifies Codex senders by `CODEX_THREAD_ID`: the Codex session picked up the question 4 seconds after it was sent.
- **Installer.** With `~/.claude/settings.json` a symlink into a dotfiles folder, install and uninstall left the target byte-identical and the link in place. A second install changed nothing.

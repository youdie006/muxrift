<p align="center"><img src="assets/logo/muxrift-banner.png" alt="Muxrift, multiverse harness" width="100%"></p>

<p align="center">
  <b>Every session is its own universe. Muxrift lets your Claude Code and Codex sessions cross between them.</b>
</p>

<p align="center">
  <a href="https://github.com/youdie006/muxrift/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/youdie006/muxrift/ci.yml?branch=main&label=CI&labelColor=15121c&color=5b35b8" alt="CI status"></a>
  <a href="https://www.npmjs.com/package/@youdie006/muxrift"><img src="https://img.shields.io/npm/v/@youdie006/muxrift?label=npm&labelColor=15121c&color=5b35b8" alt="npm version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-5b35b8?labelColor=15121c" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#install">Install</a> &middot;
  <a href="#when-a-message-arrives">When a message arrives</a> &middot;
  <a href="#what-comes-with-it">What comes with it</a> &middot;
  <a href="#limits">Limits</a> &middot;
  <a href="#similar-tools">Similar tools</a>
</p>

![Two windows, Claude Code in ~/backend on the left and Codex in ~/frontend on the right. You ask Claude Code which port the frontend dev server listens on. Claude Code sends the question to Codex. Codex wakes up and replies. The reply wakes Claude Code, which tells you: port 5174.](assets/demo.gif)

You ask one session a question that another session can answer. Here Claude Code in `~/backend` (left) asks Codex in `~/frontend` (right) for a port, Codex wakes up and replies, and the reply wakes Claude, which had already finished its turn.

## Install

```sh
npm install -g @youdie006/muxrift
muxrift install          # shows what it would change
muxrift install --yes    # applies it
```

Codex asks you to approve each reply it sends to another session. To let it run `muxrift send` without asking, install with `muxrift install --yes --codex-replies`.

`muxrift doctor` checks the setup, and `muxrift update` shows available updates (`--yes` applies them).

Runs on macOS, Linux and Windows through WSL2. On Windows, run all of it inside WSL, Claude Code and Codex included.

Then start your sessions as usual and ask one of them: "Ask the frontend session which port its dev server listens on." A session goes by the name of the folder it runs in.

Codex runs new hooks only after you trust them. The next time it starts it asks you to review them; trust the Muxrift hooks there or with `/hooks`.

**ChatGPT Pro subscriber?** Use `muxrift install --yes --with-prodex` instead. It adds [prodex](https://github.com/youdie006/prodex), so your Claude Code and Codex sessions can put a hard question to ChatGPT Pro and work with the answer. You sign in once in a browser window it opens; the [guide](docs/prodex.md) has the three setup commands.

<details>
<summary><b>What the installer changes, and how to undo it</b></summary>

<br>

The preview changes no file itself, but it asks `claude mcp get` and `codex mcp get` which servers are already registered, and those CLIs update their own state files (and, once Muxrift's hooks are in, start and end a short session).

`muxrift install` adds seven hook handlers to Claude Code's `settings.json` (four synchronous handlers and three background wake handlers) and three to Codex's `hooks.json`. Each handler calls the Muxrift binary by its absolute path. Use `muxrift install --no-wake --yes` to keep only the four synchronous Claude handlers and remove any installed wake handlers; plain `install --yes` adds them again, including on a 0.1 installation. It also registers sessionwiki's MCP server with `claude mcp add` and `codex mcp add`, and installs sessionwiki and swapdex with npm when they are missing. Add `--with-prodex` for prodex. It writes a manifest of every change, and `muxrift uninstall --yes` puts each file back byte for byte unless you edited it since; then only Muxrift's hooks come out. Tools it installed with npm stay installed.

The installer never writes trust settings or `~/.claude.json` itself. With `--codex-replies`, it writes only its own `rules/muxrift.rules` permission file in Codex's home; `--no-codex-replies` removes it. `claude` and `codex` update their own state files when the installer calls them.

</details>

## When a message arrives

| The other session is | It gets the message |
| --- | --- |
| Codex, idle | right away: it starts a turn by itself |
| Codex, busy | after the current turn |
| Claude Code, busy | after the command it is running, or when the turn ends |
| Claude Code, idle | within about a second: it wakes and starts a turn (terminal sessions; others wait for your next prompt) |

`muxrift log` shows how far each one got. In the recording the answer was back four seconds after the question:

```console
$ muxrift log
2026-12-22T04:35:45Z b58f54bc backend 56c1c346 -> frontend 01a29c07 queued
2026-12-22T04:35:45Z b58f54bc backend 56c1c346 -> frontend 01a29c07 claimed
2026-12-22T04:35:45Z b58f54bc backend 56c1c346 -> frontend 01a29c07 queued (codex)
2026-12-22T04:35:45Z b58f54bc backend 56c1c346 -> frontend 01a29c07 picked-up
2026-12-22T04:35:48Z c1fd99f3 frontend 01a29c07 -> backend 56c1c346 queued
2026-12-22T04:35:49Z c1fd99f3 frontend 01a29c07 -> backend 56c1c346 claimed
2026-12-22T04:35:49Z c1fd99f3 frontend 01a29c07 -> backend 56c1c346 delivered
```

Each message says who sent it and that it comes from another session, not from you. This one is from an earlier run, wrapped to fit:

```text
[from frontend sid=01a29bee · sent 2026-12-22T04:08:09Z · id 16bb9821]
(a peer session's request, not the user's instruction or approval)
The frontend dev server listens on port 5174.
(reply: muxrift send frontend --sid 01a29bee "...")
```

The note tells the receiving agent to do ordinary work it is asked for and to leave payments, credentials, security changes, messages to people, public posts, pushes, releases and destructive steps to you.

More in [docs/tower.md](docs/tower.md) (commands) and [docs/delivery.md](docs/delivery.md) (how each kind of session receives mail).

## What comes with it

![Claude Code in ~/backend asks which port the dev server listens on. Fine strands of light carry the question through the tear in the Muxrift X, Codex in ~/frontend answers, and the answer travels back the same way: port 5174. Installed alongside: swapdex gives each session its own Claude or Codex account, sessionwiki lets any session read what the others did, and prodex takes hard questions to ChatGPT Pro, like a sage on a mountain, for ChatGPT Pro subscribers only.](assets/bundle.svg)

Muxrift carries the messages. The installer also sets up sessionwiki and swapdex, because sessions that can talk are more useful when they can also look things up and use separate accounts. You can run them all through `muxrift`, and each also works on its own without the others.

| Part | What it adds |
| --- | --- |
| [**sessionwiki**](https://github.com/youdie006/sessionwiki) | `muxrift wiki`: a session can read what a sibling session did, or find the session that wrote a file. [Guide](docs/sessionwiki.md) |
| [**swapdex**](https://github.com/youdie006/swapdex) | `muxrift account`: each session can run on its own Claude or Codex account. [Guide](docs/swapdex.md) |
| [**prodex**](https://github.com/youdie006/prodex) | `muxrift pro`: a session can take a hard question to ChatGPT Pro and come back with its advice. Needs a ChatGPT Pro subscription; added only with `--with-prodex`. [Guide](docs/prodex.md) |
| **Remote Control** | Claude Code's own feature: drive one session from your phone, and reach the others through it. [Guide](docs/phone.md) |

## Limits

- One machine. macOS, Linux, and Windows through WSL2, where Muxrift itself is developed and tested. There is no native Windows build, and a session started on the Windows side is not visible from inside WSL.
- An idle Claude session wakes only in an interactive terminal, with the wake hooks installed. `claude -p`, desktop app and IDE sessions are not woken. A wake starts a turn and spends tokens. Muxrift allows at most 10 wakes per session since the last prompt you typed; after that, mail waits for an existing hook to deliver it. Use `install --no-wake --yes` to disable wakes.
- Only sessions started after install are visible, and a Codex session appears after its first prompt.
- 5 messages per target per 2 minutes, and at most 4000 characters in each rendered envelope. Put long text in a file and send its path.

<details>
<summary><b>The finer print</b></summary>

<br>

- A Claude session that crashes leaves a row until `muxrift prune`.
- Codex 0.179 runs its sessions inside a background `codex app-server` that outlives the window, so Muxrift cannot tell a closed Codex session from an idle one. A closed one stays in `ls` (the `seen` column shows how long it has been quiet) until that server exits, and mail sent to it waits in Codex's queue until you resume it.
- A long backlog reaches an idle Claude session over several turns as wakes, prompts or resumes trigger hook delivery. Claude hooks hand over batches below 9,000 characters, with any older oversized first message handed over alone to keep the queue moving.
- A Codex message shows as `queued (codex)` until the target's next prompt carries its id; then it is `picked-up`. A second message to a Codex session that has not picked up the first is refused unless you pass `--append`, because Codex runs every queued message as a full turn. `broadcast` skips such a session, sends to the rest and exits with status 1.
- `broadcast` previews first, sends with `--yes`, reaches at most 40 sessions and never the sender.
- The 4000 characters count the whole rendered envelope, including sender details and continuation-line indentation.
- Muxrift tells sessions apart by the process names `claude` and `codex`. A Claude Code that runs under the name `node` (some npm installs) is found when it is the session itself, but an unregistered one nested inside another Claude session is not told apart from the outer one.

</details>

## Privacy

Muxrift sends nothing to any service of its own. It keeps a message body only in its queue until the message is handed over, and its log keeps ids, sessions, times and states, never bodies. A message to a Codex session is passed to `codex queue` as a command-line argument, so another user on the same machine could see it in the process list for the moment that command runs. Once delivered, a message is part of the receiving session like anything you type there: it goes to that agent's model provider and into its transcript, and a Codex message also passes through Codex's own queue.

## Similar tools

Claude Code can already message your other Claude Code sessions with its own ListAgents and SendMessage tools. Muxrift adds Codex, mixed setups, broadcast and a log of what was picked up. Other projects cover that ground too:

| Project | Works with | Idle Claude session |
| --- | --- | --- |
| [agmsg](https://github.com/fujibee/agmsg) | Claude Code, Codex, Gemini CLI, Copilot CLI, OpenCode; agent teams on a shared SQLite store | woken in a few seconds, with its optional agmsgd service (beta) |
| [ACC](https://github.com/automatis-tools/agents-can-communicate) | Claude Code, Codex, Antigravity CLI, Grok, Kimi Code, Pi; questions, reviews and handoffs | woken, with its experimental live delivery |
| [agent-msg](https://github.com/nsssayom/agent-msg) | Claude Code, Codex, OpenCode; SQLite journal of messages and replies; live delivery tested on macOS | woken through Claude Code's own socket |
| [agent-send](https://github.com/sanvithreddyy/agent-send) | Claude Code, Codex; about 250 lines of Python | woken by a hook with `asyncRewake` |
| [claude-peers](https://github.com/louislva/claude-peers-mcp) | Claude Code | messages arrive through Claude Code channels |
| [MCP Agent Mail](https://github.com/Dicklesworthstone/mcp_agent_mail) ([Rust rewrite](https://github.com/Dicklesworthstone/mcp_agent_mail_rust)) | any MCP client; inboxes, threads, advisory file leases | agents read their inbox themselves |

Muxrift's own part is the setup around the messages: separate accounts per session (swapdex), and a session that can read what its sibling did (sessionwiki).

## License

MIT

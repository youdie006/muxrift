# The tower: ls, send, broadcast, log

Run these from inside a Claude Code or Codex session, usually by asking the agent to run them. Muxrift works out which session is sending (in Claude Code from the claude process the command runs under, in Codex from the `CODEX_THREAD_ID` variable Codex sets for every command; a claude or codex process nested in another session stops the search, so an unregistered nested agent is refused rather than sending as its parent), so `send`, `broadcast` and `inbox` refuse to run in a plain terminal outside a session. `ls`, `log` and `prune` work anywhere.

## See who is around

```console
$ muxrift ls
project tool sid age seen pending
api claude fb9be4a1 1m 1m 0
web codex 01a29831 59s 56s 0
```

`project` is the git top-level folder name of the session's working directory (or the folder name outside git). `age` is how long ago the session started, `seen` how long ago one of its hooks last ran, and `pending` counts mail that has not reached it yet. A Codex session that was closed keeps showing (see [delivery.md](delivery.md)); its `seen` keeps growing.

## Send to one session

```console
$ muxrift send beta "lab check: please reply with the word received"
queued for beta sid=7b87cf9d (claude) id 3b14d1b9; it arrives at the target's next turn boundary
```

When a project has more than one live session, Muxrift refuses and lists each one with how long ago it was seen; pick one with `--sid` and a prefix of its id. Each delivered message ends with the reply command, so the receiving agent can answer without looking anything up:

```text
(reply: muxrift send alpha --sid f5cda40f "...")
```

With an active watcher, the send confirmation says "it wakes the session if idle". Idle Claude sessions in interactive terminals wake within about a second. Each wake starts a turn and spends tokens; at most 10 wakes are allowed per session since the last prompt you typed. Task notifications do not reset that limit. Without an active watcher, or at the limit, the confirmation keeps the "next turn boundary" wording shown above and existing hooks deliver mail.

`claude -p`, desktop app and IDE sessions are not woken. `muxrift install --no-wake --yes` disables wake handlers; plain `install --yes` enables them. A backlog can take several turns to deliver. See [delivery.md](delivery.md) for hook and lifecycle details.

## Codex sessions

Sending to a Codex session hands the message to Codex's own queue (`codex queue`). An idle Codex session starts a turn on it right away. A busy one runs it after the current turn.

A second message to the same Codex session is refused until the first is picked up, because Codex runs every queued message as a full turn and they add up:

```console
$ muxrift send gamma "queue check one: reply with the word one"
queued in codex for gamma sid=01a297e8 id 44962995; picked up when the target reads it
$ muxrift send gamma "queue check two: reply with the word two"
muxrift: target 01a297e8 has queued mail 44962995 awaiting pickup; use --append to queue another
$ muxrift send gamma --append "queue check three: reply with the word three"
queued in codex for gamma sid=01a297e8 id 1743d8fa; picked up when the target reads it
```

If `codex queue` fails, the message stays with Muxrift and Codex's Stop hook hands it over when that session's current turn ends (or its next turn, if it is idle).

### Getting an answer back from Codex

Codex reads the note that a message is a peer's request, not its user's approval. Asked by a peer to reply, Codex 0.179.0 answered in its own window and wrote "I haven't sent a cross-session message because user authorization is required." Tell that session once that it may reply, for example:

```text
If the api session messages you later, you may answer it with the reply command in its message.
```

After that it replied by itself, 3 to 6 seconds after the question. The first time it runs `muxrift`, Codex may also ask you to approve the command; "Yes, and don't ask again for commands that start with `muxrift`" covers later replies.

## Send to everyone

```console
$ muxrift broadcast "broadcast check: reply with the word bcast"
preview: would send to 2 sessions
gamma codex 01a297e8
beta claude 7b87cf9d
run again with --yes to send
$ muxrift broadcast --yes "broadcast check: reply with the word bcast"
queued in codex for gamma sid=01a297e8 id 3b62f60e; picked up when the target reads it
queued for beta sid=7b87cf9d (claude) id 61619918; it arrives at the target's next turn boundary
```

The sender is never a recipient. Past 40 live sessions, the 40 newest get it and the output says how many were left out. A Codex session that has not picked up its last message is skipped (broadcast never appends); the others still get it, and the command exits with status 1.

## Read the log

```console
$ muxrift log --last 4
2026-12-21T09:30:35Z 44962995 alpha f5cda40f -> gamma 01a297e8 queued (codex)
2026-12-21T09:30:35Z 1743d8fa alpha f5cda40f -> gamma 01a297e8 queued (codex)
2026-12-21T09:34:23Z 44962995 alpha f5cda40f -> gamma 01a297e8 picked-up
2026-12-21T09:34:26Z 1743d8fa alpha f5cda40f -> gamma 01a297e8 picked-up
```

For a Claude target, `delivered` means the message went into the session's context. For a Codex target, `queued (codex)` means Codex has it and `picked-up` means the session's prompt carried it. After `muxrift prune` removes a session, its rows show `?` for the name and `handed over` in place of a delivery state.

## Housekeeping

- `muxrift inbox` says how much mail waits for the current session, and `muxrift inbox --take` prints it and marks it delivered. Use it when a hook did not run.
- `muxrift prune` removes sessions that ended or whose process is gone. Mail waiting for them stays until it expires (7 days), so a session resumed later still gets it.
- Limits: 5 messages per target per 2 minutes, at most 100 waiting messages per target (the oldest is dropped and logged).

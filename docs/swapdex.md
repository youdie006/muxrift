# swapdex: one account per session

`muxrift account [ARGS]...` runs the same commands as `swapdex [ARGS]...`.

With several sessions running at once, one account's usage limit becomes the bottleneck. swapdex keeps each Claude Code and Codex login in its own slot and lets a session run on whichever account you pick.

## Sign in once per account

```sh
swapdex run work --tool claude -- auth login
swapdex run personal --tool claude -- auth login
swapdex run work --tool codex -- login --device-auth
```

## Give a session its own account

Start the session directly in that account's slot:

```sh
swapdex run personal --tool claude
swapdex run work --tool codex
```

Two things to know about a session started this way:

- It stays on that account. It does not move to another account when this one runs out, so pick one with room left (`swapdex quota` shows what each Claude account has left).
- Every account needs its own quota. Spreading sessions over accounts adds capacity only if each account has some.

## Or switch the account under running sessions

The other mode routes plain `claude` and `codex` through a local proxy, so a running session can change accounts without restarting:

```sh
swapdex shim                          # once; then activate the printed PATH change
swapdex use work --tool claude        # account for new launches
swapdex serve personal --tool claude  # account for the next request of managed sessions
```

`swapdex slash` adds a `/swap` command inside Claude Code and Codex for the same switch.

## Muxrift and swapdex

MCP servers live in each account slot's own config, so when the Muxrift installer has just registered sessionwiki with Claude Code and swapdex is installed, it runs `swapdex sync-mcp` to copy the server into every slot. Hooks go into `settings.json`, which the slots share through a symlink in the usual setup; the installer writes through the link instead of replacing it.

The installer never runs `swapdex shim`, `swapdex service` or `swapdex setup`: those change how `claude` and `codex` start, and that is your call. See the [swapdex README](https://github.com/youdie006/swapdex).

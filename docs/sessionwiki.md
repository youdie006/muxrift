# sessionwiki: read what another session did

`muxrift wiki [ARGS]...` runs the same commands as `sessionwiki [ARGS]...`.

Muxrift moves messages. sessionwiki answers the question that usually comes before one: what did the other session already do? It indexes the transcripts Claude Code, Codex and other agents leave on disk, and serves them to any session over MCP.

`muxrift install` registers it in both tools:

```sh
claude mcp add -s user sessionwiki -- sessionwiki mcp
codex mcp add sessionwiki -- sessionwiki mcp
```

## Find the session that wrote a file

An agent asks `trace_file` for a path, gets the sessions that edited it, newest first, then reads the request behind the edit with `session_window`. From a shell it is the same idea (example output from the sessionwiki README):

```console
$ sessionwiki trace src/middleware/mod.rs
2 session(s) touched "src/middleware/mod.rs", newest first:
35a59790  claude-code  2026-06-09  Fix CORS preflight failing on /auth routes
4fd0ce37  claude-code  2026-06-08  Add retry with backoff to the payment webhook handler
```

Then ask that session directly with `muxrift send` if it is still running, or resume it.

## Pick up a sibling's work

`recent_sessions` lists who has been working nearby, `related_sessions` finds the ones about the same thing, and `session_window` pulls a bounded slice of one session's recent turns. While writing these docs, the session looked up the exact `docker run` command an earlier lab session had used, instead of my retyping it:

```text
search_sessions("rig-lab ANTHROPIC_BASE_URL")
```

## From the shell

```sh
sessionwiki search "jwt retry"    # full-text search across every tool
sessionwiki show 3f9c             # read one conversation
sessionwiki digest --since 7d     # what each project did this week
```

It reads the agents' transcripts read-only and keeps its index on your machine. See the [sessionwiki README](https://github.com/youdie006/sessionwiki) for install options and the full command list.

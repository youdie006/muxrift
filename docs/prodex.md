# prodex: a second read from ChatGPT Pro

`muxrift pro [ARGS]...` runs the same commands as `prodex [ARGS]...`.

Some answers change what you do next: a name you will live with, a design you cannot cheaply undo, a bug two fixes did not clear. For those I have the session ask ChatGPT Pro before acting. prodex drives the ChatGPT web app in a browser you are signed in to and exposes it as an MCP tool, `pro_consult`, that Claude Code and Codex call like any other tool. It needs a ChatGPT Pro subscription, so the installer adds it only when asked:

```sh
muxrift install --with-prodex --yes
```

That registers `prodex mcp` with `claude mcp add` and `codex mcp add`.

## How it gets used

The session writes the question with the context Pro needs (the options, what was already ruled out, what would make each wrong) and calls `pro_consult`. Choosing this repo's name went that way: the session sent Pro the shortlist, and Pro's pick, Muxrift with "multiverse harness" as the subtitle, became the name.

Long Pro answers can outlast the tool call. When that happens the error carries a thread and request id, and `pro_recover` fetches the finished answer without sending the question again.

Pro's answer is one more opinion, not the decision. In one of those consults Pro stated something about another project that was not true; the session checked it before using it.

## Set it up

```sh
prodex pro browser login         # once: opens a dedicated Chrome and waits for your ChatGPT login
prodex setup --effort Pro        # defaults for this repo (written under .bridge/ in the current folder)
prodex doctor                    # bridge, MCP and browser health
```

See the [prodex README](https://github.com/youdie006/prodex) for model and effort choices, running without a window, and the receipts it keeps.

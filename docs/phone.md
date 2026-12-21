# Phone: drive the sessions from the Claude app

Claude Code's own Remote Control connects a session running on your machine to claude.ai/code and the Claude app on iOS and Android. Claude keeps running locally; the phone is another window onto the same conversation.

Put one session on Remote Control and it becomes your console for the rest: from the phone, ask it to run `muxrift ls` to see who is working, `muxrift send` to give one session a task, or `muxrift broadcast` to tell all of them something. Replies land in each session, and `muxrift log` shows what was picked up.

## Turn it on

In a running session:

```text
/remote-control
```

Or start a session with it on:

```sh
claude --remote-control "tower"
```

The session URL and a QR code are in the status panel: run `/remote-control` again to see them. Open the session from the session list at claude.ai/code or in the Claude app.

## What it needs

- A Pro, Max, Ultra, Team or Enterprise plan, signed in through claude.ai with `/login`. API keys are not supported. On Team and Enterprise an Owner has to turn Remote Control on first.
- The session keeps running on your machine; closing that terminal ends it.
- The first time, Claude Code asks you to confirm Remote Control.

The [Remote Control docs](https://code.claude.com/docs/en/remote-control) cover the rest, including what happens when the machine sleeps.

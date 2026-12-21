# Changelog

## Unreleased

- Logo: wordmark with a tear through the X, light and dark, with banner, mark and
  social preview in assets/logo (Cinzel and Montserrat outlines, SIL OFL 1.1).

- Stop sender lookup at an unregistered Claude or Codex ancestor so nested agents
  use their own registered thread or are refused, while npm's Node wrapper still
  permits finding the enclosing registered Claude session. An unregistered claude
  inside a Codex session no longer borrows that session's CODEX_THREAD_ID.
- Name config backups by the resolved target path's SHA-256 and protect backups
  still referenced by the manifest, preserving originals across partial uninstall
  and reinstall cycles.
- Refuse send and broadcast when the rendered envelope exceeds 4,000 characters,
  counting the real sender and continuation indentation, with file-path guidance.
  Normalize CRLF, CR, NEL, Unicode line and paragraph separators, vertical tab and
  form feed to LF before indenting. Keep Claude hook batches below 9,000 rendered
  characters in queue order; hand over an oversized first message alone so older
  mail cannot block the queue. Confirm only printed mail and release the rest.
  Explain the limit in send help and README, and that a long backlog reaches an
  idle Claude session over several turns triggered by prompts or resumes.
- Include the peer authority header in each Codex queue message while preserving
  envelope ID pickup.
- Indent every message body continuation line and accept Codex pickup IDs only
  from envelope headers at the start of a line, preventing forged body envelopes.
- Keep only generic plain patterns in the public leak list, removing identifying
  hashes. Add case-insensitive substring matching with extra patterns from an
  environment-selected file and an ignored local file. Exclude pattern files
  themselves, and resolve generated-directory exclusions relative to the scanned root
  so a checkout below a directory named target is still checked. Preserve scanner
  exit codes, binary-file exclusions and public canary verification.
- Skip the store sweep during Claude SessionEnd's short hook budget while still
  marking the session ended.

- The README opens with a recording of a real exchange (a Claude Code session
  asks an idle Codex session a question; Codex answers on its own and the log
  shows the pickup). README and docs now explain how the sender is identified
  and that a closed Codex session stays listed while Codex's app-server runs.

- Refresh existing hook activity under the session lock without reviving ended
  sessions or recreating pruned registrations. Treat activity writes as best effort
  so failures report one diagnostic and queued mail still reaches the agent.
  Treat zombie and dead process states as no longer live on Linux and macOS.
- Identify Codex senders by `CODEX_THREAD_ID` so threads sharing an app-server
  process can message each other and broadcasts skip only the sending thread.
  Treat whitespace-only thread ids as unset.
  Keep Claude process matching limited to Claude registrations and explain when
  a Codex thread has not registered at its first prompt after installation.
- Refresh session `last_seen` atomically on every Claude and Codex hook, including
  session end. Show activity age in `muxrift ls`, sort rows by project and activity,
  and list ambiguous candidates with their tool and activity age, newest first.
  Older registrations fall back to their session start time.
- Report a single installation failure as "1 problem" while retaining plural
  wording for multiple failures.

- Validate tagged release notes before starting any builds, explain how to fix
  missing versioned changelog sections, and reuse those notes in the release.
  Document the release sequence and smoke-test the macOS arm64 binary.
- Keep unrelated programs and development symlinks at the installer destination
  unless `MUXRIFT_FORCE=1` is set; continue upgrading existing muxrift binaries.
  Recommend installing from Git until the crate is published.
- Keep `npm/package.json` untouched during publisher dry runs by packing a staged
  wrapper. Check workflow asset names and targets against both download clients.

- Add a release pipeline for Linux x64 (glibc 2.17) and macOS arm64/x64, with
  checksummed archives, changelog release notes and build-only PR/manual runs.
  Add the npm wrapper and manual publisher, plus a verified binary installer
  supporting the latest or a specified release without requiring Rust.

- README and usage guides: the tower (`docs/tower.md`), how mail reaches each
  kind of session with the 2026-12-21 lab results (`docs/delivery.md`), and how
  sessionwiki, swapdex, prodex and Claude Code's Remote Control fit next to it.

- `muxrift ls` counts only sessions that crashed (not ended, process gone) in its
  prune hint. Sessions that ended normally, including the short ones `claude mcp`
  starts during install, no longer show up as stale.
- The install message about Codex hook trust was wrong: Codex 0.179.0 asks you to
  review new hooks when it starts. It now says so (or use /hooks).
- Hook payloads recorded from Claude Code 2.1.337 and codex-cli 0.179.0 are kept
  as test fixtures, and a test checks that each one parses and that both Stop
  hooks hand over waiting mail.

- Preserve user edits across hook-writing re-installs with a persisted edited
  marker; retain the first backup and only advance hashes for unchanged files.
- Replace and deduplicate muxrift hooks in place after binary path changes,
  including quoted paths; remove recognized handlers during edited-file cleanup.
- Save uninstall progress after each file and MCP registration, tolerate missing
  backups after partial restores, and continue cleanup with warnings when a CLI
  or MCP removal fails. Report unresolved operations with exit status 1.
- Apply hook files before npm installs, MCP registration and swapdex sync. Keep
  successful work when a step fails, skip its dependents, and report each problem
  with recovery instructions and a final count. Retry pending swapdex syncs.
- Skip hooks and MCP registration for agent CLIs absent from PATH, update command
  help to describe current behavior, and remove empty store directories on
  uninstall while preserving directories containing files.

- Add preview-first install and uninstall commands with optional prodex: merge
  absolute-path Claude and Codex hooks without changing other settings, refuse
  invalid JSON before changes, preserve key order and write atomically through
  symlinks with private new files and directories.
- Record original-byte backups, installed hashes, created directories and added
  integrations in a private, merged install manifest. Restore unchanged files
  byte for byte; keep user edits while removing only installed handlers, remove
  recorded MCP registrations and leave npm packages installed.
- Probe existing MCP registrations, install missing helper packages with npm,
  sync Claude registrations through swapdex and explain the one-time Codex
  hook trust step without writing trust or permission settings.
- Verify installation previews, repeat installs, symlink preservation, shared
  targets, edited-file restoration and partial-failure recovery with isolated
  homes and fake agent, npm and swapdex commands.
- Count identical messages sent again after delivery toward the five-send,
  two-minute limit. Exclude a queued event only when the immediately previous
  event for its id is claimed, preserving release and stale-claim recovery.
- Refuse sends to another session in the sender's own process and exclude those
  sessions from broadcast previews and delivery, comparing both pid and start.
- Show delivered log events as "handed over" when the target registration has
  been pruned, while known Codex targets show "queued (codex)" and Claude targets
  show "delivered".
- Add ls, send, broadcast, log, inbox and prune commands: list live sessions and
  pending mail, address peer requests with liveness checks, preview broadcasts
  capped at 40 recipients, show metadata-only activity, take retained mail and
  remove stale registrations while preserving their queues for resumed sessions.
- Serialize sends per target so concurrent senders respect five sends per two
  minutes. Refuse stacked Codex mail before enqueueing,
  withdraw raced refusals, and retain failed handoffs for the next Stop hook.
- Verify user commands with isolated agent shells and fake Codex queues,
  including broadcast previews, dead and recycled targets, Codex handoff races,
  inbox output failure recovery and ten concurrent sends accepting exactly five.
- Mark every Codex Stop fallback handoff picked up immediately after confirming
  delivery, so later sends without append are accepted without a prompt hook.
- Limit Codex queue commands to 30 seconds, kill and reap timed-out children,
  return their mail to the queue and release the target lock so pickup can run.
- Register Codex sessions and their configuration home through SessionStart and
  lazy hooks. Hand peer requests to the official Codex queue command using the
  target home, refuse another queued handoff until pickup unless append is set,
  and detect every envelope id in UserPromptSubmit without printing output.
- Keep failed Codex handoffs queued for a Stop hook, block only inactive Stop
  hooks, and confirm fallback delivery only after flushing output. Derive pending
  handoffs from the metadata log and serialize sends per target to prevent stacking.
- Add isolated Codex hook fixtures and fake-command tests for command arguments,
  target homes, pickup, refusal, append, command failures and Stop recovery.
- Handle Claude Code SessionStart, UserPromptSubmit, Stop and SessionEnd hooks
  instead of exiting 2: lazily register sessions, refresh resumed identities,
  sweep stale claims and deliver queued peer requests once at the documented
  boundaries. Confirm only after flushing hook output, retain mail during active
  or late Stop hooks, and report hook failures on one stderr line with exit 0.
- Add isolated Claude hook fixtures and lifecycle tests, including unknown
  senders, git project names, stale claims, malformed input and storage failures.
- Render peer messages with the pinned sender, UTC timestamp, id and reply
  envelope, with the peer authority rule printed once above each batch.
- Refuse a sixth queued send to the same target within two minutes and report
  when the window frees, using the metadata log so duplicate enqueues do not count.
- Identify live agent processes by pid and platform start value, and find the
  nearest Claude, Codex or Node ancestor without registering unrelated hooks.
- Resolve only sessions not marked ended by project and optional session prefix,
  listing candidate short ids and tools for ambiguity and live projects on misses.
- Make interrupted claim requeues idempotent by mail id and clear claim shadows
  before handing queued mail to another worker, preventing duplicate delivery.
- Protect outstanding claims from expiry and cap removal so confirmation records
  delivery and release returns mail even after seven days or at the target cap.
- Advance colliding claim filenames to the next free millisecond so repeated
  claims at the same supplied time preserve every batch without failing.
- Create store directories with mode 0700 and files with mode 0600 on Unix so
  queued and claimed message bodies are private from creation.
- Add a file-based session registry and per-target mail queues with exclusive
  locks, durable writes and timestamped claims. Duplicate mail is retained once;
  confirmed claims are removed and claims stale for 60 seconds return to the queue.
- Expire queued mail after 7 days and drop the oldest eligible queued mail past
  100 per target, counting and protecting claims until recovery or release and
  recording lifecycle changes in a metadata-only log without message bodies.
- Expose the store and stable mail identifiers as library modules, with injected
  UTC times and isolated integration tests for delivery, recovery and retention.
- Add the muxrift CLI skeleton with help, version and all nine planned commands;
  unimplemented commands report `not implemented` and exit with status 2.
- Add CI checks on Ubuntu and macOS for formatting, linting, tests and private
  integration leaks, with a standalone scanner that excludes generated directories.
- Add isolated CLI and leak-check tests and the MIT license.

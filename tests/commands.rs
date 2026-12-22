#![cfg(unix)]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use chrono::{Duration, Utc};
use muxrift::{
    envelope,
    ids::mail_id,
    store::{LogEvent, Mail, MailState, Session, Store, Tool},
};

#[path = "support/codex.rs"]
mod support;
use support::{TestEnv, SID};

struct Agent {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    root: PathBuf,
    sequence: usize,
    thread_id: Option<String>,
    via_agent: Option<&'static str>,
    session: Session,
}

#[derive(Debug)]
struct Outcome {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Outcome {
    fn success(&self) -> &str {
        assert_eq!(self.code, 0, "{self:?}");
        assert!(self.stderr.is_empty(), "{self:?}");
        &self.stdout
    }

    fn refused(&self, reason: &str) {
        assert_eq!(self.code, 1, "{self:?}");
        assert!(self.stderr.starts_with("muxrift: "), "{self:?}");
        assert_eq!(self.stderr.lines().count(), 1, "{self:?}");
        assert!(self.stderr.contains(reason), "{self:?}");
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

impl Agent {
    fn new(env: &TestEnv, sid: &str, project: &str, tool: &str) -> Self {
        let root = env.root.path().join(sid);
        fs::create_dir(&root).unwrap();
        let executable = root.join(tool);
        fs::copy("/bin/sh", &executable).unwrap();
        let cwd = env.cwd().with_file_name(project);
        fs::create_dir_all(&cwd).unwrap();
        let mut child = Command::new(executable)
            .args([
                "-c",
                "while IFS= read -r request; do /bin/sh \"$request\"; printf 'done\\n'; done",
            ])
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut agent = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            root,
            sequence: 0,
            via_agent: None,
            thread_id: (tool == "codex").then(|| sid.into()),
            session: Session {
                sid: sid.into(),
                tool: Tool::Claude,
                project: project.into(),
                cwd: cwd.clone(),
                pid: 0,
                start: 0,
                codex_home: None,
                started_at: String::new(),
                last_seen: String::new(),
                wake_count: 0,
                ended: false,
            },
        };
        let fixture = agent.root.join("input.json");
        fs::write(&fixture, serde_json::json!({
            "session_id": sid, "cwd": cwd, "hook_event_name": "SessionStart", "source": "startup"
        }).to_string()).unwrap();
        agent
            .execute(
                &["hook", "--tool", tool, "--event", "SessionStart"],
                Some(&fixture),
            )
            .success();
        agent.session = env
            .store()
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.sid == sid)
            .unwrap();
        assert_eq!(agent.session.pid, agent.child.id());
        agent
    }

    fn run(&mut self, args: &[&str]) -> Outcome {
        self.execute(args, None)
    }

    fn execute(&mut self, args: &[&str], input: Option<&PathBuf>) -> Outcome {
        self.execute_with_output(args, input, false)
    }

    fn execute_with_output(
        &mut self,
        args: &[&str],
        input: Option<&PathBuf>,
        broken: bool,
    ) -> Outcome {
        self.sequence += 1;
        let script = self.root.join(format!("request-{}", self.sequence));
        let out = self.root.join("stdout");
        let err = self.root.join("stderr");
        let status = self.root.join("status");
        let redirect = input
            .map(|path| format!(" < {}", quote(path.to_str().unwrap())))
            .unwrap_or_default();
        let args = args
            .iter()
            .map(|arg| quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        let executable = if let Some(name) = self.via_agent {
            format!(
                "{} -c '\"$@\"; exit $?' {name} {}",
                quote(self.root.join(name).to_str().unwrap()),
                quote(env!("CARGO_BIN_EXE_muxrift"))
            )
        } else {
            quote(env!("CARGO_BIN_EXE_muxrift"))
        };
        let command = if broken {
            // A body larger than the pipe forces an error after the reader exits.
            format!(
                "{{ {} {args}{redirect} 2> {}; printf '%s' \"$?\" > {}; }} | head -c 1 > {}\n",
                executable,
                quote(err.to_str().unwrap()),
                quote(status.to_str().unwrap()),
                quote(out.to_str().unwrap())
            )
        } else {
            format!(
                "{} {args}{redirect} > {} 2> {}\nprintf '%s' \"$?\" > {}\n",
                executable,
                quote(out.to_str().unwrap()),
                quote(err.to_str().unwrap()),
                quote(status.to_str().unwrap())
            )
        };
        let identity = match &self.thread_id {
            Some(id) => format!("export CODEX_THREAD_ID={}", quote(id)),
            None => "unset CODEX_THREAD_ID".into(),
        };
        let command = format!("{identity}\n{command}");
        fs::write(&script, command).unwrap();
        writeln!(self.input, "{}", script.display()).unwrap();
        self.input.flush().unwrap();
        let mut done = String::new();
        self.output.read_line(&mut done).unwrap();
        assert_eq!(done, "done\n");
        Outcome {
            code: fs::read_to_string(status).unwrap().parse().unwrap(),
            stdout: fs::read_to_string(out).unwrap(),
            stderr: fs::read_to_string(err).unwrap(),
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run(args: &[&str]) -> Outcome {
    let output = Command::new(env!("CARGO_BIN_EXE_muxrift"))
        .env_remove("CODEX_THREAD_ID")
        .args(args)
        .output()
        .unwrap();
    Outcome {
        code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

fn events(env: &TestEnv) -> Vec<LogEvent> {
    fs::read_to_string(env.home().join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn enqueue(env: &TestEnv, from: &Session, to: &Session, body: &str) -> Mail {
    let mail = Mail {
        id: mail_id(&to.sid, &from.sid, body),
        from: from.sid.clone(),
        to_sid: to.sid.clone(),
        sent: Utc::now().to_rfc3339(),
        body: body.into(),
        state: MailState::Queued,
    };
    env.store().enqueue(&mail, Utc::now()).unwrap();
    mail
}

#[test]
fn send_queues_for_claude() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let output = sender.run(&["send", "web", "--sid", "target00", "Please review"]);
    let id = mail_id(&target.session.sid, &sender.session.sid, "Please review");
    assert_eq!(output.success(), format!("queued for web sid=target00 (claude) id {}; it arrives at the target's next turn boundary\n", &id[..8]));
    let queue = env.store().claim(&target.session.sid, Utc::now()).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].from, sender.session.sid);
    assert_eq!(queue[0].body, "Please review");
    assert_eq!(
        sender.run(&["send", "web", "Please review"]).success(),
        format!("already queued as {}\n", &id[..8])
    );
}

#[test]
fn send_refuses_dead_target() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let pid = target.session.pid;
    let mut recycled = target.session.clone();
    recycled.start = u64::MAX;
    env.store().register(&recycled).unwrap();
    sender
        .run(&["send", "web", "Hello"])
        .refused("exited or was reused");
    env.store().register(&target.session).unwrap();
    drop(target);
    sender.run(&["send", "web", "Hello"]).refused(&format!("target web sid=target00 is not running (pid {pid} exited or was reused); run muxrift prune"));
    assert!(events(&env).is_empty());
}

#[test]
fn sender_identity_empty_message_and_usage_errors() {
    let env = TestEnv::new();
    run(&["send", "web", "Hello"]).refused("no registered Claude Code or Codex session runs this command (run it from a session with muxrift hooks installed)");
    run(&["inbox"]).refused("no registered Claude Code or Codex session");
    run(&["broadcast", "Hello"]).refused("no registered Claude Code or Codex session");
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    sender.run(&["send", "api", "Hello"]).refused("own session");
    sender.run(&["send", "web", ""]).refused("empty");
    sender.run(&["broadcast", ""]).refused("empty");
    assert_eq!(sender.run(&["send", "web"]).code, 2);
    assert_eq!(run(&["log", "--last", "invalid"]).code, 2);
    assert!(events(&env).is_empty());
}

#[test]
fn send_refuses_another_session_for_the_senders_process() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let mut resumed = sender.session.clone();
    resumed.sid = "resumed0-full".into();
    resumed.started_at = (Utc::now() + Duration::seconds(1)).to_rfc3339();
    env.store().register(&resumed).unwrap();

    sender
        .run(&["send", "api", "--sid", "sender00", "Hello"])
        .refused("own session");
    assert!(events(&env).is_empty());
}

#[test]
fn sender_uses_latest_registered_unended_identity() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let mut newer = sender.session.clone();
    newer.sid = "newer000-full".into();
    newer.started_at = (Utc::now() + Duration::seconds(1)).to_rfc3339();
    env.store().register(&newer).unwrap();
    sender.run(&["send", "web", "One"]).success();
    env.store().end(&newer.sid).unwrap();
    sender.run(&["send", "web", "Two"]).success();
    let mail = env.store().claim(&target.session.sid, Utc::now()).unwrap();
    assert_eq!(mail[0].from, newer.sid);
    assert_eq!(mail[1].from, sender.session.sid);
}

fn register_shared_codex(env: &TestEnv, agent: &mut Agent, sid: &str, project: &str) -> Session {
    let cwd = env.cwd().with_file_name(project);
    fs::create_dir_all(&cwd).unwrap();
    let fixture = agent.root.join("shared-input.json");
    fs::write(
        &fixture,
        serde_json::json!({
            "session_id": sid, "cwd": cwd, "hook_event_name": "SessionStart"
        })
        .to_string(),
    )
    .unwrap();
    agent
        .execute(
            &["hook", "--tool", "codex", "--event", "SessionStart"],
            Some(&fixture),
        )
        .success();
    let session = env
        .store()
        .sessions()
        .unwrap()
        .into_iter()
        .find(|s| s.sid == sid)
        .unwrap();
    assert_eq!(
        (session.pid, session.start),
        (agent.session.pid, agent.session.start)
    );
    session
}

#[test]
fn codex_thread_selects_each_sender_on_a_shared_daemon() {
    let env = TestEnv::new();
    let mut daemon = Agent::new(&env, "codexaaa-full", "api", "codex");
    let other = register_shared_codex(&env, &mut daemon, "codexbbb-full", "worker");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    for sid in [&daemon.session.sid.clone(), &other.sid] {
        daemon.thread_id = Some(sid.clone());
        daemon.run(&["send", "web", sid]).success();
        let mail = env.store().claim(&target.session.sid, Utc::now()).unwrap();
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0].from, *sid);
        env.store()
            .confirm(&target.session.sid, &[mail[0].id.clone()], Utc::now())
            .unwrap();
    }
}

#[test]
fn codex_sender_requires_a_registered_unended_thread() {
    let env = TestEnv::new();
    let mut daemon = Agent::new(&env, "codexaaa-full", "api", "codex");
    let claude = Agent::new(&env, "claude00-full", "web", "claude");
    env.store().end(&daemon.session.sid).unwrap();
    for sid in ["missing0-full", "codexaaa-full", &claude.session.sid] {
        daemon.thread_id = Some(sid.into());
        daemon.run(&["inbox"]).refused(&format!("muxrift: this Codex session (thread {}) is not registered yet; muxrift registers a Codex session at its first prompt after install", &sid[..8]));
    }
    // A registered pid alone must never identify a Codex sender.
    env.store().register(&daemon.session).unwrap();
    for thread in [None, Some(String::new())] {
        daemon.thread_id = thread;
        daemon
            .run(&["inbox"])
            .refused("no registered Claude Code or Codex session");
    }
}

#[test]
fn whitespace_codex_thread_is_unset() {
    let env = TestEnv::new();
    let mut daemon = Agent::new(&env, "codexaaa-full", "api", "codex");
    for value in [" ", " \t\r\n "] {
        daemon.thread_id = Some(value.into());
        daemon
            .run(&["inbox"])
            .refused("no registered Claude Code or Codex session");
    }
}

#[test]
fn standalone_run_ignores_inherited_codex_thread() {
    let _env = TestEnv::new();
    // TestEnv saves/restores this variable under its environment mutex.
    std::env::set_var("CODEX_THREAD_ID", "developer-thread");
    run(&["inbox"]).refused("no registered Claude Code or Codex session");
}

#[test]
fn claude_sender_takes_precedence_over_thread_and_codex_pid_rows() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "claude00-full", "api", "claude");
    let mut codex = sender.session.clone();
    codex.sid = "codex000-full".into();
    codex.tool = Tool::Codex;
    codex.started_at = (Utc::now() + Duration::hours(1)).to_rfc3339();
    env.store().register(&codex).unwrap();
    let target = Agent::new(&env, "target00-full", "web", "claude");
    sender.thread_id = Some(codex.sid);
    sender.run(&["send", "web", "Hello"]).success();
    assert_eq!(
        env.store().claim(&target.session.sid, Utc::now()).unwrap()[0].from,
        sender.session.sid
    );
}

#[test]
fn codex_can_send_to_another_thread_on_the_same_daemon() {
    let env = TestEnv::new();
    let mut daemon = Agent::new(&env, "codexaaa-full", "api", "codex");
    let other = register_shared_codex(&env, &mut daemon, "codexbbb-full", "web");
    // Keep A as the pid-based sender too, so RED isolates the self check.
    let mut sender = daemon.session.clone();
    sender.started_at = (Utc::now() + Duration::hours(1)).to_rfc3339();
    env.store().register(&sender).unwrap();
    daemon.run(&["send", "web", "Hello"]).success();
    let recorded = events(&env);
    assert!(recorded
        .iter()
        .any(|e| e.from == sender.sid && e.to == other.sid && e.state == MailState::Delivered));
    daemon.run(&["send", "api", "Self"]).refused("own session");
}

#[test]
fn codex_broadcast_includes_other_threads_and_skips_only_itself() {
    let env = TestEnv::new();
    let mut daemon = Agent::new(&env, "codexaaa-full", "api", "codex");
    let other = register_shared_codex(&env, &mut daemon, "codexbbb-full", "web");
    let preview = daemon.run(&["broadcast", "Review"]);
    assert_eq!(
        preview.success(),
        "preview: would send to 1 sessions\nweb codex codexbbb\nrun again with --yes to send\n"
    );
    daemon.run(&["broadcast", "Review", "--yes"]).success();
    let recorded = events(&env);
    assert!(recorded
        .iter()
        .all(|e| e.from == daemon.session.sid && e.to == other.sid));
    assert!(recorded.iter().any(|e| e.state == MailState::Delivered));
}

#[test]
fn broadcast_previews_without_yes() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let _target = Agent::new(&env, SID, "web", "codex");
    assert_eq!(
        sender.run(&["broadcast", "Review"]).success(),
        "preview: would send to 1 sessions\nweb codex fixture-\nrun again with --yes to send\n"
    );
    assert!(events(&env).is_empty());
    assert!(!env.root.path().join("calls").exists());
}

#[test]
fn broadcast_skips_other_sessions_for_the_senders_process() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let mut earlier = sender.session.clone();
    earlier.sid = "earlier0-full".into();
    earlier.started_at = (Utc::now() - Duration::seconds(1)).to_rfc3339();
    env.store().register(&earlier).unwrap();
    let target = Agent::new(&env, "target00-full", "web", "claude");

    assert_eq!(
        sender.run(&["broadcast", "Review"]).success(),
        "preview: would send to 1 sessions\nweb claude target00\nrun again with --yes to send\n"
    );
    assert!(events(&env).is_empty());
    sender.run(&["broadcast", "Review", "--yes"]).success();
    let queued = events(&env);
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].from, sender.session.sid);
    assert_eq!(queued[0].to, target.session.sid);
}

#[test]
fn broadcast_caps_at_40_and_skips_sender() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let mut targets = Vec::new();
    for i in 0..42 {
        let target = Agent::new(
            &env,
            &format!("target{i:02}-full"),
            &format!("web{i:02}"),
            "claude",
        );
        let mut session = target.session.clone();
        session.started_at = (Utc::now() - Duration::seconds(100 - i)).to_rfc3339();
        env.store().register(&session).unwrap();
        targets.push(target);
    }
    let preview = sender.run(&["broadcast", "Review"]);
    let preview = preview.success();
    assert!(
        preview.starts_with("preview: would send to 40 sessions\nweb41 claude target41\n"),
        "{preview}"
    );
    assert!(!preview.contains("sender00"));
    assert!(!preview.contains("web00"));
    assert!(!preview.contains("web01"));
    assert!(preview.contains("2 more sessions not included (limit 40)"));
    assert!(events(&env).is_empty());
    let sent = sender.run(&["broadcast", "Review", "--yes"]);
    assert!(sent
        .success()
        .contains("2 more sessions not included (limit 40)"));
    let events = events(&env);
    assert_eq!(events.len(), 40);
    assert!(events
        .iter()
        .all(|e| e.from == sender.session.sid && e.to != sender.session.sid));
    assert_eq!(events[0].to, "target41-full");
}

#[test]
fn broadcast_tries_all_recipients_after_a_refusal_and_skips_stale() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, SID, "codex-project", "codex");
    sender.run(&["send", "codex-project", "Existing"]).success();
    let _other = Agent::new(&env, "other000-full", "web", "claude");
    let dead = Agent::new(&env, "dead0000-full", "dead", "claude");
    drop(dead);
    let _ended = Agent::new(&env, "ended000-full", "ended", "claude");
    env.store().end("ended000-full").unwrap();
    let sent = sender.run(&["broadcast", "Review", "--yes"]);
    sent.refused("awaiting pickup");
    assert!(sent.stdout.contains("queued for web"));
    assert_eq!(
        events(&env)
            .iter()
            .filter(|e| e.state == MailState::Queued
                && e.id == mail_id(&target.session.sid, &sender.session.sid, "Review"))
            .count(),
        0
    );
    assert_eq!(
        events(&env)
            .iter()
            .filter(|e| e.state == MailState::Queued && e.to == "other000-full")
            .count(),
        1
    );
}

#[test]
fn log_shows_states_not_bodies() {
    let env = TestEnv::new();
    let sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let mail = enqueue(
        &env,
        &sender.session,
        &target.session,
        "Never show this body",
    );
    env.store().claim(&target.session.sid, Utc::now()).unwrap();
    env.store()
        .confirm(
            &target.session.sid,
            std::slice::from_ref(&mail.id),
            Utc::now(),
        )
        .unwrap();
    let log = run(&["log"]);
    let log = log.success();
    assert_eq!(log.lines().count(), 3);
    for (line, state) in log.lines().zip(["queued", "claimed", "delivered"]) {
        assert!(
            line.ends_with(&format!(
                " {} api sender00 -> web target00 {state}",
                &mail.id[..8]
            )),
            "{line}"
        );
        let at = line.split_whitespace().next().unwrap();
        assert!(at.ends_with('Z') && !at.contains('.'));
    }
    assert!(!log.contains(&mail.body));
    assert_eq!(run(&["log", "--last", "2"]).success().lines().count(), 2);
    assert_eq!(run(&["log", "--last", "0"]).success(), "");
    for i in 0..25 {
        env.store()
            .log(&LogEvent {
                at: Utc::now() + Duration::seconds(i),
                id: format!("event{i:03}-full"),
                from: "unknown0-full".into(),
                to: "unknown1-full".into(),
                state: [MailState::PickedUp, MailState::Expired, MailState::Dropped]
                    [i as usize % 3],
            })
            .unwrap();
    }
    let last = run(&["log"]);
    assert_eq!(last.success().lines().count(), 20);
    assert!(last
        .stdout
        .lines()
        .next()
        .unwrap()
        .contains("event005 ? unknown0 -> ? unknown1 dropped"));
}

#[test]
fn inbox_take_confirms() {
    let env = TestEnv::new();
    let from = Agent::new(&env, "sender00-full", "api", "claude");
    let mut target = Agent::new(&env, "target00-full", "web", "claude");
    let mail = enqueue(&env, &from.session, &target.session, "Read me");
    assert_eq!(
        target.run(&["inbox"]).success(),
        "1 messages waiting; muxrift inbox --take prints them and marks them delivered\n"
    );
    assert_eq!(events(&env).len(), 1);
    assert_eq!(
        target.run(&["inbox", "--take"]).success(),
        format!("{}\n", envelope::batch(&[(mail, from.session.clone())]))
    );
    assert_eq!(events(&env).last().unwrap().state, MailState::Delivered);
    assert_eq!(target.run(&["inbox", "--take"]).success(), "no messages\n");
    assert_eq!(target.run(&["inbox"]).success(), "no messages\n");
}

#[test]
fn inbox_broken_output_releases_claim() {
    let env = TestEnv::new();
    let from = Agent::new(&env, "sender00-full", "api", "claude");
    let mut target = Agent::new(&env, "target00-full", "web", "claude");
    let mail = enqueue(&env, &from.session, &target.session, &"x".repeat(1_000_000));
    let output = target.execute_with_output(&["inbox", "--take"], None, true);
    output.refused("pipe");
    assert!(events(&env)
        .iter()
        .all(|event| event.state != MailState::Delivered));
    assert_eq!(events(&env).last().unwrap().state, MailState::Queued);
    assert_eq!(
        env.store().claim(&target.session.sid, Utc::now()).unwrap()[0].id,
        mail.id
    );
}

#[test]
fn broadcast_preview_does_not_sweep_stale_claims() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    enqueue(&env, &sender.session, &target.session, "Waiting");
    env.store()
        .claim(&target.session.sid, Utc::now() - Duration::seconds(61))
        .unwrap();
    let before = fs::read(env.home().join("log.jsonl")).unwrap();
    sender.run(&["broadcast", "Preview"]).success();
    assert_eq!(fs::read(env.home().join("log.jsonl")).unwrap(), before);
    assert!(env
        .store()
        .claim(&target.session.sid, Utc::now())
        .unwrap()
        .is_empty());
}

#[test]
fn session_start_under_claude_shows_in_ls() {
    let env = TestEnv::new();
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let listed = run(&["ls"]);
    let listed = listed.success();
    assert_eq!(
        listed
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["project", "tool", "sid", "age", "seen", "pending"]
    );
    assert_eq!(
        listed
            .lines()
            .nth(1)
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["web", "claude", "target00", "0s", "0s", "0"]
    );
    assert!(muxrift::liveness::alive(
        target.session.pid,
        target.session.start
    ));
}

fn session_times(env: &TestEnv, session: &Session, started: &str, seen: Option<&str>) {
    let mut row = serde_json::to_value(session).unwrap();
    row["started_at"] = started.into();
    if let Some(seen) = seen {
        row["last_seen"] = seen.into();
    } else {
        row.as_object_mut().unwrap().remove("last_seen");
    }
    fs::write(
        env.home()
            .join("sessions")
            .join(format!("{}.json", session.sid)),
        row.to_string(),
    )
    .unwrap();
}

#[test]
fn ls_shows_activity_and_sorts_by_project_then_last_seen() {
    let env = TestEnv::new();
    let old = Agent::new(&env, "older000-full", "web", "claude");
    let recent = Agent::new(&env, "recent00-full", "web", "codex");
    let first = Agent::new(&env, "first000-full", "aaa", "claude");
    let now = Utc::now();
    session_times(
        &env,
        &old.session,
        &(now - Duration::days(2)).to_rfc3339(),
        Some(&(now - Duration::seconds(10)).to_rfc3339()),
    );
    session_times(
        &env,
        &recent.session,
        &(now - Duration::hours(3)).to_rfc3339(),
        Some(&(now - Duration::minutes(2)).to_rfc3339()),
    );
    // Old registrations have no last_seen; seen falls back to started_at.
    session_times(
        &env,
        &first.session,
        &(now - Duration::days(4)).to_rfc3339(),
        None,
    );
    let output = run(&["ls"]);
    let rows: Vec<_> = output.success().lines().collect();
    assert_eq!(
        rows,
        [
            "project tool sid age seen pending",
            "aaa claude first000 4d 4d 0",
            "web claude older000 2d 10s 0",
            "web codex recent00 3h 2m 0"
        ]
    );
}

#[test]
fn ambiguity_lists_candidates_by_last_seen_with_activity_ages() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let older = Agent::new(&env, "aaaaaaaa-full", "web", "claude");
    let newer = Agent::new(&env, "zzzzzzzz-full", "web", "codex");
    let now = Utc::now();
    session_times(
        &env,
        &older.session,
        &(now - Duration::days(2)).to_rfc3339(),
        Some(&(now - Duration::hours(3)).to_rfc3339()),
    );
    session_times(
        &env,
        &newer.session,
        &(now - Duration::days(4)).to_rfc3339(),
        Some(&(now - Duration::minutes(2)).to_rfc3339()),
    );
    sender.run(&["send", "web", "Hello"]).refused("candidates: zzzzzzzz (codex, seen 2m ago), aaaaaaaa (claude, seen 3h ago); select with --sid");
    session_times(
        &env,
        &older.session,
        &(now - Duration::days(2)).to_rfc3339(),
        None,
    );
    sender
        .run(&["send", "web", "Hello"])
        .refused("aaaaaaaa (claude, seen 2d ago)");
}

#[test]
fn ls_sorts_counts_pending_claims_codex_and_reports_stale() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "aaa", "claude");
    let target = Agent::new(&env, SID, "web", "codex");
    let mut old = target.session.clone();
    old.sid = "older000-full".into();
    old.tool = Tool::Claude;
    old.started_at = (Utc::now() - Duration::days(2)).to_rfc3339();
    old.last_seen.clear();
    env.store().register(&old).unwrap();
    sender
        .run(&["send", "web", "--sid", "fixture-", "Queued in Codex"])
        .success();
    enqueue(&env, &sender.session, &target.session, "Claimed");
    env.store().claim(&target.session.sid, Utc::now()).unwrap();
    enqueue(&env, &sender.session, &target.session, "Waiting");
    let mut stale = old.clone();
    stale.sid = "stale000-full".into();
    stale.start = u64::MAX;
    env.store().register(&stale).unwrap();
    let listed = run(&["ls"]);
    let rows: Vec<_> = listed.success().lines().collect();
    assert!(rows[1].starts_with("aaa claude sender00 "));
    assert!(rows[2].starts_with("web codex fixture- ") && rows[2].ends_with(" 3"));
    assert_eq!(rows[3], "web claude older000 2d 2d 0");
    assert_eq!(rows[4], "1 stale sessions; run muxrift prune");
}

#[test]
fn prune_drops_dead_and_ended_but_preserves_mail_for_resume() {
    let env = TestEnv::new();
    let sender = Agent::new(&env, "sender00-full", "api", "claude");
    let dead = Agent::new(&env, "dead0000-full", "web", "claude");
    let mail = enqueue(&env, &sender.session, &dead.session, "Keep for resume");
    drop(dead);
    let _ended = Agent::new(&env, "ended000-full", "old", "claude");
    env.store().end("ended000-full").unwrap();
    // Ended sessions said goodbye; only the crashed one is reported.
    assert!(run(&["ls"])
        .success()
        .contains("1 stale sessions; run muxrift prune"));
    let pruned = run(&["prune"]);
    assert!(pruned
        .success()
        .contains("removed web sid=dead0000 (not running)"));
    assert!(pruned.stdout.contains("removed old sid=ended000 (ended)"));
    assert_eq!(env.store().sessions().unwrap().len(), 1);
    assert_eq!(
        env.store().claim("dead0000-full", Utc::now()).unwrap()[0].id,
        mail.id
    );
    assert_eq!(run(&["prune"]).success(), "nothing to prune\n");
}

#[test]
fn empty_ls_and_prune() {
    let _env = TestEnv::new();
    assert_eq!(run(&["ls"]).success(), "no live sessions\n");
    assert_eq!(run(&["prune"]).success(), "nothing to prune\n");
}

#[test]
fn codex_send_refuses_without_enqueue_allows_append_and_logs_queued() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, SID, "web", "codex");
    let first = sender.run(&["send", "web", "First"]);
    let id = mail_id(SID, &sender.session.sid, "First");
    assert_eq!(
        first.success(),
        format!(
            "queued in codex for web sid=fixture- id {}; picked up when the target reads it\n",
            &id[..8]
        )
    );
    let before = events(&env).len();
    sender
        .run(&["send", "web", "Second"])
        .refused("awaiting pickup; use --append to queue another");
    assert_eq!(events(&env).len(), before);
    sender.run(&["send", "web", "--append", "Second"]).success();
    assert!(env.store().claim(SID, Utc::now()).unwrap().is_empty());
    let log = run(&["log"]);
    assert!(log.success().contains("queued (codex)"));
    assert!(!log.stdout.contains("delivered"));
    let calls = fs::read_to_string(env.root.path().join("calls")).unwrap();
    assert!(calls.contains(
        target
            .session
            .codex_home
            .as_ref()
            .unwrap()
            .to_str()
            .unwrap()
    ));
    assert_eq!(calls.matches("\nqueue\n").count(), 2);
}

#[test]
fn log_shows_handed_over_for_a_pruned_codex_target() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, SID, "web", "codex");
    sender.run(&["send", "web", "Waiting for pickup"]).success();
    assert!(run(&["log"]).success().contains("queued (codex)"));
    drop(target);
    assert!(run(&["prune"])
        .success()
        .contains("removed web sid=fixture- (not running)"));
    assert!(env.store().sessions().unwrap().iter().all(|s| s.sid != SID));
    let recorded = events(&env);
    assert!(recorded.iter().any(|e| e.state == MailState::Delivered));
    assert!(recorded.iter().all(|e| e.state != MailState::PickedUp));

    let output = run(&["log"]);
    let log = output.success();
    assert!(log.contains("handed over"), "{log}");
    assert!(!log.contains("delivered"), "{log}");
    assert!(!log.contains("queued (codex)"), "{log}");
}

#[test]
fn codex_failure_leaves_mail_for_stop_and_exits_zero() {
    let env = TestEnv::new();
    env.fake_codex(1);
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let _target = Agent::new(&env, SID, "web", "codex");
    let sent = sender.run(&["send", "web", "First"]);
    assert_eq!(sent.code, 0);
    assert!(sent.stderr.starts_with("muxrift: codex queue failed ("));
    assert!(sent
        .stderr
        .contains("stays queued and is handed over at the target's next Stop"));
    assert_eq!(sent.stderr.lines().count(), 1);
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap().len(), 1);
}

#[test]
fn codex_raced_refusal_withdraws_the_new_mail() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, SID, "web", "codex");
    let id = mail_id(SID, &sender.session.sid, "Racing");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(env.home().join("queue").join(format!("{SID}.codex.lock")))
        .unwrap();
    lock.lock().unwrap();
    let worker = std::thread::spawn(move || sender.run(&["send", "web", "Racing"]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !events(&env).iter().any(|event| event.id == id) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Another handoff commits while this sender waits for the Codex lock.
    env.store()
        .log(&LogEvent {
            at: Utc::now(),
            id: "previous-mail-full".into(),
            from: "other000-full".into(),
            to: SID.into(),
            state: MailState::Delivered,
        })
        .unwrap();
    drop(lock);
    let output = worker.join().unwrap();
    output.refused("queued mail previous awaiting pickup");
    assert!(events(&env)
        .iter()
        .any(|event| event.id == id && event.state == MailState::Dropped));
    assert!(env
        .store()
        .claim(&target.session.sid, Utc::now())
        .unwrap()
        .is_empty());
    assert!(!env.root.path().join("calls").exists());
}

#[test]
fn withdraw_removes_only_selected_queued_mail_and_is_idempotent() {
    let env = TestEnv::new();
    let from = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let claimed = enqueue(&env, &from.session, &target.session, "Claimed");
    env.store().claim(&target.session.sid, Utc::now()).unwrap();
    let withdrawn = enqueue(&env, &from.session, &target.session, "Withdrawn");
    let kept = enqueue(&env, &from.session, &target.session, "Kept");
    let store = env.store();
    store
        .withdraw(&target.session.sid, &claimed.id, Utc::now())
        .unwrap();
    store
        .withdraw(&target.session.sid, &withdrawn.id, Utc::now())
        .unwrap();
    store
        .withdraw(&target.session.sid, &withdrawn.id, Utc::now())
        .unwrap();
    assert_eq!(store.pending_count(&target.session.sid).unwrap(), 2);
    assert_eq!(
        store.claim(&target.session.sid, Utc::now()).unwrap()[0].id,
        kept.id
    );
    assert_eq!(
        events(&env)
            .iter()
            .filter(|event| event.state == MailState::Dropped)
            .count(),
        1
    );
    store
        .confirm(&target.session.sid, &[claimed.id, kept.id], Utc::now())
        .unwrap();
    assert_eq!(store.pending_count(&target.session.sid).unwrap(), 0);
}

#[test]
fn ten_concurrent_sends_queue_five_and_refuse_five() {
    let env = TestEnv::new();
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let senders: Vec<_> = (0..10)
        .map(|i| Agent::new(&env, &format!("sender{i:02}-full"), "api", "claude"))
        .collect();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(10));
    let threads: Vec<_> = senders
        .into_iter()
        .enumerate()
        .map(|(i, mut sender)| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                sender.run(&["send", "web", &format!("message {i}")])
            })
        })
        .collect();
    let outcomes: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(
        outcomes.iter().filter(|o| o.code == 0).count(),
        5,
        "{outcomes:?}"
    );
    for outcome in outcomes.iter().filter(|o| o.code != 0) {
        outcome.refused("5 sends per 2 minutes");
        assert!(!outcome.stderr.contains(&target.session.sid));
    }
    assert_eq!(outcomes.iter().filter(|o| o.code == 1).count(), 5);
    assert_eq!(
        env.store()
            .claim(&target.session.sid, Utc::now())
            .unwrap()
            .len(),
        5
    );
    assert_eq!(
        events(&env)
            .iter()
            .filter(|e| e.state == MailState::Queued)
            .count(),
        5
    );
}

#[test]
fn sixth_identical_send_after_each_delivery_is_refused() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let id = mail_id(&target.session.sid, &sender.session.sid, "Same message");
    for _ in 0..5 {
        sender.run(&["send", "web", "Same message"]).success();
        let claimed = env.store().claim(&target.session.sid, Utc::now()).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, id);
        env.store()
            .confirm(&target.session.sid, std::slice::from_ref(&id), Utc::now())
            .unwrap();
    }
    let recorded = events(&env);
    assert_eq!(recorded.len(), 15);
    assert!(Utc::now() - recorded[0].at < Duration::minutes(2));
    sender
        .run(&["send", "web", "Same message"])
        .refused("5 sends per 2 minutes");
    assert_eq!(events(&env).len(), 15);
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 0);
}

#[test]
fn claude_sender_survives_an_intermediate_node_wrapper() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    fs::copy("/bin/sh", sender.root.join("node")).unwrap();
    sender.via_agent = Some("node");
    sender.run(&["send", "web", "Through npm"]).success();
    let queued = env.store().claim(&target.session.sid, Utc::now()).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].from, sender.session.sid);
    assert_eq!(queued[0].body, "Through npm");
    assert_eq!(sender.run(&["inbox"]).success(), "no messages\n");
    assert!(sender
        .run(&["broadcast", "Preview"])
        .success()
        .contains("preview: would send to 1 sessions"));
}

#[test]
fn send_and_broadcast_enforce_a_character_limit_before_queueing() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let too_long = "é".repeat(4001);
    for args in [
        vec!["send", "web", &too_long],
        vec!["broadcast", &too_long],
        vec!["broadcast", &too_long, "--yes"],
    ] {
        let output = sender.run(&args);
        assert_eq!(output.code, 1, "{output:?}");
        assert!(output.stderr.contains("rendered message is"), "{output:?}");
        assert!(output.stderr.contains("limit is 4000"), "{output:?}");
        assert!(output.stderr.contains("send its path"), "{output:?}");
        assert!(events(&env).is_empty());
    }
    let overhead = envelope_length(&sender.session, "");
    let boundary = "é".repeat(4000 - overhead);
    sender.run(&["send", "web", &boundary]).success();
    sender
        .run(&["broadcast", &"z".repeat(4000 - overhead), "--yes"])
        .success();
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 2);
}

fn envelope_length(sender: &Session, body: &str) -> usize {
    let mail = Mail {
        id: mail_id("target00-full", &sender.sid, body),
        from: sender.sid.clone(),
        to_sid: "target00-full".into(),
        sent: Utc::now().to_rfc3339(),
        body: body.into(),
        state: MailState::Queued,
    };
    envelope::render(&mail, sender).chars().count()
}

#[test]
fn codex_inside_claude_sends_as_its_thread() {
    let env = TestEnv::new();
    let mut outer = Agent::new(&env, "outer000-full", "api", "claude");
    let inner = register_shared_codex(&env, &mut outer, "inner000-full", "worker");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    fs::copy("/bin/sh", outer.root.join("codex")).unwrap();
    outer.via_agent = Some("codex");
    outer.thread_id = Some(inner.sid.clone());
    outer.run(&["send", "web", "From inner Codex"]).success();
    let queued = env.store().claim(&target.session.sid, Utc::now()).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].from, inner.sid);
}

#[test]
fn unregistered_claude_inside_claude_is_refused() {
    let env = TestEnv::new();
    let mut outer = Agent::new(&env, "outer000-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    outer.via_agent = Some("claude");
    outer
        .run(&["send", "web", "From unregistered Claude"])
        .refused("no registered Claude Code or Codex session");
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 0);
}

#[test]
fn unregistered_claude_inside_codex_is_refused() {
    let env = TestEnv::new();
    let mut outer = Agent::new(&env, "codexout-full", "api", "codex");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    fs::copy("/bin/sh", outer.root.join("claude")).unwrap();
    outer.via_agent = Some("claude");
    outer.thread_id = Some(outer.session.sid.clone());
    outer
        .run(&["send", "web", "From unregistered Claude in Codex"])
        .refused("no registered Claude Code or Codex session");
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 0);
}

#[test]
fn send_and_broadcast_limit_the_real_rendered_envelope() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "long-sender-project", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let overhead = envelope_length(&sender.session, "");
    for body in [
        "é".repeat(4001 - overhead),
        format!("x{}", "\n".repeat(3999)),
    ] {
        let length = envelope_length(&sender.session, &body);
        assert!(body.chars().count() <= 4000);
        assert!(length > 4000);
        for args in [
            vec!["send", "web", &body],
            vec!["broadcast", &body],
            vec!["broadcast", &body, "--yes"],
        ] {
            let output = sender.run(&args);
            output.refused(&format!("rendered message is {length} characters"));
            assert!(events(&env).is_empty());
        }
    }
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 0);
}

#[test]
fn send_and_broadcast_reject_newline_expansion() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let body = format!("x{}", "\n".repeat(3999));
    let length = envelope_length(&sender.session, &body);
    for args in [
        vec!["send", "web", &body],
        vec!["broadcast", &body],
        vec!["broadcast", &body, "--yes"],
    ] {
        sender
            .run(&args)
            .refused(&format!("rendered message is {length} characters"));
    }
    assert_eq!(env.store().pending_count(&target.session.sid).unwrap(), 0);
    assert!(events(&env).is_empty());
}

#[test]
fn send_describes_waking_only_with_a_held_watch_lock_and_available_wakes() {
    let env = TestEnv::new();
    let mut sender = Agent::new(&env, "sender00-full", "api", "claude");
    let target = Agent::new(&env, "target00-full", "web", "claude");
    let path = env.home().join("sessions/target00-full.watch.lock");
    let lock = fs::File::create(&path).unwrap();
    lock.lock().unwrap();
    assert!(sender
        .run(&["send", "web", "Wake"])
        .success()
        .contains("it wakes the session if idle"));
    let row_path = env.home().join("sessions/target00-full.json");
    let mut row = serde_json::to_value(&target.session).unwrap();
    row["wake_count"] = serde_json::json!(10);
    fs::write(&row_path, row.to_string()).unwrap();
    assert!(sender
        .run(&["send", "web", "At limit"])
        .success()
        .contains("next turn boundary"));
    drop(lock);
    assert!(sender
        .run(&["send", "web", "No watcher"])
        .success()
        .contains("next turn boundary"));
}

#![cfg(unix)]

use std::{
    fs::{self, File},
    io::Write,
    process::{Command, Stdio},
};

use chrono::Utc;
use muxrift::{
    ids::mail_id,
    store::{Mail, MailState, Session, Store, Tool},
};
use tempfile::TempDir;

struct Env {
    root: TempDir,
    store: Store,
    session: Session,
}

impl Env {
    fn new(tool: &str) -> Self {
        let root = TempDir::new().unwrap();
        let store = Store::open(&root.path().join("store")).unwrap();
        let session = Session {
            sid: "activity-target".into(),
            tool: if tool == "claude" {
                Tool::Claude
            } else {
                Tool::Codex
            },
            project: "project".into(),
            cwd: root.path().into(),
            pid: 0,
            start: 0,
            codex_home: Some(root.path().join("codex")),
            started_at: "2000-01-01T00:00:00Z".into(),
            last_seen: "2000-01-01T00:00:00Z".into(),
            wake_count: 0,
            ended: false,
        };
        store.register(&session).unwrap();
        Self {
            root,
            store,
            session,
        }
    }

    fn row(&self) -> std::path::PathBuf {
        self.root.path().join("store/sessions/activity-target.json")
    }

    fn hook(&self, tool: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_muxrift"));
        command
            .args(["hook", "--tool", tool, "--event", "Stop"])
            .env("HOME", self.root.path())
            .env("MUXRIFT_HOME", self.root.path().join("store"))
            .env("CLAUDE_CONFIG_DIR", self.root.path().join("claude"))
            .env("CODEX_HOME", self.root.path().join("codex"))
            .env_remove("CODEX_THREAD_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn start(&self, tool: &str) -> std::process::Child {
        let mut child = self.hook(tool).spawn().unwrap();
        let input = serde_json::json!({
            "session_id": self.session.sid, "cwd": self.root.path(), "hook_event_name": "Stop"
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child
    }

    fn enqueue(&self) -> String {
        let now = Utc::now();
        let mail = Mail {
            id: mail_id(
                &self.session.sid,
                "sender",
                "Deliver despite activity failure",
            ),
            from: "sender".into(),
            to_sid: self.session.sid.clone(),
            sent: now.to_rfc3339(),
            body: "Deliver despite activity failure".into(),
            state: MailState::Queued,
        };
        self.store.enqueue(&mail, now).unwrap();
        mail.id
    }
}

// Keep sessions() reading the original snapshot until the newer on-disk state
// is installed. This pins the race boundary without sleeps or production seams.
fn after_snapshot(env: &Env, tool: &str, remove: bool) {
    fs::remove_file(env.row()).unwrap();
    assert!(Command::new("mkfifo")
        .arg(env.row())
        .status()
        .unwrap()
        .success());
    let child = env.start(tool);
    let mut snapshot = File::create(env.row()).unwrap();
    snapshot
        .write_all(&serde_json::to_vec(&env.session).unwrap())
        .unwrap();
    fs::remove_file(env.row()).unwrap();
    if !remove {
        let mut ended = env.session.clone();
        ended.ended = true;
        ended.project = "newer-metadata".into();
        fs::write(env.row(), serde_json::to_vec(&ended).unwrap()).unwrap();
    }
    drop(snapshot);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn activity_preserves_a_newer_ended_row() {
    for tool in ["codex", "claude"] {
        let env = Env::new(tool);
        after_snapshot(&env, tool, false);
        let row = &env.store.sessions().unwrap()[0];
        assert!(row.ended, "{tool} revived an ended session");
        assert_eq!(row.project, "newer-metadata", "{tool}");
        assert_ne!(row.last_seen, env.session.last_seen, "{tool}");
    }
}

#[test]
fn activity_does_not_recreate_a_pruned_row() {
    for tool in ["codex", "claude"] {
        let env = Env::new(tool);
        after_snapshot(&env, tool, true);
        assert!(
            env.store.sessions().unwrap().is_empty(),
            "{tool} recreated a pruned row"
        );
    }
}

#[test]
fn activity_write_failure_still_delivers_mail() {
    for tool in ["codex", "claude"] {
        let env = Env::new(tool);
        let id = env.enqueue();
        // Atomic replacement fails even when tests run as a privileged user.
        fs::create_dir(env.row().with_extension("tmp")).unwrap();
        let output = env.start(tool).wait_with_output().unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1, "{tool}: {stderr}");
        assert!(stderr.starts_with("muxrift hook: "), "{tool}: {stderr}");
        assert!(
            !output.stdout.is_empty(),
            "{tool} skipped delivery after activity failure"
        );
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["decision"], "block");
        assert!(response["reason"]
            .as_str()
            .unwrap()
            .contains("Deliver despite activity failure"));
        assert_eq!(env.store.pending_count(&env.session.sid).unwrap(), 0);
        let log = fs::read_to_string(env.root.path().join("store/log.jsonl")).unwrap();
        assert!(
            log.lines().any(|line| {
                let event: muxrift::store::LogEvent = serde_json::from_str(line).unwrap();
                event.id == id && event.state == MailState::Delivered
            }),
            "{tool}: {log}"
        );
    }
}

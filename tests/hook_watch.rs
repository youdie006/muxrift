#![cfg(unix)]

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use chrono::Utc;
use muxrift::{
    envelope,
    ids::mail_id,
    store::{Mail, MailState, Session, Store},
};
use serde_json::{json, Value};
use tempfile::TempDir;

const SID: &str = "watch-session";

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

fn until(mut ready: impl FnMut() -> bool, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !ready() {
        assert!(Instant::now() < deadline, "deadline exceeded");
        thread::sleep(Duration::from_millis(20));
    }
}

struct Agent {
    root: TempDir,
    child: Child,
    sequence: usize,
    watchers: Vec<PathBuf>,
}

impl Agent {
    fn new(register: bool) -> Self {
        let root = TempDir::new().unwrap();
        let claude = root.path().join("claude");
        fs::copy("/bin/sh", &claude).unwrap();
        let mut command = Command::new(claude);
        command
            .args([
                "-c",
                "while IFS= read -r request; do /bin/sh \"$request\" & done; wait",
            ])
            .env("HOME", root.path())
            .env("MUXRIFT_HOME", root.path().join("store"))
            .env("CLAUDE_CONFIG_DIR", root.path().join("config"))
            .env("CODEX_HOME", root.path().join("codex"))
            .env("CLAUDE_CODE_ENTRYPOINT", "cli")
            .env_remove("CODEX_THREAD_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let deadline = Instant::now() + Duration::from_secs(5);
        let child = loop {
            match command.spawn() {
                Ok(child) => break child,
                Err(error) if error.raw_os_error() == Some(26) && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(error) => panic!("cannot launch stand-in: {error}"),
            }
        };
        let mut agent = Self {
            root,
            child,
            sequence: 0,
            watchers: Vec::new(),
        };
        if register {
            let hook = agent.launch("SessionStart", "SessionStart", None, "cli", false);
            assert_eq!(agent.finish(&hook), 0);
            assert_eq!(agent.session().pid, agent.child.id());
        }
        agent
    }

    fn store(&self) -> Store {
        Store::open(&self.root.path().join("store")).unwrap()
    }
    fn session(&self) -> Session {
        self.store()
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.sid == SID)
            .unwrap()
    }
    fn lock_path(&self) -> PathBuf {
        self.root
            .path()
            .join(format!("store/sessions/{SID}.watch.lock"))
    }
    fn held(&self) -> bool {
        File::open(self.lock_path())
            .ok()
            .is_some_and(|f| f.try_lock().is_err())
    }
    fn launch(
        &mut self,
        event: &str,
        input_event: &str,
        prompt: Option<&str>,
        entry: &str,
        broken: bool,
    ) -> PathBuf {
        self.sequence += 1;
        let base = self.root.path().join(format!("run-{}", self.sequence));
        let mut input =
            json!({"session_id": SID, "cwd": self.root.path(), "hook_event_name": input_event});
        if let Some(prompt) = prompt {
            input["prompt"] = json!(prompt);
        }
        fs::write(base.with_extension("json"), input.to_string()).unwrap();
        let stderr = if broken {
            "2>&1".to_owned()
        } else {
            format!("2> {}", quote(&base.with_extension("err")))
        };
        let entrypoint = if entry == "unset" {
            "unset CLAUDE_CODE_ENTRYPOINT\n".to_owned()
        } else {
            format!("CLAUDE_CODE_ENTRYPOINT={} ", quote(Path::new(entry)))
        };
        let script = format!("{entrypoint}{} hook --tool claude --event {event} < {} {stderr} > {} &\npid=$!\nprintf '%s' \"$pid\" > {}\nwait \"$pid\"\nprintf '%s' \"$?\" > {}\n",
            quote(Path::new(env!("CARGO_BIN_EXE_muxrift"))), quote(&base.with_extension("json")), quote(&base.with_extension("out")), quote(&base.with_extension("pid")), quote(&base.with_extension("status")));
        let script = if broken {
            format!(
                "{{ {script} }} | head -c 1 > {}",
                quote(&base.with_extension("err"))
            )
        } else {
            script
        };
        fs::write(base.with_extension("sh"), script).unwrap();
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            base.with_extension("sh").display()
        )
        .unwrap();
        self.watchers.push(base.clone());
        base
    }
    fn watch(&mut self) -> PathBuf {
        self.launch("Watch", "Stop", None, "cli", false)
    }
    fn finish(&self, base: &Path) -> i32 {
        until(
            || fs::read_to_string(base.with_extension("status")).is_ok_and(|s| !s.is_empty()),
            Duration::from_secs(15),
        );
        fs::read_to_string(base.with_extension("status"))
            .unwrap()
            .parse()
            .unwrap()
    }
    fn enqueue(&self, body: &str) -> Mail {
        let mail = Mail {
            id: mail_id(SID, SID, body),
            from: SID.into(),
            to_sid: SID.into(),
            sent: Utc::now().to_rfc3339(),
            body: body.into(),
            state: MailState::Queued,
        };
        self.store().enqueue(&mail, Utc::now()).unwrap();
        mail
    }
    fn row(&self, edit: impl FnOnce(&mut Value)) {
        let path = self.root.path().join(format!("store/sessions/{SID}.json"));
        let mut row = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edit(&mut row);
        fs::write(path, serde_json::to_vec(&row).unwrap()).unwrap();
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        for base in &self.watchers {
            if let Ok(pid) = fs::read_to_string(base.with_extension("pid")) {
                if !base.with_extension("status").exists() {
                    let _ = Command::new("kill").args(["-TERM", &pid]).status();
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn non_cli_exits_immediately_without_opening_store_or_claiming() {
    let mut agent = Agent::new(true);
    agent.enqueue("keep queued");
    for entry in ["sdk-cli", "desktop", "", "CLI", "unset"] {
        let hook = agent.launch("Watch", "Stop", None, entry, false);
        until(
            || hook.with_extension("status").exists(),
            Duration::from_secs(1),
        );
        assert_eq!(agent.finish(&hook), 0);
        assert!(fs::read(hook.with_extension("err")).unwrap().is_empty());
        assert_eq!(agent.store().pending_count(SID).unwrap(), 1);
    }
    let mut fresh = Agent::new(false);
    let hook = fresh.launch("Watch", "Stop", None, "sdk-cli", false);
    assert_eq!(fresh.finish(&hook), 0);
    assert!(!fresh.root.path().join("store").exists());
}

#[test]
fn waiting_mail_wakes_with_plain_batch_and_confirms() {
    let mut agent = Agent::new(true);
    let mail = agent.enqueue("wake request");
    let hook = agent.watch();
    assert_eq!(agent.finish(&hook), 2);
    assert!(fs::read(hook.with_extension("out")).unwrap().is_empty());
    let stderr = fs::read_to_string(hook.with_extension("err")).unwrap();
    assert_eq!(
        stderr,
        format!("{}\n", envelope::batch(&[(mail, agent.session())]))
    );
    assert_eq!(agent.store().pending_count(SID).unwrap(), 0);
    assert_eq!(
        agent.store().log_events().unwrap().last().unwrap().state,
        MailState::Delivered
    );
}

#[test]
fn arriving_mail_and_duplicate_watcher() {
    let mut agent = Agent::new(true);
    let first = agent.watch();
    until(|| agent.held(), Duration::from_secs(5));
    let second = agent.watch();
    until(
        || second.with_extension("status").exists(),
        Duration::from_secs(1),
    );
    assert_eq!(agent.finish(&second), 0);
    agent.enqueue("arrived later");
    assert_eq!(agent.finish(&first), 2);
}

#[test]
fn watcher_stops_for_dead_process_ended_removed_or_taken_over_row() {
    for reason in ["dead", "ended", "removed", "pid", "start"] {
        let mut agent = Agent::new(true);
        let hook = agent.watch();
        until(|| agent.held(), Duration::from_secs(5));
        match reason {
            "dead" => {
                agent.child.kill().unwrap();
                agent.child.wait().unwrap();
            }
            "ended" => agent.store().end(SID).unwrap(),
            "removed" => agent.store().remove_session(SID).unwrap(),
            "pid" => agent.row(|row| row["pid"] = json!(1)),
            _ => agent.row(|row| row["start"] = json!(0)),
        }
        assert_eq!(agent.finish(&hook), 0, "{reason}");
        assert!(fs::read(hook.with_extension("err")).unwrap().is_empty());
    }
}

#[test]
fn watcher_tolerates_registration_race_and_validates_event() {
    let mut agent = Agent::new(false);
    let hook = agent.watch();
    until(|| agent.held(), Duration::from_secs(5));
    let deadline = Instant::now() + Duration::from_secs(2);
    until(
        || {
            assert!(!hook.with_extension("status").exists());
            Instant::now() >= deadline
        },
        Duration::from_secs(5),
    );
    let sync = agent.launch("SessionStart", "SessionStart", None, "cli", false);
    assert_eq!(agent.finish(&sync), 0);
    agent.enqueue("after registration");
    assert_eq!(agent.finish(&hook), 2);
    for event in ["SessionEnd", "Unknown"] {
        let hook = agent.launch("Watch", event, None, "cli", false);
        assert_eq!(agent.finish(&hook), 0);
        assert_eq!(
            fs::read_to_string(hook.with_extension("err"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}

#[test]
fn ten_wakes_persist_until_a_typed_prompt_resets_them() {
    let mut agent = Agent::new(true);
    for n in 0..10 {
        agent.enqueue(&format!("request {n}"));
        let hook = agent.watch();
        assert_eq!(agent.finish(&hook), 2);
    }
    agent.enqueue("eleventh");
    let hook = agent.watch();
    until(|| agent.held(), Duration::from_secs(5));
    let automatic = agent.launch(
        "UserPromptSubmit",
        "UserPromptSubmit",
        Some("<task-notification>done"),
        "cli",
        false,
    );
    assert_eq!(agent.finish(&automatic), 0);
    agent.enqueue("still at limit");
    // A synchronous hook after a task notification still delivers mail, but never resets the guard.
    let check = agent.launch("Stop", "Stop", None, "cli", false);
    assert_eq!(agent.finish(&check), 0);
    agent.enqueue("waiting for human");
    until(
        || agent.store().pending_count(SID).unwrap() == 1,
        Duration::from_secs(5),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        assert!(!hook.with_extension("status").exists());
        thread::sleep(Duration::from_millis(20));
    }
    let typed = agent.launch(
        "UserPromptSubmit",
        "UserPromptSubmit",
        Some("hello"),
        "cli",
        false,
    );
    assert_eq!(agent.finish(&typed), 0);
    agent.enqueue("after reset");
    assert_eq!(agent.finish(&hook), 2);
    assert_eq!(agent.store().pending_count(SID).unwrap(), 0);
}

#[test]
fn watcher_batches_backlog_and_drains_legacy_oversized_mail_alone() {
    for oversized in [false, true] {
        let mut agent = Agent::new(true);
        for n in 0..4 {
            agent.enqueue(&format!(
                "{n}{}",
                "x".repeat(if oversized { 10000 } else { 3000 })
            ));
        }
        let hook = agent.watch();
        assert_eq!(agent.finish(&hook), 2);
        let batch = fs::read_to_string(hook.with_extension("err")).unwrap();
        if oversized {
            assert!(batch.chars().count() > 9000);
            assert_eq!(agent.store().pending_count(SID).unwrap(), 3);
        } else {
            assert!(batch.chars().count() < 9000);
            assert_eq!(agent.store().pending_count(SID).unwrap(), 2);
        }
    }
}

#[test]
fn failed_stderr_releases_mail_without_waking() {
    let mut agent = Agent::new(true);
    agent.enqueue(&"x".repeat(200000));
    let hook = agent.launch("Watch", "Stop", None, "cli", true);
    assert_eq!(agent.finish(&hook), 0);
    assert_eq!(agent.store().pending_count(SID).unwrap(), 1);
}

#[test]
fn watcher_exits_after_registration_grace_without_claiming_mail() {
    let mut agent = Agent::new(false);
    let hook = agent.watch();
    until(|| agent.held(), Duration::from_secs(5));
    agent.enqueue("unregistered mail");
    assert_eq!(agent.finish(&hook), 0);
    assert!(fs::read(hook.with_extension("err")).unwrap().is_empty());
    assert_eq!(agent.store().pending_count(SID).unwrap(), 1);
}

#[test]
fn all_three_events_can_start_a_watcher() {
    let mut agent = Agent::new(true);
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        agent.enqueue(event);
        let hook = agent.launch("Watch", event, None, "cli", false);
        assert_eq!(agent.finish(&hook), 2);
    }
}

#[test]
fn idle_polling_does_not_rewrite_store_or_sweep_claims() {
    let mut agent = Agent::new(true);
    agent.enqueue("stale claim stays claimed");
    agent
        .store()
        .claim(SID, Utc::now() - chrono::Duration::seconds(61))
        .unwrap();
    let hook = agent.watch();
    until(|| agent.held(), Duration::from_secs(5));
    let mut paths = Vec::new();
    for dir in ["", "sessions", "queue", "claims"] {
        for entry in fs::read_dir(agent.root.path().join("store").join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                paths.push((
                    path.clone(),
                    fs::metadata(path).unwrap().modified().unwrap(),
                ));
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    until(
        || {
            assert!(!hook.with_extension("status").exists());
            for (path, modified) in &paths {
                assert_eq!(
                    fs::metadata(path).unwrap().modified().unwrap(),
                    *modified,
                    "{} was rewritten",
                    path.display()
                );
            }
            Instant::now() >= deadline
        },
        Duration::from_secs(6),
    );
    assert_eq!(
        agent.store().log_events().unwrap().last().unwrap().state,
        MailState::Claimed
    );
    agent.store().end(SID).unwrap();
    assert_eq!(agent.finish(&hook), 0);
}

use std::{
    env,
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{Mutex, MutexGuard},
};

use assert_cmd::{cargo::cargo_bin_cmd, Command};
use chrono::{DateTime, Duration, Utc};
use muxrift::{
    envelope,
    ids::mail_id,
    store::{LogEvent, Mail, MailState, Session, Store, Tool},
};
use serde_json::Value;
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());
const SID: &str = "fixture-claude-session";

struct TestEnv {
    root: TempDir,
    previous: Vec<(&'static str, Option<OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl TestEnv {
    fn new() -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let root = TempDir::new().unwrap();
        let previous = ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"]
            .into_iter()
            .map(|name| {
                let old = env::var_os(name);
                let path = root.path().join(name);
                fs::create_dir(&path).unwrap();
                env::set_var(name, path);
                (name, old)
            })
            .collect();
        fs::create_dir(root.path().join("project")).unwrap();
        Self {
            root,
            previous,
            _guard: guard,
        }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("MUXRIFT_HOME")
    }

    fn cwd(&self) -> PathBuf {
        self.root.path().join("project")
    }

    fn store(&self) -> Store {
        Store::open(&self.home()).unwrap()
    }

    fn command(&self, mut command: Command) -> Command {
        command.env_remove("CODEX_THREAD_ID");
        command.env_remove("CLAUDE_CODE_ENTRYPOINT");
        for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            command.env(name, self.root.path().join(name));
        }
        command
    }

    fn fixture(&self, name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude")
            .join(name);
        let mut input: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        input["cwd"] = self.cwd().to_str().unwrap().into();
        input
    }

    fn run(&self, event: &str, input: &str) -> Output {
        self.command(cargo_bin_cmd!("muxrift"))
            .args(["hook", "--tool", "claude", "--event", event])
            .write_stdin(input)
            .assert()
            .success()
            .get_output()
            .clone()
    }

    fn hook(&self, fixture: &str) -> Output {
        let input = self.fixture(fixture);
        let output = self.run(
            input["hook_event_name"].as_str().unwrap(),
            &input.to_string(),
        );
        assert!(output.stderr.is_empty(), "{:?}", output);
        output
    }

    fn target(&self) -> Session {
        self.store()
            .sessions()
            .unwrap()
            .into_iter()
            .find(|session| session.sid == SID)
            .unwrap()
    }

    fn enqueue(&self, body: &str) -> (Mail, Session) {
        let sender = Session {
            sid: "sender-session-full".into(),
            tool: Tool::Claude,
            project: "sender-project".into(),
            cwd: self.cwd(),
            pid: 0,
            start: 0,
            codex_home: None,
            started_at: Utc::now().to_rfc3339(),
            last_seen: String::new(),
            wake_count: 0,
            ended: false,
        };
        let mail = Mail {
            id: mail_id(SID, &sender.sid, body),
            from: sender.sid.clone(),
            to_sid: SID.into(),
            sent: Utc::now().to_rfc3339(),
            body: body.into(),
            state: MailState::Queued,
        };
        self.store().register(&sender).unwrap();
        self.store().enqueue(&mail, Utc::now()).unwrap();
        (mail, sender)
    }

    fn events(&self) -> Vec<LogEvent> {
        fs::read_to_string(self.home().join("log.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        for (name, old) in &self.previous {
            match old {
                Some(value) => env::set_var(name, value),
                None => env::remove_var(name),
            }
        }
    }
}

fn json_line(output: &Output) -> Value {
    let text = std::str::from_utf8(&output.stdout).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text.lines().count(), 1);
    serde_json::from_str(text).unwrap()
}

/// The text after the introduction every starting session gets, which must come first.
fn after_intro(output: &Value) -> String {
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    let text = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    let (intro, rest) = text.split_once("\n\n").unwrap_or((text, ""));
    for part in [
        "`muxrift`",
        "`muxrift ls`",
        "`muxrift send <project>",
        "do not wait or poll",
    ] {
        assert!(intro.contains(part), "{intro}");
    }
    rest.to_owned()
}

#[test]
fn scripted_sessions_are_not_told_about_the_command_but_still_get_mail() {
    let env = TestEnv::new();
    let start = |entrypoint: &str| {
        env.command(cargo_bin_cmd!("muxrift"))
            .env("CLAUDE_CODE_ENTRYPOINT", entrypoint)
            .args(["hook", "--tool", "claude", "--event", "SessionStart"])
            .write_stdin(env.fixture("session_start.json").to_string())
            .output()
            .unwrap()
    };
    assert!(start("sdk-cli").stdout.is_empty());
    assert_eq!(after_intro(&json_line(&start("cli"))), "");
    let items = vec![env.enqueue("For a scripted run")];
    assert_eq!(
        after_intro(&json_line(&start("sdk-cli"))),
        envelope::batch(&items)
    );
}

#[test]
fn session_start_registers() {
    let env = TestEnv::new();
    assert_eq!(after_intro(&json_line(&env.hook("session_start.json"))), "");
    let session = env.target();
    assert_eq!(session.tool, Tool::Claude);
    assert_eq!(session.project, "project");
    assert_eq!(session.cwd, env.cwd());
    assert!(!session.ended);
    assert!(session.codex_home.is_none());
    let started = DateTime::parse_from_rfc3339(&session.started_at).unwrap();
    assert!(Utc::now().signed_duration_since(started) < Duration::seconds(10));
}

#[test]
fn stop_hands_over_pending_mail() {
    let env = TestEnv::new();
    let items = vec![env.enqueue("Please review \"this\".\nThen reply.")];
    let output = json_line(&env.hook("stop.json"));
    assert_eq!(output["decision"], "block");
    assert_eq!(output["reason"], envelope::batch(&items));
    assert_eq!(output.as_object().unwrap().len(), 2);
    assert_eq!(env.target().project, "project");
    assert_eq!(env.events().last().unwrap().state, MailState::Delivered);
    assert!(env.hook("stop.json").stdout.is_empty());
    assert_eq!(
        env.events()
            .iter()
            .filter(|event| event.state == MailState::Delivered)
            .count(),
        1
    );
}

#[test]
fn stop_hook_active_never_blocks() {
    let env = TestEnv::new();
    let (mail, _) = env.enqueue("Pending request");
    assert!(env.hook("stop_active.json").stdout.is_empty());
    assert_eq!(env.events().len(), 1);
    let pending = env.store().claim(SID, Utc::now()).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, mail.id);
    assert!(!env.target().ended);
}

#[test]
fn prompt_submit_adds_context() {
    let env = TestEnv::new();
    let items = vec![env.enqueue("First request"), env.enqueue("Second request")];
    let output = json_line(&env.hook("user_prompt_submit.json"));
    assert_eq!(output.as_object().unwrap().len(), 1);
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert_eq!(
        output["hookSpecificOutput"]["additionalContext"],
        envelope::batch(&items)
    );
    assert!(env.hook("user_prompt_submit.json").stdout.is_empty());
}

#[test]
fn late_stop_after_session_end_keeps_mail() {
    let env = TestEnv::new();
    let (mail, _) = env.enqueue("Keep until resume");
    assert!(env.hook("session_end.json").stdout.is_empty());
    assert!(env.target().ended);
    assert!(env.hook("stop.json").stdout.is_empty());
    assert!(env.target().ended);
    assert_eq!(env.events().len(), 1);
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap()[0].id, mail.id);
}

#[test]
fn session_start_resumes_and_hands_over_mail() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let mut old = env.target();
    old.pid = u32::MAX;
    old.start = u64::MAX;
    env.store().register(&old).unwrap();
    env.hook("session_end.json");
    let items = vec![env.enqueue("Resumed request")];
    let output = json_line(&env.hook("session_start.json"));
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
    assert_eq!(after_intro(&output), envelope::batch(&items));
    let resumed = env.target();
    assert!(!resumed.ended);
    assert_ne!(resumed.pid, old.pid);
    assert_ne!(resumed.start, old.start);
    assert_eq!(resumed.started_at, old.started_at);
}

#[test]
fn project_uses_git_toplevel_basename() {
    let env = TestEnv::new();
    // A minimal Git directory avoids modifying repository history in tests.
    let git = env.cwd().join(".git");
    for directory in ["objects", "refs"] {
        fs::create_dir_all(git.join(directory)).unwrap();
    }
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let nested = env.cwd().join("nested");
    fs::create_dir(&nested).unwrap();
    let mut input = env.fixture("session_start.json");
    input["cwd"] = nested.to_str().unwrap().into();
    let output = env.run("SessionStart", &input.to_string());
    assert!(output.stderr.is_empty(), "{:?}", output);
    assert_eq!(env.target().project, "project");
    assert_eq!(env.target().cwd, nested);
}

#[test]
fn unknown_sender_gets_an_unknown_project() {
    let env = TestEnv::new();
    let (mail, mut sender) = env.enqueue("Orphaned sender");
    fs::remove_file(
        env.home()
            .join("sessions")
            .join(format!("{}.json", sender.sid)),
    )
    .unwrap();
    sender.project = "unknown".into();
    let output = json_line(&env.hook("stop.json"));
    assert_eq!(output["reason"], envelope::batch(&[(mail, sender)]));
}

#[test]
fn delivery_events_sweep_before_registration_or_delivery() {
    let env = TestEnv::new();
    for fixture in [
        "session_start.json",
        "user_prompt_submit.json",
        "stop.json",
        "stop_active.json",
    ] {
        let (mail, _) = env.enqueue(fixture);
        let store = env.store();
        store
            .claim(SID, Utc::now() - Duration::seconds(61))
            .unwrap();
        env.hook(fixture);
        assert!(env.events().iter().any(|event| {
            event.id == mail.id
                && event.state == MailState::Queued
                && event.at > DateTime::parse_from_rfc3339(&mail.sent).unwrap()
        }));
        let pending = store.claim(SID, Utc::now()).unwrap();
        if matches!(fixture, "stop_active.json" | "session_end.json") {
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].id, mail.id);
            store.confirm(SID, &[mail.id], Utc::now()).unwrap();
        } else {
            assert!(pending.is_empty());
        }
    }
}

#[test]
fn bad_input_never_blocks_or_delivers() {
    let env = TestEnv::new();
    env.enqueue("Preserve on error");
    let valid = env.fixture("stop.json");
    let mut inputs = vec!["not JSON\nmore text".into(), "[]".into()];
    for field in ["session_id", "cwd", "hook_event_name"] {
        let mut input = valid.clone();
        input.as_object_mut().unwrap().remove(field);
        inputs.push(input.to_string());
    }
    let mut mismatch = valid.clone();
    mismatch["hook_event_name"] = "SessionEnd".into();
    inputs.push(mismatch.to_string());
    let mut unsafe_sid = valid;
    unsafe_sid["session_id"] = "../escape".into();
    inputs.push(unsafe_sid.to_string());
    for input in inputs {
        let output = env.run("Stop", &input);
        assert!(output.stdout.is_empty());
        assert_eq!(String::from_utf8_lossy(&output.stderr).lines().count(), 1);
    }
    assert_eq!(env.events().len(), 1);
}

#[test]
fn unknown_fields_are_ignored_and_existing_registration_is_preserved() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let mut registered = env.target();
    let mut input = env.fixture("user_prompt_submit.json");
    input["future_field"] = "ignored".into();
    let output = env.run("UserPromptSubmit", &input.to_string());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    let updated = env.target();
    assert!(
        DateTime::parse_from_rfc3339(&updated.last_seen).unwrap()
            >= DateTime::parse_from_rfc3339(&registered.last_seen).unwrap()
    );
    registered.last_seen = updated.last_seen.clone();
    assert_eq!(updated, registered);
}

#[test]
fn store_failure_never_blocks() {
    let env = TestEnv::new();
    fs::remove_dir(env.home()).unwrap();
    fs::write(env.home(), "not a directory").unwrap();
    let input = env.fixture("stop.json");
    let output = env.run("Stop", &input.to_string());
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8_lossy(&output.stderr).lines().count(), 1);
}

#[test]
fn broken_stdout_requeues_without_confirming() {
    let env = TestEnv::new();
    let (mail, _) = env.enqueue("Retry when output works");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_muxrift"))
        .env_remove("CODEX_THREAD_ID")
        .args(["hook", "--tool", "claude", "--event", "Stop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Close the reader before sending stdin so output must fail deterministically.
    drop(child.stdout.take());
    child
        .stdin
        .take()
        .unwrap()
        .write_all(env.fixture("stop.json").to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr).lines().count(), 1);
    assert!(!env
        .events()
        .iter()
        .any(|event| event.state == MailState::Delivered));
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap()[0].id, mail.id);
}

#[test]
fn hook_argument_errors_exit_zero() {
    let env = TestEnv::new();
    for arguments in [
        vec![],
        vec!["--tool", "claude"],
        vec!["--tool", "other", "--event", "Stop"],
        vec!["--tool", "claude", "--event", "Unknown"],
        vec!["--tool", "claude", "--event"],
    ] {
        let output = env
            .command(cargo_bin_cmd!("muxrift"))
            .arg("hook")
            .args(arguments)
            .write_stdin(env.fixture("stop.json").to_string())
            .assert()
            .success()
            .get_output()
            .clone();
        assert!(output.stdout.is_empty());
        assert_eq!(String::from_utf8_lossy(&output.stderr).lines().count(), 1);
    }
}

#[test]
fn unset_muxrift_home_defaults_under_isolated_home() {
    let env = TestEnv::new();
    env.command(cargo_bin_cmd!("muxrift"))
        .env_remove("MUXRIFT_HOME")
        .args(["hook", "--tool", "claude", "--event", "SessionStart"])
        .write_stdin(env.fixture("session_start.json").to_string())
        .assert()
        .success()
        .stderr("");
    let store = Store::open(&env.root.path().join("HOME/.local/share/muxrift")).unwrap();
    assert_eq!(store.sessions().unwrap()[0].sid, SID);
}

#[test]
fn every_hook_refreshes_last_seen() {
    for fixture in [
        "session_start.json",
        "user_prompt_submit.json",
        "stop.json",
        "stop_active.json",
        "session_end.json",
    ] {
        let env = TestEnv::new();
        env.hook("session_start.json");
        let path = env.home().join("sessions").join(format!("{SID}.json"));
        let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let started = row["started_at"].clone();
        row["last_seen"] = "2000-01-01T00:00:00Z".into();
        fs::write(&path, row.to_string()).unwrap();
        let before = Utc::now();
        env.hook(fixture);
        let after = Utc::now();
        let row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let seen = chrono::DateTime::parse_from_rfc3339(
            row["last_seen"].as_str().expect("RFC3339 last_seen"),
        )
        .unwrap()
        .with_timezone(&Utc);
        assert!(seen >= before && seen <= after, "{fixture}: {row}");
        assert_eq!(row["started_at"], started);
    }
}

#[test]
fn claude_hook_batches_stay_below_the_context_limit_and_release_the_tail() {
    for fixture in ["session_start.json", "user_prompt_submit.json", "stop.json"] {
        let env = TestEnv::new();
        let items = [
            env.enqueue(&"é".repeat(3800)),
            env.enqueue(&"x".repeat(3800)),
            env.enqueue(&"y".repeat(900)),
            env.enqueue("Last"),
        ];
        let output = json_line(&env.hook(fixture));
        let text = match fixture {
            "stop.json" => output["reason"].as_str().unwrap().to_owned(),
            "session_start.json" => {
                // Claude Code shows only a preview of hook output over 10,000 characters.
                assert!(output.to_string().chars().count() < 10_000);
                after_intro(&output)
            }
            _ => output["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_owned(),
        };
        assert!(
            text.chars().count() < 9000,
            "{fixture}: {} characters",
            text.chars().count()
        );
        assert_eq!(text, envelope::batch(&items[..2]));
        let delivered: Vec<_> = env
            .events()
            .into_iter()
            .filter(|e| e.state == MailState::Delivered)
            .map(|e| e.id)
            .collect();
        assert_eq!(
            delivered,
            items[..2]
                .iter()
                .map(|(m, _)| m.id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(env.store().pending_count(SID).unwrap(), 2);
        let next = json_line(&env.hook("stop.json"));
        assert_eq!(next["reason"], envelope::batch(&items[2..]));
        assert_eq!(env.store().pending_count(SID).unwrap(), 0);
    }
}

#[test]
fn session_end_marks_ended_without_sweeping_the_store() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    env.enqueue("Leave stale claims for a later boundary");
    env.store()
        .claim(SID, Utc::now() - Duration::seconds(61))
        .unwrap();
    let before = env.events().len();
    assert!(env.hook("session_end.json").stdout.is_empty());
    assert!(env.target().ended);
    assert_eq!(env.events().len(), before);
    assert!(env.store().claim(SID, Utc::now()).unwrap().is_empty());
}

#[test]
fn claude_hooks_hand_over_an_oversized_first_mail_alone() {
    for fixture in ["session_start.json", "user_prompt_submit.json", "stop.json"] {
        let env = TestEnv::new();
        let first = env.enqueue(&format!("Legacy{}", "\n".repeat(3999)));
        let second = env.enqueue("Next mail");
        assert!(
            envelope::batch(std::slice::from_ref(&first))
                .chars()
                .count()
                >= 9000
        );
        let output = env.hook(fixture);
        assert!(
            !output.stdout.is_empty(),
            "{fixture}: oversized first mail was deferred"
        );
        let output = json_line(&output);
        let text = match fixture {
            "stop.json" => output["reason"].as_str().unwrap().to_owned(),
            "session_start.json" => after_intro(&output),
            _ => output["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_owned(),
        };
        assert_eq!(text, envelope::batch(std::slice::from_ref(&first)));
        let delivered: Vec<_> = env
            .events()
            .into_iter()
            .filter(|event| event.state == MailState::Delivered)
            .map(|event| event.id)
            .collect();
        assert_eq!(delivered, vec![first.0.id]);
        assert_eq!(env.store().pending_count(SID).unwrap(), 1);
        let next = json_line(&env.hook("stop.json"));
        assert_eq!(next["reason"], envelope::batch(&[second]));
        assert_eq!(env.store().pending_count(SID).unwrap(), 0);
    }
}

#[test]
fn only_a_persons_prompt_resets_the_wake_count() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    for prompt in [
        Some("<task-notification>done"),
        Some("a typed prompt"),
        None,
    ] {
        let path = env.home().join("sessions").join(format!("{SID}.json"));
        let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        row["wake_count"] = 10.into();
        fs::write(&path, row.to_string()).unwrap();
        let mut input = env.fixture("user_prompt_submit.json");
        input.as_object_mut().unwrap().remove("prompt");
        if let Some(prompt) = prompt {
            input["prompt"] = prompt.into();
        }
        let output = env.run("UserPromptSubmit", &input.to_string());
        assert!(output.stderr.is_empty());
        let saved: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            saved["wake_count"],
            if prompt.is_some_and(|p| p.starts_with("<task-notification>")) {
                10
            } else {
                0
            }
        );
    }
}

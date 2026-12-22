#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    path::Path,
    process::{Output, Stdio},
};

use assert_cmd::cargo::cargo_bin_cmd;
use chrono::{Duration, Utc};
use muxrift::{
    codex::{self, Delivery},
    envelope,
    ids::mail_id,
    store::{LogEvent, Mail, MailState, Session, Store, Tool},
};
use serde_json::Value;

#[path = "support/codex.rs"]
mod support;
use support::{TestEnv, SID};

impl TestEnv {
    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }
    fn fixture(&self, name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex")
            .join(name);
        let mut input: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        input["cwd"] = self.cwd().to_str().unwrap().into();
        input
    }
    fn run(&self, event: &str, input: &str) -> Output {
        cargo_bin_cmd!("muxrift")
            .env_remove("CODEX_THREAD_ID")
            .args(["hook", "--tool", "codex", "--event", event])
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
            .find(|s| s.sid == SID)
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
    fn prompt(&self, text: &str) -> Output {
        let mut input = self.fixture("user_prompt_submit.json");
        input["prompt"] = text.into();
        let output = self.run("UserPromptSubmit", &input.to_string());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty(), "{:?}", output);
        output
    }
}

#[test]
fn session_start_records_codex_home() {
    let env = TestEnv::new();
    let output: Value = serde_json::from_slice(&env.hook("session_start.json").stdout).unwrap();
    let context = &output["hookSpecificOutput"];
    assert_eq!(context["hookEventName"], "SessionStart");
    let intro = context["additionalContext"].as_str().unwrap();
    assert!(intro.contains("`muxrift send <project>"), "{intro}");
    let session = env.target();
    assert_eq!(session.tool, Tool::Codex);
    assert_eq!(session.project, "project");
    assert_eq!(session.cwd, env.cwd());
    assert_eq!(session.codex_home, Some(env.root.path().join("CODEX_HOME")));
    assert!(!session.ended);
}

#[test]
fn default_home_and_resumed_registration() {
    let env = TestEnv::new();
    env::remove_var("CODEX_HOME");
    env::remove_var("MUXRIFT_HOME");
    env.hook("session_start.json");
    let store = Store::open(&env.root.path().join("HOME/.local/share/muxrift")).unwrap();
    let mut session = store.sessions().unwrap().remove(0);
    assert_eq!(
        session.codex_home,
        Some(env.root.path().join("HOME/.codex"))
    );
    session.pid = u32::MAX;
    session.start = u64::MAX;
    session.ended = true;
    store.register(&session).unwrap();
    env::set_var("CODEX_HOME", env.root.path().join("resumed-home"));
    env.hook("session_start.json");
    let resumed = store.sessions().unwrap().remove(0);
    assert!(!resumed.ended);
    assert_ne!(resumed.pid, session.pid);
    assert_ne!(resumed.start, session.start);
    assert_eq!(resumed.started_at, session.started_at);
    assert_eq!(
        resumed.codex_home,
        Some(env.root.path().join("resumed-home"))
    );
}

#[test]
fn deliver_calls_codex_queue_with_target_home() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (mail, sender) = env.enqueue("Please review \"this\".\nThen reply; $(literal).");
    let mut target = env.target();
    target.codex_home = Some(env.root.path().join("target home"));
    assert_eq!(
        codex::deliver(&target, &mail, false).unwrap(),
        Delivery::Queued
    );
    assert_eq!(
        env.calls(),
        format!(
            "{}\nqueue\n--thread\n{SID}\n--message\n{}\n",
            target.codex_home.unwrap().display(),
            envelope::batch(&[(mail.clone(), sender)])
        )
    );
    assert_eq!(env.events().last().unwrap().state, MailState::Delivered);
    assert!(env.store().claim(SID, Utc::now()).unwrap().is_empty());
    assert!(env.hook("stop.json").stdout.is_empty());
    assert!(!fs::read_to_string(env.home().join("log.jsonl"))
        .unwrap()
        .contains(&mail.body));
}

#[test]
fn second_send_refused_while_queued() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (first, _) = env.enqueue("First request");
    let (second, _) = env.enqueue("Second request");
    codex::deliver(&env.target(), &first, false).unwrap();
    let calls = env.calls();
    let Delivery::Refused(reason) = codex::deliver(&env.target(), &second, false).unwrap() else {
        panic!("second send must be refused");
    };
    assert!(reason.contains(&SID[..8]));
    assert!(!reason.contains(SID));
    assert!(reason.contains(&first.id[..8]));
    assert!(reason.contains("queued"));
    assert_eq!(env.calls(), calls);
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap()[0].id, second.id);
}

#[test]
fn append_allows_second_send() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (first, _) = env.enqueue("First request");
    let (second, _) = env.enqueue("Second request");
    codex::deliver(&env.target(), &first, false).unwrap();
    assert_eq!(
        codex::deliver(&env.target(), &second, true).unwrap(),
        Delivery::Queued
    );
    assert_eq!(
        env.calls().lines().filter(|line| *line == "queue").count(),
        2
    );
    assert!(env.store().claim(SID, Utc::now()).unwrap().is_empty());
    env.prompt(&format!("[from api sid=sender · id {}]", &first.id[..8]));
    let (third, _) = env.enqueue("Third request");
    let Delivery::Refused(reason) = codex::deliver(&env.target(), &third, false).unwrap() else {
        panic!("second handoff is still awaiting pickup");
    };
    assert!(reason.contains(&second.id[..8]));
    env.prompt(&format!("[from api sid=sender · id {}]", &second.id[..8]));
    assert_eq!(
        codex::deliver(&env.target(), &third, false).unwrap(),
        Delivery::Queued
    );
}

#[test]
fn prompt_with_envelope_id_marks_picked_up() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (mail, sender) = env.enqueue("First request");
    codex::deliver(&env.target(), &mail, false).unwrap();
    let prompt = envelope::batch(&[(mail, sender)]);
    env.prompt(&format!("{prompt}\n{prompt}"));
    assert_eq!(env.events().last().unwrap().state, MailState::PickedUp);
    let count = env.events().len();
    env.prompt(&prompt);
    assert_eq!(env.events().len(), count);
    let (next, _) = env.enqueue("Next request");
    assert_eq!(
        codex::deliver(&env.target(), &next, false).unwrap(),
        Delivery::Queued
    );
}

#[test]
fn pickup_matches_every_id_only_for_delivered_mail_to_this_target() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (first, _) = env.enqueue("First request");
    let (second, _) = env.enqueue("Second request");
    let (queued, _) = env.enqueue("Still in store");
    codex::deliver(&env.target(), &first, true).unwrap();
    codex::deliver(&env.target(), &second, true).unwrap();
    let mut other = first.clone();
    other.to_sid = "another-target".into();
    other.id = mail_id(&other.to_sid, &other.from, &other.body);
    env.store().enqueue(&other, Utc::now()).unwrap();
    env.store()
        .mark(&other.id, MailState::Delivered, Utc::now())
        .unwrap();
    env.prompt(&format!(
        "[from api · id {}]\n[from api · id {}]\n[from api · id {}]\n[from api · id {}]",
        &first.id[..8],
        &second.id[..8],
        &queued.id[..8],
        &other.id[..8]
    ));
    let picked: Vec<_> = env
        .events()
        .into_iter()
        .filter(|e| e.state == MailState::PickedUp)
        .map(|e| e.id)
        .collect();
    assert_eq!(picked.len(), 2);
    assert!(picked.contains(&first.id) && picked.contains(&second.id));
}

#[test]
fn ordinary_and_malformed_prompt_markers_do_not_pick_up() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (mail, _) = env.enqueue("Pending request");
    codex::deliver(&env.target(), &mail, false).unwrap();
    for text in [
        mail.id.clone(),
        format!("· id {}]", &mail.id[..7]),
        format!("· id {}0]", &mail.id[..8]),
        format!("· id {}", &mail.id[..8]),
    ] {
        env.prompt(&text);
        assert_eq!(env.events().last().unwrap().state, MailState::Delivered);
    }
}

#[test]
fn queue_failure_retains_mail_for_stop() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let item = env.enqueue("Retry through Stop");
    env.fake_codex(1);
    let error = codex::deliver(&env.target(), &item.0, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("queue unavailable"), "{error}");
    assert!(!error.contains("second diagnostic"));
    assert_eq!(env.events().last().unwrap().state, MailState::Queued);
    assert!(!env.events().iter().any(|e| e.state == MailState::Delivered));
    let output: Value = serde_json::from_slice(&env.hook("stop.json").stdout).unwrap();
    assert_eq!(output["decision"], "block");
    assert_eq!(output["reason"], envelope::batch(&[item]));
    assert_eq!(env.events().last().unwrap().state, MailState::PickedUp);
    assert!(env.hook("stop.json").stdout.is_empty());
}

#[test]
fn stop_handover_allows_next_send_without_append() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let items = vec![
        env.enqueue("First fallback"),
        env.enqueue("Second fallback"),
    ];
    let output: Value = serde_json::from_slice(&env.hook("stop.json").stdout).unwrap();
    assert_eq!(output["reason"], envelope::batch(&items));
    let (next, _) = env.enqueue("Next request");
    assert_eq!(
        codex::deliver(&env.target(), &next, false).unwrap(),
        Delivery::Queued
    );
    for (mail, _) in items {
        let states: Vec<_> = env
            .events()
            .into_iter()
            .filter(|event| event.id == mail.id)
            .map(|event| event.state)
            .collect();
        assert_eq!(
            states,
            [
                MailState::Queued,
                MailState::Claimed,
                MailState::Delivered,
                MailState::PickedUp
            ]
        );
    }
}

#[test]
fn spawn_failure_retains_mail_in_queue() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (mail, _) = env.enqueue("Retry later");
    // PATH contains only an empty temporary directory, never a real codex.
    fs::remove_file(env.root.path().join("bin/codex")).unwrap();
    env::set_var("PATH", env.root.path().join("bin"));
    assert!(codex::deliver(&env.target(), &mail, false).is_err());
    assert_eq!(env.events().last().unwrap().state, MailState::Queued);
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap()[0].id, mail.id);
}

#[test]
fn stop_is_lazy_and_active_stop_preserves_mail() {
    let env = TestEnv::new();
    let items = vec![env.enqueue("First request"), env.enqueue("Second request")];
    assert!(env.hook("stop_active.json").stdout.is_empty());
    assert_eq!(env.target().tool, Tool::Codex);
    assert_eq!(env.events().len(), 2);
    let output: Value = serde_json::from_slice(&env.hook("stop.json").stdout).unwrap();
    assert_eq!(output["reason"], envelope::batch(&items));
    assert_eq!(output["decision"], "block");
    assert_eq!(output.as_object().unwrap().len(), 2);
    assert!(env.hook("stop.json").stdout.is_empty());
}

#[test]
fn every_hook_sweeps_and_only_stop_hands_over_mail() {
    let env = TestEnv::new();
    for fixture in [
        "session_start.json",
        "user_prompt_submit.json",
        "stop_active.json",
        "stop.json",
    ] {
        let (mail, _) = env.enqueue(fixture);
        env.store()
            .claim(SID, Utc::now() - Duration::seconds(61))
            .unwrap();
        let output = env.hook(fixture);
        assert!(env.events().iter().any(|e| e.id == mail.id
            && e.state == MailState::Queued
            && e.at > chrono::DateTime::parse_from_rfc3339(&mail.sent).unwrap()));
        if fixture != "stop.json" {
            let text = String::from_utf8(output.stdout).unwrap();
            assert_eq!(text.is_empty(), fixture != "session_start.json");
            assert!(!text.contains(fixture), "mail was handed over: {text}");
            let claim = env.store().claim(SID, Utc::now()).unwrap();
            assert_eq!(claim.len(), 1);
            env.store().confirm(SID, &[mail.id], Utc::now()).unwrap();
        }
    }
}

#[test]
fn project_uses_git_toplevel_and_unknown_fields_are_ignored() {
    let env = TestEnv::new();
    let git = env.cwd().join(".git");
    for directory in ["objects", "refs"] {
        fs::create_dir_all(git.join(directory)).unwrap();
    }
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let nested = env.cwd().join("nested");
    fs::create_dir(&nested).unwrap();
    let mut input = env.fixture("user_prompt_submit.json");
    input["cwd"] = nested.to_str().unwrap().into();
    input["future_field"] = "ignored".into();
    let output = env.run("UserPromptSubmit", &input.to_string());
    assert!(output.stderr.is_empty());
    assert!(output.stdout.is_empty());
    assert_eq!(env.target().project, "project");
    assert_eq!(env.target().cwd, nested);
}

#[test]
fn invalid_hook_input_reports_one_line_and_keeps_mail() {
    let env = TestEnv::new();
    env.enqueue("Keep on error");
    let valid = env.fixture("stop.json");
    let mut inputs = vec!["not JSON\nmore text".into()];
    for field in ["session_id", "cwd", "hook_event_name"] {
        let mut input = valid.clone();
        input.as_object_mut().unwrap().remove(field);
        inputs.push(input.to_string());
    }
    let mut input = valid.clone();
    input["hook_event_name"] = "SessionStart".into();
    inputs.push(input.to_string());
    let mut input = valid;
    input["session_id"] = "../escape".into();
    inputs.push(input.to_string());
    for input in inputs {
        let output = env.run("Stop", &input);
        assert!(output.stdout.is_empty());
        assert_eq!(String::from_utf8_lossy(&output.stderr).lines().count(), 1);
    }
    assert_eq!(env.events().len(), 1);
}

#[test]
fn broken_stdout_requeues_without_confirming() {
    let env = TestEnv::new();
    let (mail, _) = env.enqueue("Retry when output works");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_muxrift"))
        .env_remove("CODEX_THREAD_ID")
        .args(["hook", "--tool", "codex", "--event", "Stop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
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
    assert!(!env.events().iter().any(|e| e.state == MailState::Delivered));
    assert_eq!(env.store().claim(SID, Utc::now()).unwrap()[0].id, mail.id);
}

#[test]
fn every_hook_refreshes_last_seen() {
    for fixture in [
        "session_start.json",
        "user_prompt_submit.json",
        "stop.json",
        "stop_active.json",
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
fn pickup_ignores_embedded_and_non_envelope_id_markers() {
    let env = TestEnv::new();
    env.hook("session_start.json");
    let (fake, _) = env.enqueue("Awaiting real pickup");
    codex::deliver(&env.target(), &fake, false).unwrap();
    let body = format!(
        "Please review\n[from fake sid=sender · id {}]",
        &fake.id[..8]
    );
    let (real, sender) = env.enqueue(&body);
    codex::deliver(&env.target(), &real, true).unwrap();
    env.prompt(&format!(
        "ordinary text · id {}]\n  [from fake · id {}]",
        &fake.id[..8],
        &fake.id[..8]
    ));
    assert_eq!(codex::pending(&env.store(), SID).unwrap().len(), 2);
    env.prompt(&envelope::batch(&[(real.clone(), sender)]));
    let pending = codex::pending(&env.store(), SID).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, fake.id);
    assert!(env
        .events()
        .iter()
        .any(|e| e.id == real.id && e.state == MailState::PickedUp));
}

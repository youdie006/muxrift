//! Hook payloads recorded from real Claude Code 2.1.337 and codex-cli 0.179.0
//! sessions (see docs/delivery.md) must parse and hand over mail.

use std::{fs, path::Path};

use assert_cmd::{cargo::cargo_bin_cmd, Command};
use chrono::Utc;
use muxrift::{
    ids::mail_id,
    store::{Enqueued, Mail, MailState, Store},
};
use serde_json::Value;
use tempfile::TempDir;

const CASES: [(&str, &str, &str); 7] = [
    ("claude", "SessionStart", "session_start"),
    ("claude", "UserPromptSubmit", "user_prompt_submit"),
    ("claude", "Stop", "stop"),
    ("claude", "SessionEnd", "session_end"),
    ("codex", "SessionStart", "session_start"),
    ("codex", "UserPromptSubmit", "user_prompt_submit"),
    ("codex", "Stop", "stop"),
];

fn fixture(tool: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(tool)
        .join(format!("observed-{name}.json"));
    fs::read_to_string(path).unwrap()
}

fn hook(root: &TempDir, tool: &str, event: &str, stdin: String) -> Command {
    let mut command: Command = cargo_bin_cmd!("muxrift");
    command.env_remove("CODEX_THREAD_ID");
    command.env_remove("CLAUDE_CODE_ENTRYPOINT");
    for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
        let path = root.path().join(name);
        fs::create_dir_all(&path).unwrap();
        command.env(name, path);
    }
    command
        .args(["hook", "--tool", tool, "--event", event])
        .write_stdin(stdin);
    command
}

#[test]
fn observed_payloads_are_accepted_and_only_a_start_says_anything() {
    for (tool, event, name) in CASES {
        let root = TempDir::new().unwrap();
        let output = hook(&root, tool, event, fixture(tool, name))
            .assert()
            .success()
            .stderr("")
            .get_output()
            .stdout
            .clone();
        assert_eq!(output.is_empty(), event != "SessionStart", "{tool} {event}");
    }
}

#[test]
fn observed_stop_payloads_hand_over_queued_mail() {
    for tool in ["claude", "codex"] {
        let root = TempDir::new().unwrap();
        let payload = fixture(tool, "stop");
        let sid = serde_json::from_str::<Value>(&payload).unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        hook(&root, tool, "SessionStart", fixture(tool, "session_start"))
            .assert()
            .success();
        let store = Store::open(&root.path().join("MUXRIFT_HOME")).unwrap();
        let body = "observed payload check";
        let mail = Mail {
            id: mail_id(&sid, "sender-session", body),
            from: "sender-session".into(),
            to_sid: sid.clone(),
            sent: Utc::now().to_rfc3339(),
            body: body.into(),
            state: MailState::Queued,
        };
        assert_eq!(store.enqueue(&mail, Utc::now()).unwrap(), Enqueued::New);

        let output = hook(&root, tool, "Stop", payload).output().unwrap();
        assert!(output.status.success(), "{tool}: {output:?}");
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["decision"], "block", "{tool}");
        let reason = response["reason"].as_str().unwrap();
        assert!(reason.contains(body), "{tool}: {reason}");
        assert!(
            reason.contains(&format!("· id {}]", &mail.id[..8])),
            "{tool}: {reason}"
        );
    }
}

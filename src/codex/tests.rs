use std::{
    env, fs,
    fs::OpenOptions,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use chrono::Utc;

use super::{deliver, pickup};
use crate::{
    ids::mail_id,
    store::{Mail, MailState, Session, Store, Tool},
};

#[path = "../../tests/support/codex.rs"]
mod support;
use support::{TestEnv, SID};

#[test]
fn queue_timeout_requeues_reaps_child_and_releases_lock() {
    let env = TestEnv::new();
    assert_eq!(super::queue_timeout(), Duration::from_secs(30));
    env::set_var("MUXRIFT_TEST_CODEX_TIMEOUT_MS", "100");
    fs::write(
        env.root.path().join("bin/codex"),
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > \"$CODEX_RECORD\"\nexec sleep 5\n",
    )
    .unwrap();
    let store = env.store();
    let session = Session {
        sid: SID.into(),
        tool: Tool::Codex,
        project: "project".into(),
        cwd: env.cwd(),
        pid: 0,
        start: 0,
        codex_home: Some(env.root.path().join("CODEX_HOME")),
        started_at: Utc::now().to_rfc3339(),
        last_seen: String::new(),
        wake_count: 0,
        ended: false,
    };
    let mail = Mail {
        id: mail_id(SID, "sender", "Retry after timeout"),
        from: "sender".into(),
        to_sid: SID.into(),
        sent: Utc::now().to_rfc3339(),
        body: "Retry after timeout".into(),
        state: MailState::Queued,
    };
    store.register(&session).unwrap();
    store.enqueue(&mail, Utc::now()).unwrap();
    let started = Instant::now();
    let result = deliver(&session, &mail, false);
    assert!(result.is_err(), "expected a timeout error, got {result:?}");
    let error = result.unwrap_err().to_string();
    assert!(error.contains("timed out"), "{error}");
    assert!(error.contains(SID), "{error}");
    assert!(started.elapsed() < Duration::from_secs(2));

    let pid = fs::read_to_string(env.root.path().join("calls")).unwrap();
    assert!(!Command::new("kill")
        .args(["-0", pid.trim()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success());
    let events = store.log_events().unwrap();
    assert_eq!(events.last().unwrap().state, MailState::Queued);
    assert!(!events
        .iter()
        .any(|event| event.state == MailState::Delivered));
    assert_eq!(store.claim(SID, Utc::now()).unwrap()[0].id, mail.id);
    store.release(SID, &[mail.id], Utc::now()).unwrap();
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(env.home().join(format!("queue/{SID}.codex.lock")))
        .unwrap();
    lock.try_lock().expect("delivery lock must be released");
    drop(lock);
    pickup(&store, SID, "ordinary prompt after timeout").unwrap();
}

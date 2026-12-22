use std::{
    env,
    ffi::OsString,
    fs,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    thread,
};

use chrono::{DateTime, Duration, Utc};
use muxrift::{
    ids::mail_id,
    store::{Enqueued, LogEvent, Mail, MailState, Session, Store, Tool},
};
use serde_json::Value;
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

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
        Self {
            root,
            previous,
            _guard: guard,
        }
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("MUXRIFT_HOME")
    }
    fn store(&self) -> Store {
        Store::open(&self.home()).unwrap()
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

fn now() -> DateTime<Utc> {
    "2026-12-21T00:00:00Z".parse().unwrap()
}

fn mail(sid: &str, body: &str, sent: DateTime<Utc>) -> Mail {
    Mail {
        id: mail_id(sid, "sender", body),
        from: "sender".into(),
        to_sid: sid.into(),
        sent: sent.to_rfc3339(),
        body: body.into(),
        state: MailState::Queued,
    }
}

#[test]
fn enqueue_is_idempotent() {
    let env = TestEnv::new();
    let store = env.store();
    let first = mail("target", "hello", now());
    assert_eq!(store.enqueue(&first, now()).unwrap(), Enqueued::New);
    let mut retry = first.clone();
    retry.sent = (now() + Duration::seconds(1)).to_rfc3339();
    assert_eq!(
        store.enqueue(&retry, now()).unwrap(),
        Enqueued::Duplicate(first.id.clone())
    );
    assert_eq!(store.claim("target", now()).unwrap().len(), 1);
    assert_eq!(
        store.enqueue(&retry, now()).unwrap(),
        Enqueued::Duplicate(first.id)
    );
    assert_eq!(
        store
            .enqueue(&mail("other", "hello", now()), now())
            .unwrap(),
        Enqueued::New
    );
}

#[test]
fn claim_then_confirm_delivers_once() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "deliver me", now());
    store.enqueue(&item, now()).unwrap();
    let mut claimed = item.clone();
    claimed.state = MailState::Claimed;
    assert_eq!(store.claim("target", now()).unwrap(), vec![claimed]);
    let path = env
        .home()
        .join(format!("claims/target-{}.jsonl", now().timestamp_millis()));
    assert!(path.exists());
    store
        .confirm("target", std::slice::from_ref(&item.id), now())
        .unwrap();
    store
        .confirm("target", std::slice::from_ref(&item.id), now())
        .unwrap();
    assert!(!path.exists());
    assert!(env.store().claim("target", now()).unwrap().is_empty());
    assert_eq!(
        env.events()
            .iter()
            .filter(|e| e.state == MailState::Delivered)
            .count(),
        1
    );
}

#[test]
fn unconfirmed_claim_returns_after_60s() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target-with-dashes", "recover", now());
    store.enqueue(&item, now()).unwrap();
    assert_eq!(store.claim(&item.to_sid, now()).unwrap().len(), 1);
    store.sweep(now() + Duration::seconds(59)).unwrap();
    assert!(store
        .claim(&item.to_sid, now() + Duration::seconds(59))
        .unwrap()
        .is_empty());
    let later = now() + Duration::seconds(61);
    env.store().sweep(later).unwrap();
    let recovered = store.claim(&item.to_sid, later).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, item.id);
    assert!(!env.events().iter().any(|e| e.state == MailState::Delivered));
}

#[test]
fn sweep_requeues_an_interrupted_transfer_once() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "interrupted sweep", now());
    store.enqueue(&item, now()).unwrap();
    store.claim("target", now()).unwrap();
    // Crash after persisting the queue copy, before removing the stale claim.
    fs::write(
        env.home().join("queue/target.jsonl"),
        format!("{}\n", serde_json::to_string(&item).unwrap()),
    )
    .unwrap();
    let later = now() + Duration::seconds(61);
    env.store().sweep(later).unwrap();
    assert_eq!(
        fs::read_to_string(env.home().join("queue/target.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(store.claim("target", later).unwrap().len(), 1);
    for _ in 0..2 {
        store
            .confirm("target", std::slice::from_ref(&item.id), later)
            .unwrap();
    }
    store.sweep(later + Duration::seconds(61)).unwrap();
    assert!(store
        .claim("target", later + Duration::seconds(61))
        .unwrap()
        .is_empty());
    assert_eq!(
        env.events()
            .iter()
            .filter(|event| event.state == MailState::Delivered)
            .count(),
        1
    );
}

#[test]
fn release_requeues_an_interrupted_transfer_once() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "interrupted release", now());
    let other = mail("target", "still claimed", now());
    for item in [&item, &other] {
        store.enqueue(item, now()).unwrap();
    }
    store.claim("target", now()).unwrap();
    fs::write(
        env.home().join("queue/target.jsonl"),
        format!("{}\n", serde_json::to_string(&item).unwrap()),
    )
    .unwrap();
    store
        .release("target", std::slice::from_ref(&item.id), now())
        .unwrap();
    let later = now() + Duration::milliseconds(1);
    let batch = store.claim("target", later).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].id, item.id);
    store
        .confirm("target", std::slice::from_ref(&item.id), later)
        .unwrap();
    store.sweep(now() + Duration::seconds(61)).unwrap();
    let batch = store
        .claim("target", now() + Duration::seconds(61))
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].id, other.id);
}

#[test]
fn claim_removes_interrupted_requeue_shadows_before_delivery() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "interrupted requeue", now());
    store.enqueue(&item, now()).unwrap();
    store.claim("target", now()).unwrap();
    fs::write(
        env.home().join("queue/target.jsonl"),
        format!("{}\n", serde_json::to_string(&item).unwrap()),
    )
    .unwrap();
    let later = now() + Duration::milliseconds(1);
    assert_eq!(env.store().claim("target", later).unwrap().len(), 1);
    // The old claim must be gone before another worker receives the queue copy.
    assert!(!env
        .home()
        .join(format!("claims/target-{}.jsonl", now().timestamp_millis()))
        .exists());
    store
        .confirm("target", std::slice::from_ref(&item.id), later)
        .unwrap();
    store.sweep(now() + Duration::seconds(61)).unwrap();
    assert!(store
        .claim("target", now() + Duration::seconds(61))
        .unwrap()
        .is_empty());
    assert_eq!(
        env.events()
            .iter()
            .filter(|event| event.state == MailState::Delivered)
            .count(),
        1
    );
}

#[test]
fn confirm_preserves_claimed_mail_past_expiry() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "already handed over", now());
    store.enqueue(&item, now()).unwrap();
    store.claim("target", now()).unwrap();
    let later = now() + Duration::days(7);
    store
        .confirm("target", std::slice::from_ref(&item.id), later)
        .unwrap();
    assert!(env
        .events()
        .iter()
        .any(|event| event.id == item.id && event.state == MailState::Delivered));
    assert!(!env
        .events()
        .iter()
        .any(|event| matches!(event.state, MailState::Expired | MailState::Dropped)));
}

#[test]
fn release_preserves_claimed_mail_past_expiry() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "return to queue", now());
    store.enqueue(&item, now()).unwrap();
    store.claim("target", now()).unwrap();
    store
        .release(
            "target",
            std::slice::from_ref(&item.id),
            now() + Duration::days(7),
        )
        .unwrap();
    let queue = fs::read_to_string(env.home().join("queue/target.jsonl")).unwrap_or_default();
    assert_eq!(queue.lines().count(), 1);
    let queued: Mail = serde_json::from_str(queue.trim()).unwrap();
    assert_eq!(queued.id, item.id);
    assert_eq!(queued.state, MailState::Queued);
    assert!(!env
        .events()
        .iter()
        .any(|event| matches!(event.state, MailState::Expired | MailState::Dropped)));
}

#[test]
fn retention_drops_oldest_past_100() {
    let env = TestEnv::new();
    let store = env.store();
    // Enqueue the oldest last: retention uses sent time, not append order.
    for i in (0..101).rev() {
        store
            .enqueue(
                &mail(
                    "target",
                    &format!("message {i}"),
                    now() + Duration::seconds(i),
                ),
                now() + Duration::minutes(2),
            )
            .unwrap();
    }
    let batch = store.claim("target", now() + Duration::minutes(2)).unwrap();
    assert_eq!(batch.len(), 100);
    let oldest = mail_id("target", "sender", "message 0");
    assert!(batch.iter().all(|m| m.id != oldest));
    assert!(env
        .events()
        .iter()
        .any(|e| e.id == oldest && e.state == MailState::Dropped));
}

#[test]
fn mail_expires_after_7_days() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "expires", now());
    store.enqueue(&item, now()).unwrap();
    assert!(store
        .claim("target", now() + Duration::days(7))
        .unwrap()
        .is_empty());
    assert!(env
        .events()
        .iter()
        .any(|e| e.id == item.id && e.state == MailState::Expired));
    assert_eq!(
        store.enqueue(&item, now() + Duration::days(8)).unwrap(),
        Enqueued::New
    );
    assert!(store
        .claim("target", now() + Duration::days(8))
        .unwrap()
        .is_empty());
    assert_eq!(
        env.events()
            .iter()
            .filter(|e| e.state == MailState::Expired)
            .count(),
        2
    );
}

#[test]
fn enqueue_expires_existing_mail_and_sweep_never_revives_expired_claims() {
    let env = TestEnv::new();
    let store = env.store();
    let old = mail("target", "old", now());
    store.enqueue(&old, now()).unwrap();
    let later = now() + Duration::days(7);
    let fresh = mail("target", "fresh", later);
    store.enqueue(&fresh, later).unwrap();
    assert_eq!(store.claim("target", later).unwrap().len(), 1);
    store.sweep(later + Duration::days(7)).unwrap();
    assert!(store
        .claim("target", later + Duration::days(7))
        .unwrap()
        .is_empty());
    store
        .confirm("target", &[fresh.id], later + Duration::days(7))
        .unwrap();
    assert_eq!(
        env.events()
            .iter()
            .filter(|e| e.state == MailState::Expired)
            .count(),
        2
    );
    assert!(!env.events().iter().any(|e| e.state == MailState::Delivered));
}

#[test]
fn log_has_no_bodies() {
    let env = TestEnv::new();
    let store = env.store();
    let item = mail("target", "private body\nwith unicode: café", now());
    store.enqueue(&item, now()).unwrap();
    store.claim("target", now()).unwrap();
    store
        .confirm("target", std::slice::from_ref(&item.id), now())
        .unwrap();
    store.mark(&item.id, MailState::PickedUp, now()).unwrap();
    let text = fs::read_to_string(env.home().join("log.jsonl")).unwrap();
    assert!(text.contains(&item.id));
    assert!(!text.contains("private body"));
    for line in text.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        let mut keys: Vec<_> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(keys, ["at", "from", "id", "state", "to"]);
        assert_eq!(
            value["at"]
                .as_str()
                .unwrap()
                .parse::<DateTime<Utc>>()
                .unwrap(),
            now()
        );
    }
    assert_eq!(env.events().last().unwrap().state, MailState::PickedUp);
    assert!(store.mark("missing", MailState::PickedUp, now()).is_err());
}

#[test]
fn sessions_persist_and_end_without_losing_metadata() {
    let env = TestEnv::new();
    let store = env.store();
    let session = Session {
        sid: "session-1".into(),
        tool: Tool::Codex,
        project: "muxrift".into(),
        cwd: env.root.path().join("project"),
        pid: 123,
        start: 456,
        codex_home: Some(env.root.path().join("CODEX_HOME")),
        started_at: now().to_rfc3339(),
        last_seen: String::new(),
        wake_count: 0,
        ended: false,
    };
    store.register(&session).unwrap();
    assert_eq!(env.store().sessions().unwrap(), vec![session.clone()]);
    let json: Value =
        serde_json::from_slice(&fs::read(env.home().join("sessions/session-1.json")).unwrap())
            .unwrap();
    assert_eq!(json["tool"], "codex");
    assert_eq!(serde_json::to_string(&Tool::Claude).unwrap(), "\"claude\"");
    store.end(&session.sid).unwrap();
    assert_eq!(
        env.store().sessions().unwrap(),
        vec![Session {
            ended: true,
            ..session
        }]
    );
    assert!(store.end("missing").is_err());
}

#[test]
fn touch_preserves_metadata_and_leaves_removed_sessions_absent() {
    let env = TestEnv::new();
    let store = env.store();
    let mut session = Session {
        sid: "touch-target".into(),
        tool: Tool::Codex,
        project: "project".into(),
        cwd: env.root.path().join("project"),
        pid: 123,
        start: 456,
        codex_home: Some(env.root.path().join("CODEX_HOME")),
        started_at: now().to_rfc3339(),
        last_seen: String::new(),
        wake_count: 0,
        ended: false,
    };
    store.register(&session).unwrap();
    store.end(&session.sid).unwrap();
    let later = now() + Duration::seconds(5);
    store.touch(&session.sid, later).unwrap();
    session.ended = true;
    session.last_seen = later.to_rfc3339();
    assert_eq!(store.sessions().unwrap(), vec![session.clone()]);
    store.remove_session(&session.sid).unwrap();
    store.touch(&session.sid, later).unwrap();
    assert!(store.sessions().unwrap().is_empty());
    assert!(store.touch("../unsafe", later).is_err());
}

#[test]
fn release_and_partial_confirm_preserve_new_mail_and_other_claims() {
    let env = TestEnv::new();
    let store = env.store();
    let first = mail("target", "first", now());
    let second = mail("target", "second", now());
    for item in [&first, &second] {
        store.enqueue(item, now()).unwrap();
    }
    assert_eq!(store.claim("target", now()).unwrap().len(), 2);
    let later = now() + Duration::seconds(1);
    let third = mail("target", "third", later);
    store.enqueue(&third, later).unwrap();
    store
        .confirm("target", std::slice::from_ref(&first.id), later)
        .unwrap();
    store
        .release("target", std::slice::from_ref(&second.id), later)
        .unwrap();
    store
        .release("target", std::slice::from_ref(&second.id), later)
        .unwrap();
    let batch = store.claim("target", later).unwrap();
    assert_eq!(batch.len(), 2);
    assert!(batch.iter().any(|m| m.id == second.id));
    assert!(batch.iter().any(|m| m.id == third.id));
    assert!(store.claim("other", later).unwrap().is_empty());
}

#[test]
fn concurrent_enqueues_and_claims_do_not_lose_or_duplicate_mail() {
    let env = TestEnv::new();
    thread::scope(|scope| {
        for _ in 0..4 {
            let home = env.home();
            scope.spawn(move || {
                let store = Store::open(&home).unwrap();
                for i in 0..20 {
                    store
                        .enqueue(&mail("target", &format!("concurrent {i}"), now()), now())
                        .unwrap();
                }
            });
        }
    });
    let total = thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let home = env.home();
                scope.spawn(move || {
                    Store::open(&home)
                        .unwrap()
                        .claim("target", now())
                        .unwrap()
                        .len()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .sum::<usize>()
    });
    assert_eq!(total, 20);
}

#[test]
fn same_millisecond_claim_uses_the_next_free_millisecond() {
    let env = TestEnv::new();
    let store = env.store();
    store
        .enqueue(&mail("target", "first", now()), now())
        .unwrap();
    assert_eq!(store.claim("target", now()).unwrap().len(), 1);
    store
        .enqueue(&mail("target", "second", now()), now())
        .unwrap();
    assert_eq!(store.claim("target", now()).unwrap().len(), 1);
    store
        .enqueue(&mail("target", "third", now()), now())
        .unwrap();
    assert_eq!(store.claim("target", now()).unwrap().len(), 1);
    for (offset, body) in ["first", "second", "third"].into_iter().enumerate() {
        let path = env.home().join(format!(
            "claims/target-{}.jsonl",
            now().timestamp_millis() + offset as i64
        ));
        let batch: Mail = serde_json::from_str(fs::read_to_string(path).unwrap().trim()).unwrap();
        assert_eq!(batch.body, body);
    }
    store.sweep(now() + Duration::seconds(61)).unwrap();
    assert_eq!(
        store
            .claim("target", now() + Duration::seconds(61))
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn ids_are_stable_unambiguous_and_eight_hex_digits() {
    let _env = TestEnv::new();
    let id = mail_id("target", "sender", "hello");
    assert_eq!(id.len(), 8);
    assert!(id
        .bytes()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_eq!(id, mail_id("target", "sender", "hello"));
    assert_ne!(mail_id("ab", "c", "d"), mail_id("a", "bc", "d"));
    assert_ne!(id, mail_id("other", "sender", "hello"));
}

#[test]
fn invalid_paths_timestamps_and_corrupt_files_are_errors() {
    let env = TestEnv::new();
    let store = env.store();
    assert!(store.claim("../escape", now()).is_err());
    let mut item = mail("target", "bad time", now());
    item.sent = "not a timestamp".into();
    assert!(store.enqueue(&item, now()).is_err());
    fs::write(env.home().join("queue/target.jsonl"), "broken\n").unwrap();
    assert!(store.claim("target", now()).is_err());
    assert_eq!(
        fs::read_to_string(env.home().join("queue/target.jsonl")).unwrap(),
        "broken\n"
    );
}

#[test]
fn cap_preserves_claimed_mail_and_claim_enforces_retention_on_existing_files() {
    let env = TestEnv::new();
    let store = env.store();
    let items: Vec<_> = (0..101)
        .map(|i| {
            mail(
                "target",
                &format!("retained {i}"),
                now() + Duration::seconds(i),
            )
        })
        .collect();
    // A preexisting queue exercises the claim-time cap independently of enqueue.
    let bytes: String = items
        .iter()
        .map(|item| format!("{}\n", serde_json::to_string(item).unwrap()))
        .collect();
    fs::write(env.home().join("queue/target.jsonl"), bytes).unwrap();
    let later = now() + Duration::minutes(2);
    assert_eq!(store.claim("target", later).unwrap().len(), 100);
    store
        .enqueue(&mail("target", "newest", later), later)
        .unwrap();
    store
        .confirm("target", &[items[1].id.clone()], later)
        .unwrap();
    assert!(env
        .events()
        .iter()
        .any(|event| event.id == items[1].id && event.state == MailState::Delivered));
    assert!(!env.events().iter().any(|event| {
        event.id == items[1].id && matches!(event.state, MailState::Dropped | MailState::Expired)
    }));
    assert_eq!(
        env.events()
            .iter()
            .filter(|event| event.state == MailState::Dropped)
            .count(),
        2
    );
    store.sweep(later + Duration::seconds(61)).unwrap();
    assert_eq!(
        store
            .claim("target", later + Duration::seconds(61))
            .unwrap()
            .len(),
        99
    );
}

#[cfg(unix)]
#[test]
fn store_creates_private_directories() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    let parent = env.home().join("new-parent");
    let home = parent.join("store");
    Store::open(&home).unwrap();
    for path in [
        parent,
        home.clone(),
        home.join("sessions"),
        home.join("queue"),
        home.join("claims"),
    ] {
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700,
            "{}",
            path.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn store_creates_private_files_through_mail_and_session_lifecycles() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    let store = env.store();
    store
        .register(&Session {
            sid: "target".into(),
            tool: Tool::Codex,
            project: "muxrift".into(),
            cwd: env.root.path().join("project"),
            pid: 123,
            start: 456,
            codex_home: None,
            started_at: now().to_rfc3339(),
            last_seen: String::new(),
            wake_count: 0,
            ended: false,
        })
        .unwrap();
    store.end("target").unwrap();
    let first = mail("target", "first", now());
    for item in [&first, &mail("target", "second", now())] {
        store.enqueue(item, now()).unwrap();
    }
    store.claim("target", now()).unwrap();
    store
        .release("target", std::slice::from_ref(&first.id), now())
        .unwrap();
    let claim = format!("claims/target-{}.jsonl", now().timestamp_millis());
    for name in [
        "sessions/target.json",
        "sessions/lock",
        "queue/target.jsonl",
        "queue/target.lock",
        "log.jsonl",
        "log.lock",
        &claim,
    ] {
        assert_eq!(
            fs::metadata(env.home().join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "{name}"
        );
    }
}

#[test]
fn sweep_at_60s_preserves_newer_claims_and_mail_queued_during_delivery() {
    let env = TestEnv::new();
    let store = env.store();
    store
        .enqueue(&mail("target", "old claim", now()), now())
        .unwrap();
    store.claim("target", now()).unwrap();
    let later = now() + Duration::seconds(1);
    store
        .enqueue(&mail("target", "new claim", later), later)
        .unwrap();
    store.claim("target", later).unwrap();
    store
        .enqueue(&mail("target", "still queued", later), later)
        .unwrap();
    let sweep_at = now() + Duration::seconds(60);
    store.sweep(sweep_at).unwrap();
    let batch = store.claim("target", sweep_at).unwrap();
    assert_eq!(batch.len(), 2);
    assert!(batch.iter().any(|item| item.body == "old claim"));
    assert!(batch.iter().any(|item| item.body == "still queued"));
    store.sweep(sweep_at + Duration::seconds(1)).unwrap();
    let batch = store
        .claim("target", sweep_at + Duration::seconds(1))
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].body, "new claim");
}

#[test]
fn old_session_json_defaults_wake_count_and_register_preserves_it() {
    let env = TestEnv::new();
    let store = env.store();
    let path = env.home().join("sessions/old.json");
    let mut row = serde_json::json!({"sid":"old", "tool":"claude", "project":"project", "cwd":"/tmp", "pid":0,"start":0,"codex_home":null,"started_at":"2026-12-22T00:00:00Z","ended":false});
    fs::write(&path, row.to_string()).unwrap();
    let old = store.sessions().unwrap().remove(0);
    assert_eq!(serde_json::to_value(&old).unwrap()["wake_count"], 0);
    row["wake_count"] = serde_json::json!(7);
    fs::write(&path, row.to_string()).unwrap();
    store.register(&old).unwrap();
    store.touch("old", now()).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["wake_count"], 7);
}

#[test]
fn sweep_removes_unused_watch_locks_but_keeps_live_locks() {
    let env = TestEnv::new();
    let store = env.store();
    let path = env.home().join("sessions/old.watch.lock");
    let file = fs::File::create(&path).unwrap();
    file.lock().unwrap();
    store.sweep(now()).unwrap();
    assert!(path.exists());
    drop(file);
    store.sweep(now()).unwrap();
    assert!(!path.exists());
}

#[test]
fn wake_updates_preserve_concurrent_registration_and_activity() {
    let env = TestEnv::new();
    let store = env.store();
    let row = serde_json::json!({"sid":"concurrent", "tool":"claude", "project":"project", "cwd":"/tmp", "pid":0,"start":0,"codex_home":null,"started_at":"2026-12-22T00:00:00Z","ended":false});
    let session: Session = serde_json::from_value(row).unwrap();
    store.register(&session).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..50 {
                store.record_wake(&session.sid).unwrap();
            }
        });
        scope.spawn(|| {
            for _ in 0..50 {
                store.register(&session).unwrap();
            }
        });
        scope.spawn(|| {
            for _ in 0..50 {
                store.touch(&session.sid, now()).unwrap();
            }
        });
    });
    let mut latest = store.session(&session.sid).unwrap().unwrap();
    latest.project = "updated".into();
    store.register(&latest).unwrap();
    store.touch(&session.sid, now()).unwrap();
    store.record_wake(&session.sid).unwrap();
    let latest = store.session(&session.sid).unwrap().unwrap();
    assert_eq!(latest.wake_count, 51);
    assert_eq!(latest.project, "updated");
    assert_eq!(latest.last_seen, now().to_rfc3339());
    store.reset_wakes(&session.sid).unwrap();
    assert_eq!(store.session(&session.sid).unwrap().unwrap().wake_count, 0);
}

#[test]
fn watch_lock_is_private_nonblocking_and_safe_during_cleanup() {
    let env = TestEnv::new();
    let store = env.store();
    assert!(!store.watching("live").unwrap());
    let lock = store.watch_lock("live").unwrap().unwrap();
    assert!(store.watching("live").unwrap());
    assert!(store.watch_lock("live").unwrap().is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(env.home().join("sessions/live.watch.lock"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    store.remove_session("live").unwrap();
    store.sweep(now()).unwrap();
    assert!(store.watching("live").unwrap());
    drop(lock);
    store.remove_session("live").unwrap();
    assert!(!env.home().join("sessions/live.watch.lock").exists());
    assert!(store.watch_lock("../unsafe").is_err());
}

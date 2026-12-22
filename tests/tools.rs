#![cfg(unix)]

use assert_cmd::{cargo::cargo_bin_cmd, Command};
use predicates::prelude::*;
use std::{
    ffi::OsString,
    fs,
    os::unix::{
        ffi::OsStringExt,
        fs::{symlink, PermissionsExt},
    },
    path::PathBuf,
    time::{Duration, Instant},
};
use tempfile::TempDir;

struct Env(TempDir);
impl Env {
    fn new() -> Self {
        let env = Self(TempDir::new().unwrap());
        fs::create_dir(env.path("bin")).unwrap();
        env
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }
    fn fake(&self, name: &str, script: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fn command(&self) -> Command {
        self.configure(cargo_bin_cmd!("muxrift"))
    }
    fn configure(&self, mut cmd: Command) -> Command {
        cmd.env("HOME", self.path("home"))
            .env("MUXRIFT_HOME", self.path("store"))
            .env("CLAUDE_CONFIG_DIR", self.path("claude"))
            .env("CODEX_HOME", self.path("codex"))
            .env("PATH", self.path("bin"))
            .env("ROOT", self.0.path());
        cmd
    }
    fn hooks(&self) {
        for name in ["claude", "codex", "sessionwiki", "swapdex"] {
            self.fake(
                &format!("bin/{name}"),
                "[ \"$1\" = --version ] && { echo 1.0.0; exit; }; exit 0",
            );
        }
        self.command().args(["install", "--yes"]).assert().success();
    }
    fn npm(&self) {
        self.fake(
            "bin/npm",
            r#"printf '%s\n' "$*" >> "$ROOT/calls"
case "$1" in
prefix) printf '%s/prefix\n' "$ROOT" ;;
view) echo 2.0.0 ;;
install) [ -n "$MISMATCH" ] || printf '2.0.0\n' > "$ROOT/version" ;;
esac"#,
        );
    }
    fn npm_tool(&self, name: &str, shim: bool) {
        let target = format!("prefix/lib/node_modules/@youdie006/{name}/bin/{name}");
        self.fake(
            &target,
            "if [ -f \"$ROOT/version\" ]; then /bin/cat \"$ROOT/version\"; else echo 1.0.0; fi",
        );
        fs::create_dir_all(self.path("prefix/bin")).unwrap();
        if shim {
            self.fake(
                &format!("prefix/bin/{name}"),
                "exec \"$ROOT/prefix/lib/node_modules/@youdie006/${0##*/}/bin/${0##*/}\" \"$@\"",
            );
        } else {
            symlink(self.path(&target), self.path(&format!("prefix/bin/{name}"))).unwrap();
        }
        symlink(
            self.path(&format!("prefix/bin/{name}")),
            self.path(&format!("bin/{name}")),
        )
        .unwrap();
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }
}

#[test]
fn pass_through_preserves_arguments_stdin_and_exit_code() {
    let env = Env::new();
    for (front, tool) in [
        ("wiki", "sessionwiki"),
        ("account", "swapdex"),
        ("pro", "prodex"),
    ] {
        env.fake(
            &format!("bin/{tool}"),
            "printf '%s\\0' \"$@\"; /bin/cat; echo diagnostic >&2; exit 23",
        );
        let args = [
            OsString::from("--help"),
            "--version".into(),
            "-h".into(),
            "--".into(),
            "two words".into(),
            OsString::from_vec(vec![0xff]),
        ];
        let mut expected = Vec::new();
        for arg in &args {
            expected.extend(arg.as_encoded_bytes());
            expected.push(0);
        }
        expected.extend(b"input\n");
        env.command()
            .arg(front)
            .args(args)
            .write_stdin("input\n")
            .assert()
            .code(23)
            .stdout(expected)
            .stderr("diagnostic\n");
    }
}

#[test]
fn missing_tool_names_install_command_and_exits_127() {
    let env = Env::new();
    for (front, tool) in [
        ("wiki", "sessionwiki"),
        ("account", "swapdex"),
        ("pro", "prodex"),
    ] {
        let output = env
            .command()
            .arg(front)
            .assert()
            .code(127)
            .get_output()
            .stderr
            .clone();
        let text = String::from_utf8(output).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains(&format!("npm install -g @youdie006/{tool}")));
        if tool == "prodex" {
            assert!(text.contains("ChatGPT Pro subscription"));
        }
    }
}

#[test]
fn help_lists_front_door_commands() {
    let env = Env::new();
    let mut assertion = env.command().arg("--help").assert().success();
    for text in [
        "Search and trace past sessions (sessionwiki)",
        "Switch Claude and Codex accounts (swapdex)",
        "Ask ChatGPT Pro (prodex, Pro subscribers)",
        "doctor",
        "update",
    ] {
        assertion = assertion.stdout(predicate::str::contains(text));
    }
}

#[test]
fn doctor_is_read_only_without_a_store() {
    let env = Env::new();
    env.command()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("0 live"))
        .stdout(predicate::str::contains("not on PATH"));
    assert!(!env.path("store").exists());
    assert!(!env.path("claude").exists());
    assert!(!env.path("codex").exists());
}

#[test]
fn doctor_reports_healthy_hooks_and_disabled_wakes() {
    let env = Env::new();
    env.hooks();
    env.command()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("ok   claude hooks"))
        .stdout(predicate::str::contains("ok   codex hooks"))
        .stdout(predicate::str::contains("ok   claude wakes"));
    env.command()
        .args(["install", "--no-wake", "--yes"])
        .assert()
        .success();
    env.command()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("waking is off"));
}

#[test]
fn doctor_detects_missing_wrong_binary_partial_wake_and_invalid_json() {
    for issue in ["missing", "binary", "wake", "fields", "invalid"] {
        let env = Env::new();
        env.hooks();
        let path = env.path("claude/settings.json");
        let mut text = fs::read_to_string(&path).unwrap();
        match issue {
            "missing" => text = "{}".into(),
            "binary" => {
                text = text.replace(
                    &std::fs::canonicalize(assert_cmd::cargo::cargo_bin!("muxrift"))
                        .unwrap()
                        .display()
                        .to_string(),
                    "/old/muxrift",
                )
            }
            "wake" => {
                let mut doc: serde_json::Value = serde_json::from_str(&text).unwrap();
                doc["hooks"]["Stop"].as_array_mut().unwrap().pop();
                text = doc.to_string();
            }
            "fields" => text = text.replace("604800", "1"),
            _ => text = "{".into(),
        }
        fs::write(&path, text).unwrap();
        env.command()
            .arg("doctor")
            .assert()
            .code(1)
            .stdout(predicate::str::contains("muxrift install --yes"));
        if issue == "invalid" {
            env.command()
                .arg("doctor")
                .assert()
                .code(1)
                .stdout(predicate::str::contains(path.display().to_string()));
        }
    }
}

#[test]
fn doctor_times_out_hanging_versions() {
    let env = Env::new();
    env.fake("bin/sessionwiki", "exec /bin/sleep 30");
    let start = Instant::now();
    env.command()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("timed out"));
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[test]
fn update_classifies_npm_brew_cargo_and_other_without_installing() {
    let env = Env::new();
    env.fake("bin/muxrift", "echo 1.0.0");
    env.npm();
    env.npm_tool("sessionwiki", false);
    for (name, path) in [
        ("swapdex", "home/.cargo/bin/swapdex"),
        ("prodex", "Cellar/prodex/1/bin/prodex"),
    ] {
        env.fake(path, "echo 1.0.0");
        symlink(env.path(path), env.path(&format!("bin/{name}"))).unwrap();
    }
    env.command()
        .arg("update")
        .assert()
        .success()
        .stdout(predicate::str::contains("cargo install swapdex"))
        .stdout(predicate::str::contains("brew upgrade prodex"))
        .stdout(predicate::str::contains("installed another way"))
        .stdout(predicate::str::contains(
            "npm install -g @youdie006/sessionwiki@2.0.0",
        ));
    assert!(!env.calls().contains("install -g"));
}

#[test]
fn update_handles_prefix_bin_shims_and_applies_one_exact_command() {
    let env = Env::new();
    env.npm();
    env.npm_tool("sessionwiki", true);
    env.npm_tool("swapdex", false);
    env.command()
        .args(["update", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("sessionwiki 2.0.0"));
    let calls = env.calls();
    assert_eq!(
        calls
            .lines()
            .filter(|line| line.starts_with("install "))
            .collect::<Vec<_>>(),
        ["install -g @youdie006/sessionwiki@2.0.0 @youdie006/swapdex@2.0.0"]
    );
}

#[test]
fn update_skips_current_and_rejects_mismatch_and_network_failure() {
    let env = Env::new();
    env.npm();
    env.npm_tool("sessionwiki", false);
    fs::write(env.path("version"), "2.0.0\n").unwrap();
    env.command()
        .args(["update", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("up to date"));
    assert!(!env.calls().contains("install -g"));
    fs::remove_file(env.path("version")).unwrap();
    env.command()
        .args(["update", "--yes"])
        .env("MISMATCH", "yes")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("expected 2.0.0"));
    env.fake("bin/npm", "exit 1");
    env.command()
        .arg("update")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("npm"));
    fs::remove_file(env.path("bin/npm")).unwrap();
    env.command()
        .arg("update")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("npm is not on PATH"));
}

#[test]
fn update_recognizes_npm_inside_homebrew_prefix_and_paths_with_spaces() {
    for prefix in ["homebrew/npm", "npm prefix"] {
        let env = Env::new();
        env.npm();
        env.npm_tool("sessionwiki", false);
        fs::rename(env.path("prefix"), env.path("moved")).unwrap();
        let destination = env.path(prefix);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::rename(env.path("moved"), &destination).unwrap();
        fs::remove_file(env.path("bin/sessionwiki")).unwrap();
        symlink(
            destination.join("lib/node_modules/@youdie006/sessionwiki/bin/sessionwiki"),
            env.path("bin/sessionwiki"),
        )
        .unwrap();
        env.fake("bin/npm", &format!("case \"$1\" in prefix) printf '%s/{prefix}\\n' \"$ROOT\" ;; view) echo 2.0.0 ;; esac"));
        env.command()
            .arg("update")
            .assert()
            .success()
            .stdout(predicate::str::contains(
                "npm install -g @youdie006/sessionwiki@2.0.0",
            ));
    }
}

#[test]
fn doctor_counts_sessions_without_creating_a_lock_or_changing_bytes() {
    let env = Env::new();
    fs::create_dir_all(env.path("store/sessions")).unwrap();
    // The test's own parent process stands in for a running agent.
    let (pid, start, _) = muxrift::liveness::ancestors().swap_remove(0);
    for (sid, ended, pid, start) in [
        ("live", false, pid, start),
        ("dead", false, u32::MAX, 0),
        ("ended", true, pid, start),
    ] {
        let value = serde_json::json!({"sid":sid,"tool":"claude","project":"test","cwd":"/tmp","pid":pid,"start":start,"started_at":"2026-12-22T00:00:00Z","last_seen":"2026-12-22T00:00:00Z","ended":ended});
        fs::write(
            env.path(&format!("store/sessions/{sid}.json")),
            value.to_string(),
        )
        .unwrap();
    }
    let before = fs::read(env.path("store/sessions/live.json")).unwrap();
    env.command()
        .arg("doctor")
        .assert()
        .success()
        .stdout(predicate::str::contains("1 live, 1 stale (muxrift prune)"));
    assert_eq!(
        fs::read(env.path("store/sessions/live.json")).unwrap(),
        before
    );
    assert!(!env.path("store/sessions/lock").exists());
}

#[test]
fn pass_through_keeps_tool_signal_status() {
    use std::os::unix::process::ExitStatusExt;
    let env = Env::new();
    env.fake("bin/sessionwiki", "kill -TERM $$");
    let status = env.command().arg("wiki").assert().get_output().status;
    assert_eq!(status.signal(), Some(15));
}

#[test]
fn update_muxrift_verifies_replaced_executable_and_requests_hook_reinstall() {
    let env = Env::new();
    env.npm();
    let path = env.path("prefix/lib/node_modules/@youdie006/muxrift/bin/muxrift");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(assert_cmd::cargo::cargo_bin!("muxrift"), &path).unwrap();
    fs::create_dir_all(env.path("prefix/bin")).unwrap();
    symlink(&path, env.path("prefix/bin/muxrift")).unwrap();
    symlink(env.path("prefix/bin/muxrift"), env.path("bin/muxrift")).unwrap();
    env.fake("bin/npm", r#"case "$1" in
prefix) printf '%s/prefix\n' "$ROOT" ;;
view) echo 2.0.0 ;;
install) printf '#!/bin/sh\necho 2.0.0\n' > "$ROOT/prefix/bin/new-muxrift"; /bin/chmod 700 "$ROOT/prefix/bin/new-muxrift"; /bin/mv "$ROOT/prefix/bin/new-muxrift" "$ROOT/prefix/lib/node_modules/@youdie006/muxrift/bin/muxrift" ;;
esac"#);
    let mut copied = env.configure(Command::new(path));
    copied
        .args(["update", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "run muxrift install --yes once so the hooks match this version",
        ));
}

#[test]
fn update_uses_muxrift_on_path_including_its_npm_launcher() {
    let env = Env::new();
    env.npm();
    env.npm_tool("muxrift", false);
    env.command()
        .args(["update", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("muxrift 2.0.0: updated"))
        .stdout(predicate::str::contains(
            "run muxrift install --yes once so the hooks match this version",
        ));
    assert!(env.calls().contains("install -g @youdie006/muxrift@2.0.0"));
}

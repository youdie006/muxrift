#![cfg(unix)]

use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};

use assert_cmd::{cargo::cargo_bin_cmd, Command};
use predicates::prelude::*;
use serde_json::{json, Value};
use tempfile::TempDir;

const TRUST: &str = "Codex runs new hooks only after you trust them: when Codex starts it asks you to review them (or use /hooks); choose to trust the muxrift hooks.";
const FAKE: &str = r#"#!/bin/sh
tool=${0##*/}
printf '%s %s\n' "$tool" "$*" >> "$CALLS"
if [ "$tool $*" = "$FAIL_CALL" ]; then
  printf 'first diagnostic\nsecond diagnostic\n' >&2
  exit "${FAIL_EXIT:-7}"
fi
if [ "$1 $2" = 'mcp get' ]; then
  if [ "$tool" = claude ]; then
    expected="claude mcp add -s user $3 -- $3 mcp"
  else
    expected="codex mcp add $3 -- $3 mcp"
  fi
  while IFS= read -r line; do
    [ "$line" = "$expected" ] && exit 0
  done < "$CALLS"
  exit 1
fi
if [ "$tool $1 $2" = 'npm install -g' ]; then
  name=${3##*/}
  /bin/cp "$0" "$BIN/$name"
  /bin/chmod 700 "$BIN/$name"
fi
exit 0
"#;

struct Env(TempDir);

impl Env {
    fn new() -> Self {
        let env = Self(TempDir::new().unwrap());
        for name in [
            "HOME",
            "MUXRIFT_HOME",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "bin",
        ] {
            fs::create_dir(env.path(name)).unwrap();
        }
        for name in ["claude", "codex", "npm", "swapdex", "sessionwiki", "prodex"] {
            fs::write(env.path(&format!("bin/{name}")), FAKE).unwrap();
            fs::set_permissions(
                env.path(&format!("bin/{name}")),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
        env
    }

    fn path(&self, path: &str) -> PathBuf {
        // The installer canonicalizes; macOS temp dirs sit behind /var -> /private/var.
        self.0.path().canonicalize().unwrap().join(path)
    }

    fn command(&self) -> Command {
        self.configure(cargo_bin_cmd!("muxrift"))
    }

    fn configure(&self, mut command: Command) -> Command {
        command.env_remove("CODEX_THREAD_ID");
        for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            command.env(name, self.path(name));
        }
        command
            .env("PATH", self.path("bin"))
            .env("BIN", self.path("bin"))
            .env("CALLS", self.path("calls"))
            .env("FAIL_CALL", "")
            .env("FAIL_EXIT", "7");
        command
    }

    fn apply(&self) {
        self.command()
            .args(["install", "--yes"])
            .assert()
            .success()
            .stderr("");
    }
    fn uninstall(&self) {
        self.command()
            .args(["uninstall", "--yes"])
            .assert()
            .success()
            .stderr("");
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }
    fn manifest(&self) -> Value {
        self.json("MUXRIFT_HOME/install-manifest.json")
    }
    fn json(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.path(name)).unwrap()).unwrap()
    }
    fn omit(&self, name: &str) {
        fs::remove_file(self.path(&format!("bin/{name}"))).unwrap();
    }
}

#[test]
fn preview_changes_nothing() {
    let env = Env::new();
    env.omit("sessionwiki");
    env.omit("prodex");
    env.command()
        .args(["install", "--with-prodex"])
        .assert()
        .success()
        .stderr("")
        .stdout(predicate::str::contains(
            "preview only; run again with --yes to apply",
        ))
        .stdout(predicate::str::contains("settings.json"))
        .stdout(predicate::str::contains("SessionEnd"))
        .stdout(predicate::str::contains("hooks.json"))
        .stdout(predicate::str::contains(
            "claude mcp add -s user sessionwiki -- sessionwiki mcp",
        ))
        .stdout(predicate::str::contains(
            "codex mcp add prodex -- prodex mcp",
        ))
        .stdout(predicate::str::contains(
            "npm install -g @youdie006/sessionwiki",
        ))
        .stdout(predicate::str::contains("npm install -g @youdie006/prodex"))
        .stdout(predicate::str::contains("swapdex sync-mcp"))
        .stdout(predicate::str::contains(TRUST));
    assert!(!env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
    assert!(!env.path("CODEX_HOME/hooks.json").exists());
    assert_eq!(fs::read_dir(env.path("MUXRIFT_HOME")).unwrap().count(), 0);
    assert!(env.calls().lines().all(|line| line.contains(" mcp get ")));
    assert!(!env.path("bin/sessionwiki").exists());
}

#[test]
fn install_then_uninstall_is_byte_identical() {
    for linked in [false, true] {
        let env = Env::new();
        let original = b"{ \"z\": 3, \"a\": true }\n\n";
        let path = if linked {
            env.path("original.json")
        } else {
            env.path("CLAUDE_CONFIG_DIR/settings.json")
        };
        fs::write(&path, original).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        if linked {
            symlink(
                "../original.json",
                env.path("CLAUDE_CONFIG_DIR/settings.json"),
            )
            .unwrap();
        }
        let codex = b"{\"custom\":[1,2,3]}\n";
        fs::write(env.path("CODEX_HOME/hooks.json"), codex).unwrap();
        env.apply();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let manifest = env.manifest();
        assert_eq!(manifest["files"].as_array().unwrap().len(), 2);
        for file in manifest["files"].as_array().unwrap() {
            let backup = PathBuf::from(file["backup"].as_str().unwrap());
            assert!(backup.starts_with(env.path("MUXRIFT_HOME/install-backup")));
            assert_eq!(
                fs::metadata(backup).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(
            fs::metadata(env.path("MUXRIFT_HOME/install-manifest.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        env.uninstall();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(env.path("CODEX_HOME/hooks.json")).unwrap(), codex);
        if linked {
            assert_eq!(
                fs::read_link(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
                PathBuf::from("../original.json")
            );
        }
        assert!(!env.path("MUXRIFT_HOME/install-manifest.json").exists());
        assert!(!env.path("MUXRIFT_HOME/install-backup").exists());
        assert!(env
            .calls()
            .contains("claude mcp remove -s user sessionwiki"));
        assert!(env.calls().contains("codex mcp remove sessionwiki"));
    }
}

#[test]
fn second_install_is_a_no_op() {
    let env = Env::new();
    env.apply();
    let manifest = fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap();
    let settings = fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap();
    let calls = env.calls();
    env.command()
        .args(["install", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "muxrift is already installed; nothing to change",
        ))
        .stdout(predicate::str::contains(TRUST));
    assert_eq!(
        fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap(),
        manifest
    );
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        settings
    );
    assert!(env.calls()[calls.len()..]
        .lines()
        .all(|line| line.contains(" mcp get ")));
}

#[test]
fn hook_commands_use_absolute_path() {
    let env = Env::new();
    env.apply();
    let binary = fs::canonicalize(assert_cmd::cargo::cargo_bin!("muxrift")).unwrap();
    let manifest = env.manifest();
    assert_eq!(manifest["binary"], binary.to_str().unwrap());
    for (file, tool, events) in [
        (
            "CLAUDE_CONFIG_DIR/settings.json",
            "claude",
            vec!["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"],
        ),
        (
            "CODEX_HOME/hooks.json",
            "codex",
            vec!["SessionStart", "UserPromptSubmit", "Stop"],
        ),
    ] {
        let doc = env.json(file);
        assert_eq!(doc["hooks"].as_object().unwrap().len(), events.len());
        for event in events {
            let group = &doc["hooks"][event][0];
            assert_eq!(group.as_object().unwrap().len(), 1);
            let cmd = group["hooks"][0]["command"].as_str().unwrap();
            assert!(cmd.ends_with(&format!(" hook --tool {tool} --event {event}")));
            assert!(
                cmd.starts_with(binary.to_str().unwrap())
                    || cmd.starts_with(&format!("'{}'", binary.display()))
            );
        }
    }
}

/// Another test thread forking while a copy was open can leave a writer fd in
/// a child for a moment, and exec then fails with "Text file busy" (ETXTBSY).
fn wait_until_runnable(binary: &Path) {
    for attempt in 0.. {
        match std::process::Command::new(binary).arg("--version").output() {
            Ok(_) => return,
            Err(err) if err.raw_os_error() == Some(26) && attempt < 100 => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Err(err) => panic!("cannot run the copied binary: {err}"),
        }
    }
}

#[test]
fn quotes_binary_paths_for_sh() {
    let env = Env::new();
    let binary = env.path("odd ' $() muxrift");
    fs::copy(assert_cmd::cargo::cargo_bin!("muxrift"), &binary).unwrap();
    wait_until_runnable(&binary);
    env.configure(Command::new(&binary))
        .args(["install", "--yes"])
        .assert()
        .success();
    let doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    let cmd = doc["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert_eq!(
        cmd,
        format!(
            "'{}' hook --tool claude --event Stop",
            binary.to_str().unwrap().replace('\'', "'\\''")
        )
    );
    env.configure(Command::new("/bin/sh"))
        .args(["-c", cmd])
        .write_stdin("{}")
        .assert()
        .success()
        .stderr(predicate::str::starts_with("muxrift hook: "));
}

#[test]
fn never_touches_claude_json_or_trust() {
    let env = Env::new();
    let original = b"{\"permissions\":{\"keep\":true},\"trusted\":false}\n";
    fs::write(env.path("HOME/.claude.json"), original).unwrap();
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    fs::write(env.path("CODEX_HOME/hooks.json"), original).unwrap();
    env.apply();
    assert_eq!(fs::read(env.path("HOME/.claude.json")).unwrap(), original);
    for file in ["CLAUDE_CONFIG_DIR/settings.json", "CODEX_HOME/hooks.json"] {
        let doc = env.json(file);
        assert_eq!(doc["permissions"], json!({"keep":true}));
        assert_eq!(doc["trusted"], false);
        assert_eq!(doc.as_object().unwrap().len(), 3);
    }
    assert!(!env.calls().contains("shim"));
    assert!(!env.calls().contains("setup"));
    assert!(!env.calls().contains("service"));
}

#[test]
fn keeps_existing_hooks_and_key_order() {
    let env = Env::new();
    let original = r#"{"z":1,"hooks":{"Stop":[{"matcher":"other","timeout":12,"hooks":[{"type":"command","command":"other hook"}]}],"Other":[]},"a":2}"#;
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    env.apply();
    let doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    let before: Value = serde_json::from_str(original).unwrap();
    assert_eq!(doc["hooks"]["Stop"][0], before["hooks"]["Stop"][0]);
    assert_eq!(doc["hooks"]["Other"], json!([]));
    assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 3);
    let bytes = fs::read_to_string(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap();
    assert!(bytes.find("\"z\"").unwrap() < bytes.find("\"a\"").unwrap());
    assert!(bytes.ends_with('\n'));
}

#[test]
fn invalid_json_refuses_before_any_change() {
    for original in [
        "broken",
        "{\"hooks\":[]}",
        "null",
        "{\"hooks\":{\"Stop\":true}}",
    ] {
        let env = Env::new();
        fs::write(env.path("CODEX_HOME/hooks.json"), original).unwrap();
        env.command()
            .args(["install", "--yes"])
            .assert()
            .code(1)
            .stdout("")
            .stderr(format!(
                "muxrift: {} is not valid JSON; fix it or move it aside\n",
                env.path("CODEX_HOME/hooks.json").display()
            ));
        assert!(!env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
        assert_eq!(
            fs::read_to_string(env.path("CODEX_HOME/hooks.json")).unwrap(),
            original
        );
        assert_eq!(fs::read_dir(env.path("MUXRIFT_HOME")).unwrap().count(), 0);
        assert!(env.calls().is_empty());
    }
}

#[test]
fn uninstall_preserves_user_edits_and_only_removes_our_handlers() {
    let env = Env::new();
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        r#"{"hooks":{"Other":[],"Stop":[{"hooks":[]}]}}"#,
    )
    .unwrap();
    env.apply();
    let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    doc["user_edit"] = json!("keep this");
    doc["hooks"]["Stop"][1]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"command","command":"user hook"}));
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        serde_json::to_vec(&doc).unwrap(),
    )
    .unwrap();
    env.command()
        .args(["uninstall", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("edited since install"));
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json"),
        json!({"hooks":{"Other":[],"Stop":[{"hooks":[]},{"hooks":[{"type":"command","command":"user hook"}]}]},"user_edit":"keep this"})
    );
    assert!(!env.path("CODEX_HOME/hooks.json").exists());
}

#[test]
fn uninstall_preview_changes_nothing() {
    let env = Env::new();
    env.apply();
    let before = fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap();
    let manifest = fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap();
    let calls = env.calls();
    env.command()
        .arg("uninstall")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "preview only; run again with --yes to apply",
        ))
        .stdout(predicate::str::contains(
            "claude mcp remove -s user sessionwiki",
        ))
        .stdout(predicate::str::contains("swapdex sync-mcp"));
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        before
    );
    assert_eq!(
        fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap(),
        manifest
    );
    assert_eq!(env.calls(), calls);
}

#[test]
fn uninstall_without_manifest_is_an_error() {
    Env::new()
        .command()
        .arg("uninstall")
        .assert()
        .code(1)
        .stdout("")
        .stderr("muxrift: nothing to uninstall (no install manifest)\n");
}

#[test]
fn merges_manifest_without_replacing_original_backups() {
    let env = Env::new();
    let original = b"{ \"original\": true }\n";
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    env.apply();
    let manifest = env.manifest();
    let backup = manifest["files"][0]["backup"].as_str().unwrap();
    let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    doc["hooks"].as_object_mut().unwrap().remove("Stop");
    doc["user_edit"] = json!("keep this");
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        serde_json::to_vec(&doc).unwrap(),
    )
    .unwrap();
    env.command()
        .args(["install", "--with-prodex", "--yes"])
        .assert()
        .success();
    assert_eq!(env.manifest()["files"][0]["backup"], backup);
    assert_eq!(fs::read(backup).unwrap(), original);
    assert_eq!(env.manifest()["registrations"].as_array().unwrap().len(), 4);
    env.uninstall();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json")["user_edit"],
        "keep this"
    );
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json")["original"],
        true
    );
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json")["hooks"],
        json!({})
    );
}

#[test]
fn installs_missing_npm_packages_and_leaves_them_on_uninstall() {
    let env = Env::new();
    for name in ["sessionwiki", "swapdex", "prodex"] {
        env.omit(name);
    }
    env.command()
        .args(["install", "--with-prodex", "--yes"])
        .assert()
        .success();
    let calls = env.calls();
    for name in ["sessionwiki", "swapdex", "prodex"] {
        assert!(calls.contains(&format!("npm install -g @youdie006/{name}")));
    }
    assert!(calls.contains("swapdex sync-mcp"));
    assert_eq!(env.manifest()["npm_packages"].as_array().unwrap().len(), 3);
    env.command()
        .args(["uninstall", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("npm packages remain installed"))
        .stdout(predicate::str::contains(
            "account slots may keep their copies",
        ));
    assert!(!env.calls().contains("npm uninstall"));
}

#[test]
fn missing_tools_are_reported_without_running_real_binaries() {
    let env = Env::new();
    for name in ["claude", "codex", "npm", "sessionwiki", "swapdex", "prodex"] {
        env.omit(name);
    }
    env.command()
        .args(["install", "--with-prodex", "--yes"])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("claude not on PATH"))
        .stdout(predicate::str::contains("codex not on PATH"))
        .stdout(predicate::str::contains(
            "npm install -g @youdie006/sessionwiki",
        ))
        .stdout(predicate::str::contains(
            "npm install -g @youdie006/swapdex",
        ))
        .stdout(predicate::str::contains("npm install -g @youdie006/prodex"));
    assert!(!env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
    assert!(!env.path("CODEX_HOME/hooks.json").exists());
    assert!(env.calls().is_empty());
    assert_eq!(env.manifest()["npm_packages"], json!([]));
}

#[test]
fn default_paths_and_new_directory_permissions() {
    let env = Env::new();
    env.command()
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("MUXRIFT_HOME")
        .args(["install", "--yes"])
        .assert()
        .success();
    for name in [
        "HOME/.claude",
        "HOME/.codex",
        "HOME/.local/share/muxrift",
        "HOME/.local/share/muxrift/install-backup",
    ] {
        assert_eq!(
            fs::metadata(env.path(name)).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert_eq!(
        fs::metadata(env.path("HOME/.claude/settings.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    env.command()
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("MUXRIFT_HOME")
        .args(["uninstall", "--yes"])
        .assert()
        .success();
    assert!(!env.path("HOME/.claude").exists());
    assert!(!env.path("HOME/.codex").exists());
}

#[test]
fn follows_symlinked_parent_and_dangling_file_link() {
    let env = Env::new();
    fs::create_dir(env.path("target")).unwrap();
    symlink("target", env.path("linked")).unwrap();
    symlink("../missing/real.json", env.path("target/settings.json")).unwrap();
    env.command()
        .env("CLAUDE_CONFIG_DIR", env.path("linked"))
        .args(["install", "--yes"])
        .assert()
        .success();
    assert!(env.path("missing/real.json").exists());
    env.uninstall();
    assert!(fs::symlink_metadata(env.path("target/settings.json"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fs::symlink_metadata(env.path("linked"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!env.path("missing").exists());
}

#[test]
fn failed_external_command_reports_remedy_and_keeps_recovery_manifest() {
    let env = Env::new();
    env.command()
        .env("FAIL_CALL", "codex mcp add sessionwiki -- sessionwiki mcp")
        .args(["install", "--yes"])
        .assert()
        .code(1)
        .stderr("muxrift: codex mcp add sessionwiki -- sessionwiki mcp failed (exit status: 7); check the tool MCP configuration and run muxrift install --yes again\nmuxrift: install finished with 1 problem; fix them and run muxrift install --yes again\n");
    assert_eq!(env.manifest()["registrations"].as_array().unwrap().len(), 1);
    env.uninstall();
    assert!(!env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
}

#[test]
fn leaves_preexisting_registrations_and_exact_handlers_alone() {
    let env = Env::new();
    fs::write(env.path("calls"), "claude mcp add -s user sessionwiki -- sessionwiki mcp\ncodex mcp add sessionwiki -- sessionwiki mcp\n").unwrap();
    let binary = fs::canonicalize(assert_cmd::cargo::cargo_bin!("muxrift")).unwrap();
    let binary = binary.to_str().unwrap();
    let quoted = if binary
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
    {
        binary.to_owned()
    } else {
        format!("'{}'", binary.replace('\'', "'\\''"))
    };
    let group = json!({"matcher":"keep","timeout":99,"hooks":[{"type":"command","command":format!("{quoted} hook --tool claude --event Stop")}]});
    let original = serde_json::to_vec(&json!({"hooks":{"Stop":[group]}})).unwrap();
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), &original).unwrap();
    env.apply();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json")["hooks"]["Stop"][0],
        group
    );
    assert_eq!(env.manifest()["registrations"], json!([]));
    assert!(!env.calls().contains("prodex"));
    assert!(!env.calls().contains("sync-mcp"));
    env.uninstall();
    assert!(!env.calls().contains("mcp remove"));
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        original
    );
}

#[test]
fn edited_invalid_json_keeps_manifest_and_every_other_file_untouched() {
    let env = Env::new();
    env.apply();
    let manifest = fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap();
    let settings = fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap();
    let calls = env.calls();
    fs::write(env.path("CODEX_HOME/hooks.json"), "unfinished edit").unwrap();
    env.command()
        .args(["uninstall", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "is not valid JSON; fix it or move it aside",
        ));
    assert_eq!(
        fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap(),
        manifest
    );
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        settings
    );
    assert_eq!(env.calls(), calls);
}

#[test]
fn shared_settings_target_gains_both_tools_and_restores_once() {
    let env = Env::new();
    let original = b"{\"shared\":true}";
    fs::write(env.path("shared.json"), original).unwrap();
    symlink(
        "../shared.json",
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
    )
    .unwrap();
    symlink("../shared.json", env.path("CODEX_HOME/hooks.json")).unwrap();
    env.apply();
    assert_eq!(env.manifest()["files"].as_array().unwrap().len(), 1);
    let doc = env.json("shared.json");
    assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 3);
    env.uninstall();
    assert_eq!(fs::read(env.path("shared.json")).unwrap(), original);
    for path in ["CLAUDE_CONFIG_DIR/settings.json", "CODEX_HOME/hooks.json"] {
        assert!(fs::symlink_metadata(env.path(path))
            .unwrap()
            .file_type()
            .is_symlink());
    }
}

#[test]
fn reinstall_preserves_edits_to_new_files_across_later_writes() {
    let env = Env::new();
    env.apply();
    let original_hash = env.manifest()["files"][0]["sha256"].clone();
    let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    doc["user_edit"] = json!(true);
    doc["hooks"].as_object_mut().unwrap().remove("Stop");
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        serde_json::to_vec(&doc).unwrap(),
    )
    .unwrap();
    env.apply();
    let manifest = env.manifest();
    assert_eq!(manifest["files"][0]["edited"], true);
    assert_eq!(manifest["files"][0]["sha256"], original_hash);
    let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    doc["hooks"].as_object_mut().unwrap().remove("SessionStart");
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        serde_json::to_vec(&doc).unwrap(),
    )
    .unwrap();
    env.apply();
    env.uninstall();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json"),
        json!({"hooks":{},"user_edit":true})
    );
}

#[test]
fn failed_mcp_remove_warns_but_finishes_uninstall() {
    let env = Env::new();
    env.apply();
    env.command()
        .env("FAIL_CALL", "claude mcp remove -s user sessionwiki")
        .args(["uninstall", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "muxrift: claude mcp remove -s user sessionwiki failed",
        ));
    assert!(!env.path("MUXRIFT_HOME/install-manifest.json").exists());
    assert!(!env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
    assert!(!env.path("CODEX_HOME/hooks.json").exists());
    assert!(env.calls().contains("codex mcp remove sessionwiki"));
    assert!(env.calls().contains("swapdex sync-mcp"));
}

#[test]
fn missing_cli_does_not_wedge_uninstall() {
    let env = Env::new();
    env.apply();
    env.omit("claude");
    env.command()
        .args(["uninstall", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "claude mcp remove -s user sessionwiki failed",
        ));
    assert!(!env.path("MUXRIFT_HOME/install-manifest.json").exists());
    assert!(!env.path("CODEX_HOME/hooks.json").exists());
}

#[test]
fn retry_partial_uninstall_without_backups_completes() {
    let env = Env::new();
    let original = b"{\"original\":true}";
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    env.apply();
    // Simulate interruption after restoring a file and deleting its backup.
    let backup = env.manifest()["files"][0]["backup"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    fs::remove_file(backup).unwrap();
    env.uninstall();
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        original
    );
    assert!(!env.path("MUXRIFT_HOME/install-manifest.json").exists());
}

#[test]
fn upgrade_replaces_old_binary_handlers_in_place_and_deduplicates() {
    for quoted in [false, true] {
        let env = Env::new();
        let directory = if quoted { "old ' version" } else { "old" };
        fs::create_dir(env.path(directory)).unwrap();
        let binary = env.path(directory).join("muxrift");
        fs::copy(assert_cmd::cargo::cargo_bin!("muxrift"), &binary).unwrap();
        wait_until_runnable(&binary);
        env.configure(Command::new(&binary))
            .args(["install", "--yes"])
            .assert()
            .success();
        let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
        let duplicate = doc["hooks"]["Stop"][0].clone();
        doc["hooks"]["Stop"].as_array_mut().unwrap().push(duplicate);
        doc["hooks"]["Stop"][0]["matcher"] = json!("keep");
        doc["hooks"]["Stop"][0]["hooks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"command":"other hook"}));
        doc["user_edit"] = json!(true);
        fs::write(
            env.path("CLAUDE_CONFIG_DIR/settings.json"),
            serde_json::to_vec(&doc).unwrap(),
        )
        .unwrap();
        env.apply();
        let current = fs::canonicalize(assert_cmd::cargo::cargo_bin!("muxrift")).unwrap();
        for (file, tool) in [
            ("CLAUDE_CONFIG_DIR/settings.json", "claude"),
            ("CODEX_HOME/hooks.json", "codex"),
        ] {
            let doc = env.json(file);
            for (event, groups) in doc["hooks"].as_object().unwrap() {
                let handlers: Vec<_> = groups
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|group| group["hooks"].as_array().unwrap())
                    .filter_map(|h| h["command"].as_str())
                    .filter(|cmd| cmd.contains(" hook --tool "))
                    .collect();
                let mut expected = vec![format!(
                    "{} hook --tool {tool} --event {event}",
                    current.display()
                )];
                if tool == "claude" && event != "SessionEnd" {
                    expected.push(format!(
                        "{} hook --tool claude --event Watch",
                        current.display()
                    ));
                }
                assert_eq!(handlers, expected);
            }
        }
        assert_eq!(
            env.json("CLAUDE_CONFIG_DIR/settings.json")["hooks"]["Stop"][0]["matcher"],
            "keep"
        );
        env.uninstall();
        assert_eq!(
            env.json("CLAUDE_CONFIG_DIR/settings.json"),
            json!({"hooks":{"Stop":[{"hooks":[{"command":"other hook"}],"matcher":"keep"}]},"user_edit":true})
        );
    }
}

#[test]
fn uninstall_removes_recognized_muxrift_commands_from_other_paths_only() {
    let env = Env::new();
    env.apply();
    let mut doc = env.json("CLAUDE_CONFIG_DIR/settings.json");
    doc["hooks"]["Stop"][0]["hooks"] = json!([
        {"command":"'/previous install/muxrift' hook --tool claude --event Stop"},
        {"command":"/usr/bin/not-muxrift hook --tool claude --event Stop"},
        {"command":"/usr/bin/muxrift hook --tool claude --event Stop; echo keep"}
    ]);
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        serde_json::to_vec(&doc).unwrap(),
    )
    .unwrap();
    env.uninstall();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json")["hooks"]["Stop"][0]["hooks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn npm_failure_keeps_hooks_and_independent_integrations_and_can_retry() {
    for failed in ["sessionwiki", "swapdex", "prodex"] {
        let env = Env::new();
        for name in ["sessionwiki", "swapdex", "prodex"] {
            env.omit(name);
        }
        // Fake npm refuses to run unless hooks are already installed.
        let npm = fs::read_to_string(env.path("bin/npm")).unwrap().replace("tool=${0##*/}", "if [ \"${0##*/}\" = npm ]; then [ -f \"$CLAUDE_CONFIG_DIR/settings.json\" ] && [ -f \"$CODEX_HOME/hooks.json\" ] || exit 88; fi\ntool=${0##*/}");
        fs::write(env.path("bin/npm"), npm).unwrap();
        env.command()
            .env("FAIL_CALL", format!("npm install -g @youdie006/{failed}"))
            .env("FAIL_EXIT", "243")
            .args(["install", "--with-prodex", "--yes"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains(format!(
                "muxrift: npm install -g @youdie006/{failed} failed (exit status: 243)"
            )))
            .stderr(predicate::str::contains("user npm prefix"))
            .stderr(predicate::str::contains(
                "install finished with 1 problem; fix them and run muxrift install --yes again",
            ));
        let manifest = env.manifest();
        assert_eq!(manifest["files"].as_array().unwrap().len(), 2);
        assert_eq!(manifest["npm_packages"].as_array().unwrap().len(), 2);
        assert_eq!(
            manifest["registrations"].as_array().unwrap().len(),
            if failed == "swapdex" { 4 } else { 2 }
        );
        assert_eq!(
            env.calls().contains("swapdex sync-mcp"),
            failed != "swapdex"
        );
        let calls = env.calls();
        let last_add = calls.rfind(" mcp add ").unwrap();
        if failed != "swapdex" {
            assert!(calls.rfind("swapdex sync-mcp").unwrap() > last_add);
        }
        env.command()
            .args(["install", "--with-prodex", "--yes"])
            .assert()
            .success();
        assert_eq!(env.manifest()["npm_packages"].as_array().unwrap().len(), 3);
        assert_eq!(env.manifest()["registrations"].as_array().unwrap().len(), 4);
        assert!(env.calls().contains("swapdex sync-mcp"));
        env.uninstall();
    }
}

#[test]
fn absent_cli_skips_its_default_hooks_and_does_not_create_home() {
    for (tool, home, file, label) in [
        ("codex", ".codex", "hooks.json", "Codex"),
        ("claude", ".claude", "settings.json", "Claude"),
    ] {
        let env = Env::new();
        env.omit(tool);
        env.command()
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .args(["install", "--yes"])
            .assert()
            .success()
            .stdout(predicate::str::contains(format!(
                "{tool} not on PATH: skipped {label} hooks"
            )));
        assert!(!env.path(&format!("HOME/{home}/{file}")).exists());
        assert!(!env.path(&format!("HOME/{home}")).exists());
        assert_eq!(env.manifest()["files"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn uninstall_cleans_empty_store_directories_but_keeps_files() {
    for occupied in [None, Some("claims"), Some("queue"), Some("sessions")] {
        let env = Env::new();
        env.apply();
        for dir in ["claims", "queue", "sessions"] {
            fs::create_dir(env.path(&format!("MUXRIFT_HOME/{dir}"))).unwrap();
        }
        if let Some(dir) = occupied {
            fs::write(env.path(&format!("MUXRIFT_HOME/{dir}/keep")), "mail").unwrap();
        }
        env.uninstall();
        for dir in ["claims", "queue", "sessions"] {
            assert_eq!(
                env.path(&format!("MUXRIFT_HOME/{dir}")).exists(),
                occupied == Some(dir)
            );
        }
        assert_eq!(env.path("MUXRIFT_HOME").exists(), occupied.is_some());
        if let Some(dir) = occupied {
            assert_eq!(
                fs::read_to_string(env.path(&format!("MUXRIFT_HOME/{dir}/keep"))).unwrap(),
                "mail"
            );
        }
    }
}

#[test]
fn npm_exit_243_does_not_prevent_hook_installation() {
    let env = Env::new();
    env.omit("swapdex");
    env.command()
        .env("FAIL_CALL", "npm install -g @youdie006/swapdex")
        .env("FAIL_EXIT", "243")
        .args(["install", "--yes"])
        .assert()
        .code(1);
    assert!(env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
    assert!(env.path("CODEX_HOME/hooks.json").exists());
    assert_eq!(env.manifest()["registrations"].as_array().unwrap().len(), 2);
}

#[test]
fn unlaunchable_cli_warns_after_hooks_and_continues_other_integrations() {
    let env = Env::new();
    fs::write(env.path("bin/claude"), b"\0invalid executable").unwrap();
    env.command()
        .args(["install", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "muxrift: claude mcp add -s user sessionwiki -- sessionwiki mcp failed",
        ))
        .stderr(predicate::str::contains("install finished with 1 problem"));
    assert!(env.path("CLAUDE_CONFIG_DIR/settings.json").exists());
    assert!(env.path("CODEX_HOME/hooks.json").exists());
    assert_eq!(
        env.manifest()["registrations"],
        json!([{"tool":"codex","name":"sessionwiki"}])
    );
}

#[test]
fn uninstall_checkpoints_progress_and_retries_after_interruption() {
    let env = Env::new();
    fs::write(
        env.path("CLAUDE_CONFIG_DIR/settings.json"),
        "{\"original\":true}",
    )
    .unwrap();
    env.apply();
    let script = FAKE.replace(
        "tool=${0##*/}",
        r#"
tool=${0##*/}
if [ "$1 $2" = 'mcp remove' ]; then
    /bin/cp "$MUXRIFT_HOME/install-manifest.json" "$CALLS.$tool-manifest"
    if [ "$tool" = codex ] && [ ! -f "$CALLS.interrupted" ]; then
        : > "$CALLS.interrupted"
        kill -TERM "$PPID"
    fi
fi
"#,
    );
    for tool in ["claude", "codex"] {
        fs::write(env.path(&format!("bin/{tool}")), &script).unwrap();
    }
    env.command()
        .args(["uninstall", "--yes"])
        .assert()
        .failure();
    let before_claude = env.json("calls.claude-manifest");
    let before_codex = env.json("calls.codex-manifest");
    assert_eq!(before_claude["files"], json!([]));
    assert_eq!(before_claude["registrations"].as_array().unwrap().len(), 2);
    assert_eq!(
        before_codex["registrations"],
        json!([{"tool":"codex","name":"sessionwiki"}])
    );
    assert_eq!(env.manifest()["files"], json!([]));
    assert_eq!(
        fs::read_dir(env.path("MUXRIFT_HOME/install-backup"))
            .unwrap()
            .count(),
        0
    );
    env.uninstall();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json"),
        json!({"original":true})
    );
    assert!(!env.path("MUXRIFT_HOME/install-manifest.json").exists());
    assert_eq!(env.calls().matches("claude mcp remove").count(), 1);
}

#[test]
fn reinstall_after_partial_uninstall_keeps_both_original_backups() {
    let env = Env::new();
    let claude = b"{ \"original\": \"claude\" }\n";
    let codex = b"{ \"original\": \"codex\" }\n";
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), claude).unwrap();
    fs::write(env.path("CODEX_HOME/hooks.json"), codex).unwrap();
    env.apply();
    let directory = env.path("CODEX_HOME");
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
    let output = env.command().args(["uninstall", "--yes"]).output().unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(env.manifest()["files"].as_array().unwrap().len(), 1);
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        claude
    );
    env.apply();
    env.uninstall();
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        claude
    );
    assert_eq!(fs::read(env.path("CODEX_HOME/hooks.json")).unwrap(), codex);
}

fn wake_handlers(doc: &Value, event: &str) -> Vec<Value> {
    doc["hooks"][event]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["hooks"].as_array().unwrap())
        .filter(|handler| {
            handler["command"]
                .as_str()
                .is_some_and(|cmd| cmd.ends_with("--event Watch"))
        })
        .cloned()
        .collect()
}

#[test]
fn claude_wake_handlers_are_installed_corrected_and_optional() {
    let env = Env::new();
    env.command()
        .arg("install")
        .assert()
        .success()
        .stdout(predicate::str::contains("claude SessionStart (wake)"));
    env.apply();
    let original = env.json("CLAUDE_CONFIG_DIR/settings.json");
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        let handlers = wake_handlers(&original, event);
        assert_eq!(handlers.len(), 1);
        assert_eq!(handlers[0]["type"], "command");
        assert_eq!(handlers[0]["asyncRewake"], true);
        assert_eq!(handlers[0]["timeout"], 604800);
    }
    assert!(wake_handlers(&original, "SessionEnd").is_empty());
    assert!(!env
        .json("CODEX_HOME/hooks.json")
        .to_string()
        .contains("Watch"));
    let bytes = fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap();
    let manifest = fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap();
    env.apply();
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        bytes
    );
    assert_eq!(
        fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap(),
        manifest
    );
    let mut doc = original;
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        for group in doc["hooks"][event].as_array_mut().unwrap() {
            for handler in group["hooks"].as_array_mut().unwrap() {
                if handler["command"]
                    .as_str()
                    .unwrap()
                    .ends_with("--event Watch")
                {
                    if event == "SessionStart" {
                        handler.as_object_mut().unwrap().remove("asyncRewake");
                        handler.as_object_mut().unwrap().remove("timeout");
                    } else {
                        handler["asyncRewake"] = json!(false);
                        handler["timeout"] = json!(1);
                    }
                }
            }
        }
    }
    doc["user"] = json!(true);
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), doc.to_string()).unwrap();
    env.apply();
    for event in ["SessionStart", "UserPromptSubmit", "Stop"] {
        let handlers = wake_handlers(&env.json("CLAUDE_CONFIG_DIR/settings.json"), event);
        assert_eq!(handlers.len(), 1);
        assert_eq!(handlers[0]["asyncRewake"], true);
        assert_eq!(handlers[0]["timeout"], 604800);
    }
    env.command()
        .args(["install", "--no-wake"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "remove claude SessionStart (wake)",
        ));
    env.command()
        .args(["install", "--no-wake", "--yes"])
        .assert()
        .success();
    assert!(!env
        .json("CLAUDE_CONFIG_DIR/settings.json")
        .to_string()
        .contains("Watch"));
    env.command()
        .args(["install", "--no-wake", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("nothing to change"));
    env.apply();
    env.uninstall();
    assert_eq!(
        env.json("CLAUDE_CONFIG_DIR/settings.json"),
        json!({"hooks":{}, "user":true})
    );
}

#[test]
fn upgrade_from_v01_preserves_original_backup_and_restores_bytes() {
    let env = Env::new();
    let original = b"{ \"original\": true }\n\n";
    fs::write(env.path("CLAUDE_CONFIG_DIR/settings.json"), original).unwrap();
    env.command()
        .args(["install", "--no-wake", "--yes"])
        .assert()
        .success();
    let manifest = env.manifest();
    let backup = manifest["files"][0]["backup"].clone();
    env.apply();
    assert_eq!(env.manifest()["files"][0]["backup"], backup);
    assert!(!env.manifest()["files"][0]["edited"].as_bool().unwrap());
    assert_eq!(
        wake_handlers(&env.json("CLAUDE_CONFIG_DIR/settings.json"), "Stop").len(),
        1
    );
    env.uninstall();
    assert_eq!(
        fs::read(env.path("CLAUDE_CONFIG_DIR/settings.json")).unwrap(),
        original
    );
}

const REPLY_RULE: &str = "# Allow replies to peer sessions through muxrift.\nprefix_rule(pattern=[\"muxrift\", \"send\"], decision=\"allow\")\n";

#[test]
fn codex_reply_rule_preview_create_idempotent_and_uninstall() {
    let env = Env::new();
    env.command()
        .args(["install", "--codex-replies"])
        .assert()
        .success()
        .stdout(predicate::str::contains("rules/muxrift.rules"))
        .stdout(predicate::str::contains(
            "prefix_rule(pattern=[\"muxrift\", \"send\"], decision=\"allow\")",
        ));
    assert!(!env.path("CODEX_HOME/rules").exists());
    env.command()
        .args(["install", "--codex-replies", "--yes"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(env.path("CODEX_HOME/rules/muxrift.rules")).unwrap(),
        REPLY_RULE
    );
    assert_eq!(
        fs::metadata(env.path("CODEX_HOME/rules/muxrift.rules"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let manifest = fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap();
    env.command()
        .args(["install", "--codex-replies", "--yes"])
        .assert()
        .success();
    assert_eq!(
        fs::read(env.path("MUXRIFT_HOME/install-manifest.json")).unwrap(),
        manifest
    );
    env.apply();
    assert_eq!(
        fs::read_to_string(env.path("CODEX_HOME/rules/muxrift.rules")).unwrap(),
        REPLY_RULE
    );
    env.uninstall();
    assert!(!env.path("CODEX_HOME/rules").exists());
}

#[test]
fn codex_reply_rule_foreign_content_is_untouched() {
    let env = Env::new();
    fs::create_dir(env.path("CODEX_HOME/rules")).unwrap();
    let path = env.path("CODEX_HOME/rules/muxrift.rules");
    fs::write(&path, "foreign\n").unwrap();
    env.command()
        .args(["install", "--codex-replies", "--yes"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("refus"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "foreign\n");
    env.command()
        .args(["install", "--no-codex-replies", "--yes"])
        .assert()
        .code(1);
    assert_eq!(fs::read_to_string(&path).unwrap(), "foreign\n");
}

#[test]
fn codex_reply_rule_remove_and_preserve_edits_and_preexisting_directory() {
    for edited in [false, true] {
        let env = Env::new();
        fs::create_dir(env.path("CODEX_HOME/rules")).unwrap();
        env.command()
            .args(["install", "--codex-replies", "--yes"])
            .assert()
            .success();
        let path = env.path("CODEX_HOME/rules/muxrift.rules");
        if edited {
            fs::write(&path, "edited").unwrap();
            env.uninstall();
            assert_eq!(fs::read_to_string(&path).unwrap(), "edited");
        } else {
            env.command()
                .args(["install", "--no-codex-replies", "--yes"])
                .assert()
                .success();
            assert!(!path.exists());
            env.uninstall();
        }
        assert!(env.path("CODEX_HOME/rules").is_dir());
    }
}

#[test]
fn codex_reply_rule_default_notice_absent_codex_and_old_manifest() {
    let env = Env::new();
    for args in [vec!["install"], vec!["install", "--yes"]] {
        env.command().args(args).assert().success().stdout(predicate::str::contains("Codex may ask before each reply; add --codex-replies to allow `muxrift send` without asking."));
    }
    let mut manifest = env.manifest();
    manifest.as_object_mut().unwrap().remove("codex_reply_rule");
    fs::write(
        env.path("MUXRIFT_HOME/install-manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    env.uninstall();
    env.omit("codex");
    env.command()
        .args(["install", "--codex-replies", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Codex reply rule skipped"));
    assert!(!env.path("CODEX_HOME/rules").exists());
}

#[test]
fn codex_reply_notice_finishes_an_applied_install() {
    let env = Env::new();
    env.command().args(["install", "--yes"]).assert().success()
        .stdout(predicate::str::ends_with("Codex may ask before each reply; add --codex-replies to allow `muxrift send` without asking.\n"));
}

#[test]
fn reply_notice_stops_once_the_rule_is_installed() {
    let env = TestEnv::new();
    for args in [
        &["install", "--yes", "--codex-replies"][..],
        &["install"],
        &["install", "--yes"],
    ] {
        env.command()
            .args(args)
            .assert()
            .success()
            .stdout(predicate::str::contains("before each reply").not());
    }
}

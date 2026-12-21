use assert_cmd::{cargo::cargo_bin_cmd, Command};
use predicates::prelude::*;
use tempfile::TempDir;

struct TestEnv(TempDir);

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::create_dir(root.path().join("bin")).unwrap();
        let fake = root.path().join("bin/codex");
        std::fs::write(&fake, "#!/bin/sh\nexit 99\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(root)
    }

    fn command(&self, mut command: Command) -> Command {
        command.env_remove("CODEX_THREAD_ID");
        command.env_remove("MUXRIFT_LEAK_PATTERNS_FILE");
        for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            command.env(name, self.0.path().join(name));
        }
        let mut paths = vec![self.0.path().join("bin")];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command.env("PATH", std::env::join_paths(paths).unwrap());
        command
    }

    fn leak_check(&self) -> Command {
        let mut command = self.command(Command::new("sh"));
        command.arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/leak-check.sh"
        ));
        command
    }
}

#[test]
fn uninstall_without_a_manifest_exits_one() {
    let env = TestEnv::new();
    env.command(cargo_bin_cmd!("muxrift"))
        .arg("uninstall")
        .assert()
        .code(1)
        .stdout("")
        .stderr("muxrift: nothing to uninstall (no install manifest)\n");
}

#[test]
fn leak_check_catches_a_planted_canary_case_insensitively() {
    let env = TestEnv::new();
    let directory = TempDir::new().unwrap();
    let file = directory.path().join("notes with spaces.md");
    std::fs::write(&file, "Clean project notes.\n").unwrap();
    env.leak_check().arg(directory.path()).assert().success();

    std::fs::write(
        &file,
        format!(
            "Clean notes.\n{}\n",
            ["muxrift-", "leak-canary"].concat().to_uppercase()
        ),
    )
    .unwrap();
    env.leak_check()
        .arg(directory.path())
        .assert()
        .code(1)
        .stdout(format!("{}:2\n", file.display()));
}

#[test]
fn leak_check_skips_excluded_paths_and_defaults_to_current_directory() {
    let env = TestEnv::new();
    let directory = TempDir::new().unwrap();
    for name in ["target", ".git", ".plan-ws", "npm/node_modules"] {
        let excluded = directory.path().join("nested").join(name);
        std::fs::create_dir_all(&excluded).unwrap();
        std::fs::write(
            excluded.join("notes.md"),
            ["muxrift-", "leak-canary"].concat(),
        )
        .unwrap();
    }
    let script = directory.path().join("scripts/leak-check.sh");
    std::fs::create_dir(script.parent().unwrap()).unwrap();
    for name in ["leak-check.sh", "leak-check.py", "leak-patterns.txt"] {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join(name);
        std::fs::copy(source, script.with_file_name(name)).unwrap();
    }
    let mut binary = vec![0];
    binary.extend(["muxrift-", "leak-canary"].concat().bytes());
    std::fs::write(directory.path().join("binary"), binary).unwrap();
    env.command(Command::new("sh"))
        .arg(&script)
        .current_dir(directory.path())
        .assert()
        .success();
}

#[test]
fn leak_check_rejects_a_missing_directory() {
    let env = TestEnv::new();
    env.leak_check()
        .arg(env.0.path().join("missing"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("scan directory does not exist"));
}

#[test]
fn help_lists_commands() {
    let env = TestEnv::new();
    let mut assertion = env
        .command(cargo_bin_cmd!("muxrift"))
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("multiverse harness"));
    for name in [
        "ls",
        "send",
        "broadcast",
        "log",
        "inbox",
        "prune",
        "install",
        "uninstall",
        "hook",
    ] {
        assertion = assertion.stdout(predicate::str::contains(format!("  {name}")));
    }
}

#[test]
fn help_describes_current_command_behavior() {
    let env = TestEnv::new();
    let mut assertion = env
        .command(cargo_bin_cmd!("muxrift"))
        .arg("--help")
        .assert()
        .success();
    for description in [
        "List live sessions",
        "Send a message to one session",
        "Send a message to every live session (preview without --yes)",
        "Show sent mail and its states",
        "Show or take this session's waiting mail",
        "Remove ended or dead sessions",
        "Install hooks and MCP servers (preview without --yes)",
        "Undo what install changed (preview without --yes)",
        "Handle an agent hook event (called by hooks)",
    ] {
        assertion = assertion.stdout(predicate::str::contains(description));
    }
}

#[test]
fn leak_check_accepts_multiple_file_and_directory_paths() {
    let env = TestEnv::new();
    let directory = TempDir::new().unwrap();
    let clean = directory.path().join("clean.md");
    let nested = directory.path().join("nested");
    std::fs::write(&clean, "Clean notes").unwrap();
    std::fs::create_dir(&nested).unwrap();
    let leak = nested.join("notes.md");
    std::fs::write(&leak, ["muxrift-", "leak-canary"].concat()).unwrap();
    env.leak_check()
        .arg(&clean)
        .arg(&nested)
        .assert()
        .code(1)
        .stdout(format!("{}:1\n", leak.display()));
}

#[test]
fn leak_patterns_are_only_the_generic_plaintext_list() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let contents = std::fs::read_to_string(root.join("scripts/leak-patterns.txt")).unwrap();
    let expected: Vec<_> = [
        ["muxrift-", "leak-canary"],
        ["~/.claude/", "sessions/"],
        ["/etc/", "machine-id"],
        ["CLAUDE_CODE_", "SESSION_ID"],
        ["CLAUDE_", "SESSION_ID"],
        ["hasTrustDialog", "Accepted"],
        ["harness", "/"],
        ["swapdex/", "slots"],
        ["codex-", "slots"],
        ["thread/", "queue/"],
        ["experimental", "Api"],
        ["computer-", "use"],
    ]
    .into_iter()
    .map(|parts| parts.concat())
    .collect();
    assert_eq!(contents.lines().collect::<Vec<_>>(), expected);
    let ignored = std::fs::read_to_string(root.join(".gitignore")).unwrap();
    assert!(ignored
        .lines()
        .any(|line| line == "scripts/leak-patterns.local"));
}

fn copy_leak_scripts(root: &std::path::Path) -> std::path::PathBuf {
    let directory = root.join("scripts");
    std::fs::create_dir(&directory).unwrap();
    for name in ["leak-check.sh", "leak-check.py", "leak-patterns.txt"] {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join(name);
        std::fs::copy(source, directory.join(name)).unwrap();
    }
    directory.join("leak-check.sh")
}

#[test]
fn leak_check_reads_extra_plain_patterns_from_the_environment_file() {
    let env = TestEnv::new();
    let root = TempDir::new().unwrap();
    let script = copy_leak_scripts(root.path());
    let patterns = root.path().join("extra-patterns.txt");
    std::fs::write(&patterns, "\nlocal-fixture-phrase\n\n").unwrap();
    let notes = root.path().join("notes.md");
    std::fs::write(&notes, "Clean\nLOCAL-FIXTURE-PHRASE\n").unwrap();
    env.command(Command::new("sh"))
        .arg(&script)
        .arg(root.path())
        .env("MUXRIFT_LEAK_PATTERNS_FILE", &patterns)
        .assert()
        .code(1)
        .stdout(format!("{}:2\n", notes.display()));
}

#[test]
fn leak_check_reads_extra_plain_patterns_from_the_local_file() {
    let env = TestEnv::new();
    let root = TempDir::new().unwrap();
    let script = copy_leak_scripts(root.path());
    std::fs::write(
        script.with_file_name("leak-patterns.local"),
        "local-fixture-phrase\n",
    )
    .unwrap();
    let notes = root.path().join("notes.md");
    std::fs::write(&notes, "Clean\nLOCAL-FIXTURE-PHRASE\n").unwrap();
    env.command(Command::new("sh"))
        .arg(&script)
        .arg(root.path())
        .assert()
        .code(1)
        .stdout(format!("{}:2\n", notes.display()));
}

#[test]
fn leak_check_reports_an_unreadable_explicit_patterns_file() {
    let env = TestEnv::new();
    env.leak_check()
        .arg(env.0.path())
        .env(
            "MUXRIFT_LEAK_PATTERNS_FILE",
            env.0.path().join("missing-patterns"),
        )
        .assert()
        .code(2)
        .stderr(predicate::str::contains("leak-check:"));
}

#[test]
fn leak_check_exclusions_are_relative_to_the_scanned_root() {
    let env = TestEnv::new();
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("target/checkout");
    std::fs::create_dir_all(root.join("target")).unwrap();
    let notes = root.join("notes.md");
    let canary = ["muxrift-", "leak-canary"].concat();
    std::fs::write(&notes, &canary).unwrap();
    std::fs::write(root.join("target/generated.md"), &canary).unwrap();
    for path in [&root, &notes] {
        env.leak_check()
            .arg(path)
            .assert()
            .code(1)
            .stdout(format!("{}:1\n", notes.display()));
    }
}

#[test]
fn send_help_and_readme_explain_rendered_limit_and_backlog_turns() {
    let env = TestEnv::new();
    let output = env
        .command(cargo_bin_cmd!("muxrift"))
        .args(["send", "--help"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let help = String::from_utf8(output).unwrap();
    let readme =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    let limits = readme
        .split("## Limits")
        .nth(1)
        .unwrap()
        .split("## Privacy")
        .next()
        .unwrap();
    for text in [&help, limits] {
        assert!(text.contains("4000"), "{text}");
        assert!(text.contains("rendered"), "{text}");
        assert!(text.contains("several turns"), "{text}");
        assert!(text.contains("idle Claude"), "{text}");
    }
}

#[test]
fn changelog_records_nested_sender_rendered_limit_and_plain_scanner_fixes() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/CHANGELOG.md")).unwrap();
    let unreleased = text.split("## Unreleased").nth(1).unwrap();
    for change in [
        "nested",
        "rendered envelope",
        "oversized first",
        "plain patterns",
        "scanned root",
        "several turns",
    ] {
        assert!(
            unreleased.contains(change),
            "missing change record: {change}"
        );
    }
}

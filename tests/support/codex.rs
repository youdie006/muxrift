use std::{
    env,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};

use super::Store;
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());
pub(crate) const SID: &str = "fixture-codex-session";

pub(crate) struct TestEnv {
    pub(crate) root: TempDir,
    previous: Vec<(&'static str, Option<OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl TestEnv {
    pub(crate) fn new() -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let root = TempDir::new().unwrap();
        let mut previous: Vec<_> = ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"]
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
        fs::create_dir(root.path().join("bin")).unwrap();
        let mut paths = vec![root.path().join("bin")];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        previous.push(("PATH", env::var_os("PATH")));
        env::set_var("PATH", env::join_paths(paths).unwrap());
        previous.push(("CODEX_RECORD", env::var_os("CODEX_RECORD")));
        env::set_var("CODEX_RECORD", root.path().join("calls"));
        previous.push((
            "MUXRIFT_TEST_CODEX_TIMEOUT_MS",
            env::var_os("MUXRIFT_TEST_CODEX_TIMEOUT_MS"),
        ));
        env::remove_var("MUXRIFT_TEST_CODEX_TIMEOUT_MS");
        previous.push(("CODEX_THREAD_ID", env::var_os("CODEX_THREAD_ID")));
        env::remove_var("CODEX_THREAD_ID");
        let result = Self {
            root,
            previous,
            _guard: guard,
        };
        result.fake_codex(0);
        result
    }

    pub(crate) fn fake_codex(&self, status: u8) {
        let script = self.root.path().join("bin/codex");
        fs::write(&script, format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" \"$@\" >> \"$CODEX_RECORD\"\nprintf 'queue unavailable\\nsecond diagnostic\\n' >&2\nexit {status}\n"
        )).unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o700)).unwrap();
    }

    pub(crate) fn home(&self) -> PathBuf {
        self.root.path().join("MUXRIFT_HOME")
    }
    pub(crate) fn cwd(&self) -> PathBuf {
        self.root.path().join("project")
    }
    pub(crate) fn store(&self) -> Store {
        Store::open(&self.home()).unwrap()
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

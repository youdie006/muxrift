//! Agent process identity checks.

/// Whether a non-zombie process exists with the recorded platform-specific start value.
/// Unreadable or disappeared processes are treated as dead.
pub fn alive(pid: u32, start: u64) -> bool {
    pid != 0 && process(pid).is_some_and(|process| process.start == start)
}

/// Find the nearest parent executable named claude, codex or node.
/// Returns its pid and opaque start value, or None outside an agent process tree.
pub fn current() -> Option<(u32, u64)> {
    let mut pid = process(std::process::id())?.parent;
    while pid != 0 {
        let process = process(pid)?;
        if matches!(process.name.as_str(), "claude" | "codex" | "node") {
            return Some((pid, process.start));
        }
        if process.parent == pid {
            return None;
        }
        pid = process.parent;
    }
    None
}

/// Return every readable ancestor's pid, opaque start value and process name, nearest first.
pub fn ancestors() -> Vec<(u32, u64, String)> {
    let mut ancestors = Vec::new();
    let Some(current) = process(std::process::id()) else {
        return ancestors;
    };
    let mut pid = current.parent;
    while pid != 0 && !ancestors.iter().any(|(seen, _, _)| *seen == pid) {
        let Some(parent) = process(pid) else {
            break;
        };
        ancestors.push((pid, parent.start, parent.name));
        pid = parent.parent;
    }
    ancestors
}

struct Process {
    parent: u32,
    start: u64,
    name: String,
}

#[cfg(target_os = "linux")]
fn process(pid: u32) -> Option<Process> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // A comm can itself contain spaces or closing parentheses.
    let (identity, rest) = stat.rsplit_once(") ")?;
    let (_, name) = identity.split_once('(')?;
    let mut fields = rest.split_whitespace();
    // Field 3: process state.
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    let parent = fields.next()?.parse().ok()?; // Field 4.
    let start = fields.nth(17)?.parse().ok()?; // Field 22, in clock ticks since boot.
    Some(Process {
        parent,
        start,
        name: name.into(),
    })
}

#[cfg(target_os = "macos")]
fn process(pid: u32) -> Option<Process> {
    let start = macos_start(pid)?;
    let output = ps(pid, "ppid=,state=,comm=")?;
    let (parent, rest) = output.trim().split_once(char::is_whitespace)?;
    let (state, command) = rest.trim_start().split_once(char::is_whitespace)?;
    if state.starts_with(['Z', 'X']) {
        return None;
    }
    let name = std::path::Path::new(command.trim()).file_name()?.to_str()?;
    // Do not combine ancestry from one process with a recycled pid's start time.
    if macos_start(pid)? != start {
        return None;
    }
    Some(Process {
        parent: parent.parse().ok()?,
        start,
        name: name.into(),
    })
}

#[cfg(target_os = "macos")]
fn macos_start(pid: u32) -> Option<u64> {
    let output = ps(pid, "lstart=")?;
    let start = chrono::NaiveDateTime::parse_from_str(output.trim(), "%a %b %e %T %Y").ok()?;
    u64::try_from(start.and_utc().timestamp()).ok()
}

#[cfg(target_os = "macos")]
fn ps(pid: u32, fields: &str) -> Option<String> {
    // By full path: without it, a PATH that lacks ps would make every session look dead.
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", fields, "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        // Epoch seconds must not depend on the caller's timezone or DST offset.
        .env("TZ", "UTC0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process(_pid: u32) -> Option<Process> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn exited_unreaped_child_is_not_alive() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let (zombie, start) = loop {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let (_, rest) = stat.rsplit_once(") ").unwrap();
            let fields: Vec<_> = rest.split_whitespace().collect();
            let start = fields[19].parse().unwrap();
            if fields[0] == "Z" || std::time::Instant::now() >= deadline {
                break (fields[0] == "Z", start);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let live = alive(pid, start);
        // Always reap before asserting, including on the RED run.
        child.wait().unwrap();
        assert!(zombie, "child did not become an unreaped zombie");
        assert!(!live, "zombie with matching pid/start was counted alive");
    }
}

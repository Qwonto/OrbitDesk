//! One explicit, local version probe. The client can veto a changed selection,
//! never supply the process, flags, environment, cwd or stdin to run.
use super::{checked_paths, display_path, project_path, validate_override, Control, Process, Tool};
use crate::project_profile::Store;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{atomic::Ordering, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);
const CAP: usize = 4096;
const CHANGED: &str = "Путь или источник CLI изменился. Обновите список и проверьте его заново.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    provider: String,
    workspace: String,
    cli_path: String,
    source: String,
}

#[derive(Serialize, Debug)]
pub struct Report {
    status: &'static str,
    version: Option<String>,
    elapsed_ms: u64,
}

impl Request {
    pub fn check(&self, store: &Store) -> Result<Report, (u16, &'static str)> {
        let tool = Tool::parse(&self.provider).map_err(|_| (400, "Выберите Codex или Claude."))?;
        let saved = if self.workspace.is_empty() {
            None
        } else {
            let path = project_path(&self.workspace).map_err(|e| (400, e))?;
            if path != self.workspace {
                return Err((409, CHANGED));
            }
            store.get(&path).map_err(|e| (503, e))?
        };
        let manual = saved.as_ref().and_then(|p| p.path_for(&self.provider));
        if let Some(path) = manual {
            validate_override(&self.provider, &self.workspace, path).map_err(|e| (400, e))?;
        }
        let choice = tool.executable(manual);
        let path = choice.path.ok_or((400, choice.issue))?;
        let resolved = if self.workspace.is_empty() {
            display_path(&path).ok_or((400, CHANGED))?
        } else {
            checked_paths(Path::new(&self.workspace), &path)
                .map_err(|e| (400, e))?
                .1
        };
        if resolved != self.cli_path || choice.source != self.source {
            return Err((409, CHANGED));
        }
        Ok(probe(tool, &path, LIMIT))
    }
}

// Only return a bounded numeric version and familiar prereleases, never raw
// CLI output (which may contain account details, paths or escape sequences).
fn version(tool: Tool, bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    for line in text.lines().take(12).map(str::trim) {
        let candidate = match tool {
            Tool::Codex => line
                .strip_prefix("codex-cli ")
                .or_else(|| line.strip_prefix("codex ")),
            Tool::Claude => line
                .strip_suffix(" (Claude Code)")
                .or_else(|| line.strip_prefix("Claude Code ")),
        };
        let Some(candidate) = candidate else { continue };
        let number = candidate.strip_prefix('v').unwrap_or(candidate);
        if number.len() > 48 {
            continue;
        }
        let (base, suffix) = number.split_once('-').unwrap_or((number, ""));
        let numeric =
            |s: &str| !s.is_empty() && s.len() <= 7 && s.bytes().all(|b| b.is_ascii_digit());
        if base.split('.').count() != 3 || !base.split('.').all(numeric) {
            continue;
        }
        if !suffix.is_empty() {
            let mut pieces = suffix.split('.');
            if !matches!(
                pieces.next(),
                Some("alpha" | "beta" | "rc" | "dev" | "preview")
            ) || !pieces.all(numeric)
            {
                continue;
            }
        } else if number.ends_with('-') {
            continue;
        }
        return Some(number.to_owned());
    }
    None
}

fn read_output(pipe: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut buffer = Vec::new();
    pipe.take((CAP + 1) as u64)
        .read_to_end(&mut buffer)
        .map_err(|_| "io")?;
    if buffer.len() > CAP {
        return Err("overflow");
    }
    Ok(buffer)
}

fn probe(tool: Tool, path: &Path, limit: Duration) -> Report {
    let control = Control::default();
    let start = Instant::now();
    let result = run(tool, path, &control, start, limit);
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let (status, version) = if control.wait_failed.load(Ordering::Acquire) {
        ("unconfirmed", None)
    } else {
        match result {
            Ok(number) => ("version", Some(number)),
            Err(code) => (code, None),
        }
    };
    Report {
        status,
        version,
        elapsed_ms,
    }
}

fn run(
    tool: Tool,
    path: &Path,
    control: &Control,
    start: Instant,
    limit: Duration,
) -> Result<String, &'static str> {
    let mut command = Command::new(path);
    command
        .arg("--version")
        .current_dir(path.parent().ok_or("spawn")?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("NO_COLOR", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    // Never inherit user API keys, debug flags or shell initialization hooks.
    for key in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "HOME",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut process = Process::new(command.spawn().map_err(|_| "spawn")?, control);
    let stdout = process.child.stdout.take().ok_or("io")?;
    let stderr = process.child.stderr.take().ok_or("io")?;
    let (tx, rx) = mpsc::channel();
    let other = tx.clone();
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send((0, read_output(stdout)));
        })
        .map_err(|_| "io")?;
    thread::Builder::new()
        .spawn(move || {
            let _ = other.send((1, read_output(stderr)));
        })
        .map_err(|_| "io")?;
    let mut output = [None, None];
    loop {
        if start.elapsed() >= limit {
            return Err("timeout");
        }
        while let Ok((i, result)) = rx.try_recv() {
            output[i] = Some(result?);
        }
        if let Some(status) = process.child.try_wait().map_err(|_| "io")? {
            if !status.success() {
                return Err("exit");
            }
            if output.iter().all(Option::is_some) {
                return output
                    .iter()
                    .flatten()
                    .find_map(|data| version(tool, data))
                    .ok_or("unknown");
            }
        }
        thread::sleep(Duration::from_millis(12));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_is_provider_specific_and_never_raw() {
        assert_eq!(
            version(Tool::Codex, b"warning\ncodex-cli 0.111.2-alpha.9\r\n").as_deref(),
            Some("0.111.2-alpha.9")
        );
        assert_eq!(
            version(Tool::Claude, b"2.3.8 (Claude Code)\n").as_deref(),
            Some("2.3.8")
        );
        assert_eq!(
            version(Tool::Claude, b"Claude Code v2.4.1").as_deref(),
            Some("2.4.1")
        );
        assert_eq!(version(Tool::Claude, b"codex-cli 1.0.0"), None);
        for bad in [
            "codex-cli 1.0.0 private",
            "codex-cli 5.2.1-secret_token",
            "codex-cli 1.0.0-rc.key",
            "codex-cli 1.2",
            "1.2.3",
            "codex 1.2.3-",
            "codex 1.2.3\x1b[0m",
        ] {
            assert_eq!(version(Tool::Codex, bad.as_bytes()), None);
        }
    }

    #[test]
    fn read_limits_each_pipe() {
        assert_eq!(read_output(std::io::repeat(0)).unwrap_err(), "overflow");
        assert_eq!(read_output(&vec![1u8; CAP][..]).unwrap().len(), CAP);
    }

    #[test]
    fn diagnostics_only_accept_a_displayed_selection() {
        for extra in ["prompt", "args", "model", "env", "path", "command"] {
            let data = serde_json::json!({"provider":"codex","workspace":"","cli_path":"","source":"path",extra:"test"});
            assert!(serde_json::from_value::<Request>(data).is_err());
        }
        let demo: Request = serde_json::from_value(
            serde_json::json!({"provider":"demo","workspace":"","cli_path":"","source":"path"}),
        )
        .unwrap();
        assert_eq!(demo.check(&Store::default()).unwrap_err().0, 400);
    }
}

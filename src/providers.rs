//! Local CLI adapters. No shell is involved, and no credentials are read by Orbit.
//! See docs/providers.md for host trust boundaries, layouts and version notes.
pub mod diagnostics;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(300);
const OUTPUT_LIMIT: usize = 1 << 20;
const ERROR_LIMIT: usize = 16 * 1024;
const MAX_INPUT: usize = 2 << 20;
const CANCELLED: &str = "Запуск отменён.";
const IO_FAILED: &str = "Не удалось обменяться данными с CLI. Проверьте версию и установку.";

/// Values shown to the user before launch. The server independently resolves
/// these on submit; the browser copy is only an optimistic concurrency check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preflight {
    pub workspace: String,
    pub cli_path: String,
    pub skills: Vec<String>,
}

/// Shared across the planner, workers and synthesis of one run.
#[derive(Default)]
pub struct Control {
    pub cancelled: AtomicBool,
    pub wait_failed: AtomicBool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub models: Vec<String>,
    /// Folder names only; discovery is advisory. The CLI controls actual skill loading.
    pub skills: Vec<String>,
    pub cli_path: String,
    pub source: &'static str,
    pub issue: &'static str,
}

struct BinaryChoice {
    path: Option<PathBuf>,
    source: &'static str,
    issue: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tool {
    Codex,
    Claude,
}

impl Tool {
    fn parse(name: &str) -> Result<Self, String> {
        match name {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            _ => Err("Неизвестный провайдер CLI.".into()),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex CLI",
            Self::Claude => "Claude Code",
        }
    }

    fn override_key(self) -> &'static str {
        match self {
            Self::Codex => "ORBIT_CODEX_EXE",
            Self::Claude => "ORBIT_CLAUDE_EXE",
        }
    }

    fn binary_name(self) -> String {
        format!("{}{}", self.id(), env::consts::EXE_SUFFIX)
    }

    fn descriptor(self, manual: Option<&str>, workspace: Option<&str>) -> Provider {
        let models = match self {
            Self::Codex => ["default", "gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.1-terra"],
            Self::Claude => ["default", "sonnet", "opus", "haiku"],
        };
        let selected = self.executable(manual);
        let (cli_path, issue) = match selected.path {
            Some(path) => {
                if let Some(workspace) = workspace {
                    match checked_paths(Path::new(workspace), &path) {
                        Ok((_, cli_path)) => (cli_path, ""),
                        Err(issue) => (String::new(), issue),
                    }
                } else {
                    match display_path(&path) {
                        Some(path) => (path, ""),
                        None => (String::new(), "Не удалось показать локальный путь CLI."),
                    }
                }
            }
            None => (String::new(), selected.issue),
        };
        Provider {
            id: self.id().into(),
            label: self.label().into(),
            available: !cli_path.is_empty(),
            models: models.into_iter().map(String::from).collect(),
            skills: discover_skills(self),
            cli_path,
            source: selected.source,
            issue,
        }
    }

    fn executable(self, manual: Option<&str>) -> BinaryChoice {
        // Never resolve a supplied name against the selected project, an empty
        // PATH segment, or a relative directory. A broken override fails closed.
        let hit = |path, source| BinaryChoice {
            path: Some(path),
            source,
            issue: "",
        };
        if let Some(manual) = manual {
            return self
                .find_in(Some(manual.into()), Vec::new())
                .map(|path| hit(path, "project"))
                .unwrap_or(BinaryChoice {
                    path: None,
                    source: "project",
                    issue:
                        "Сохранённый CLI недоступен. Измените путь или включите автоопределение.",
                });
        }
        if let Some(value) = env::var_os(self.override_key()) {
            return self.find_in(Some(value), Vec::new())
                .map(|path| hit(path, "environment"))
                .unwrap_or(BinaryChoice { path: None, source: "environment", issue: "Путь из переменной окружения недоступен. Исправьте его или укажите свой CLI." });
        }
        let dirs = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|d| local_absolute(d))
            .collect::<Vec<_>>();
        if let Some(path) = self.find_in(None, dirs) {
            return hit(path, "path");
        }
        if let Some(home) = home_dir() {
            if let Some(path) = self.find_in(None, vec![home.join(".local/bin")]) {
                return hit(path, "home");
            }
        }
        #[cfg(windows)]
        if let Some(root) = env::var_os("APPDATA") {
            if let Some(path) = self.find_in(None, vec![PathBuf::from(root).join("npm")]) {
                return hit(path, "npm");
            }
        }
        #[cfg(windows)]
        if self == Self::Codex {
            let from_local = env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|path| local_absolute(path))
                .and_then(|path| desktop_codex_executable(&path));
            if let Some(path) = from_local.or_else(|| {
                home_dir().and_then(|home| desktop_codex_executable(&home.join("AppData/Local")))
            }) {
                return hit(path, "desktop");
            }
        }
        BinaryChoice {
            path: None,
            source: "auto",
            issue: "CLI не найден. Укажите путь к установленной программе.",
        }
    }

    fn find_in(self, explicit: Option<OsString>, dirs: Vec<PathBuf>) -> Option<PathBuf> {
        let name = self.binary_name();
        if let Some(value) = explicit {
            let path = PathBuf::from(value);
            let file = path.file_name()?.to_str()?;
            if !file.eq_ignore_ascii_case(&name) {
                return None;
            }
            return checked_binary(path);
        }
        for dir in dirs.into_iter().filter(|d| local_absolute(d)) {
            if let Some(path) = checked_binary(dir.join(&name)) {
                return Some(path);
            }
            #[cfg(windows)]
            if self == Self::Codex {
                // Npm shims are .cmd/.ps1. Do not execute or parse them.
                for path in npm_codex_paths(&dir, cfg!(target_arch = "aarch64")) {
                    if let Some(path) = checked_binary(path) {
                        return Some(path);
                    }
                }
            }
        }
        None
    }

    fn arguments(self, model: &str) -> Result<Vec<String>, String> {
        if !valid_model(model) {
            return Err("Недопустимый идентификатор модели.".into());
        }
        let mut args = match self {
            Self::Codex => vec![
                "exec",
                "--ephemeral",
                "--sandbox",
                "read-only",
                "--ignore-user-config",
                "--color",
                "never",
                "-c",
                "approval_policy=\"never\"",
                "-c",
                "web_search=\"disabled\"",
            ],
            Self::Claude => vec![
                "--print",
                "--input-format",
                "text",
                "--output-format",
                "json",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "Read,Glob,Grep,Skill",
                "--strict-mcp-config",
                "--disallowedTools",
                "mcp__*",
                "--setting-sources",
                "user",
                "--settings",
                r#"{"disableAllHooks":true,"disableSkillShellExecution":true,"autoMemoryEnabled":false}"#,
                "--max-turns",
                "16",
                "--no-session-persistence",
            ],
        };
        if !model.is_empty() && model != "default" {
            args.extend(["--model", model]);
        }
        if self == Self::Codex {
            args.push("-");
        }
        Ok(args.into_iter().map(String::from).collect())
    }

    fn parse_answer(self, raw: &[u8]) -> Result<String, String> {
        let text = std::str::from_utf8(raw)
            .map_err(|_| "CLI вернул данные не в кодировке UTF-8.")?
            .trim();
        let reply = match self {
            Self::Codex => text.to_owned(),
            Self::Claude => {
                let envelope: serde_json::Value = serde_json::from_str(text)
                    .map_err(|_| "Claude Code вернул неожиданный ответ. Проверьте версию CLI.")?;
                if envelope.get("is_error").and_then(|v| v.as_bool()) == Some(true)
                    || envelope
                        .get("subtype")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s != "success")
                {
                    return Err(diagnose(self, raw, &[]));
                }
                envelope
                    .get("result")
                    .and_then(|v| v.as_str())
                    .ok_or("Claude Code не вернул текст результата.")?
                    .trim()
                    .to_owned()
            }
        };
        if reply.is_empty() {
            Err(format!("{} не вернул текст результата.", self.label()))
        } else {
            Ok(reply)
        }
    }
}

pub fn list(workspace: Option<&str>, manual: [Option<&str>; 2]) -> Vec<Provider> {
    vec![
        Provider {
            id: "demo".into(),
            label: "Демо".into(),
            available: true,
            models: vec!["default".into()],
            skills: Vec::new(),
            cli_path: String::new(),
            source: "demo",
            issue: "",
        },
        Tool::Codex.descriptor(manual[0], workspace),
        Tool::Claude.descriptor(manual[1], workspace),
    ]
}

/// A model ID is an argv value, never a set of flags. Also reject whitespace
/// and initial '-' so neither CLI can reinterpret a custom model as an option.
pub fn valid_model(model: &str) -> bool {
    model.is_empty()
        || (model.len() <= 128
            && model.as_bytes()[0].is_ascii_alphanumeric()
            && model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b)))
}

// Conservative checks for obvious pasted tokens. This cannot identify every
// credential; the UI still requires a trusted project free of secrets.
pub(crate) fn looks_like_secret(text: &str) -> bool {
    text.lines()
        .any(|line| line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----"))
        || text
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            .any(|token| {
                token.len() >= 28
                    && ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-"]
                        .iter()
                        .any(|prefix| token.starts_with(prefix))
            })
}

fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| local_absolute(p))
}

#[cfg(windows)]
pub(crate) fn local_absolute(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    if !path.is_absolute() {
        return false;
    }
    let letter = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return false,
        },
        _ => return false,
    };
    // Exclude mapped network drives as well as UNC paths before probing for
    // executables, project folders or skill metadata.
    let root = [u16::from(letter), 58, 92, 0];
    // SAFETY: a live, NUL-terminated drive root, e.g. C:\.
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6)
}

#[cfg(not(windows))]
pub(crate) fn local_absolute(path: &Path) -> bool {
    path.is_absolute()
}

fn checked_binary(path: PathBuf) -> Option<PathBuf> {
    if !local_absolute(&path) || !path.is_file() {
        return None;
    }
    let path = fs::canonicalize(path).ok()?;
    if !local_absolute(&path) {
        return None;
    }
    #[cfg(windows)]
    if !path.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata().ok()?.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    Some(path)
}

/// Codex Desktop bundles a native CLI outside PATH. Versions are installed in
/// direct children with hexadecimal build IDs, not in the user's project.
#[cfg(any(windows, test))]
fn desktop_codex_executable(local: &Path) -> Option<PathBuf> {
    if !local_absolute(local) {
        return None;
    }
    let bin = fs::canonicalize(local.join("OpenAI/Codex/bin")).ok()?;
    if !local_absolute(&bin) {
        return None;
    }
    let inside = |p| checked_binary(p).filter(|exe| exe.starts_with(&bin));
    if let Some(exe) = inside(bin.join("codex.exe")) {
        return Some(exe);
    }
    fs::read_dir(&bin)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            let label = entry.file_name();
            let label = label.to_str().unwrap_or_default();
            (8..=64).contains(&label.len())
                && label.bytes().all(|c| c.is_ascii_hexdigit())
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .filter_map(|entry| inside(entry.path().join("codex.exe")))
        .max_by_key(|file| {
            (
                file.metadata().and_then(|m| m.modified()).ok(),
                file.clone(),
            )
        })
}

#[cfg(any(windows, test))]
fn npm_codex_paths(dir: &Path, arm64: bool) -> [PathBuf; 3] {
    let (pkg, triple) = if arm64 {
        ("codex-win32-arm64", "aarch64-pc-windows-msvc")
    } else {
        ("codex-win32-x64", "x86_64-pc-windows-msvc")
    };
    let scope = dir.join("node_modules/@openai");
    let base = scope.join("codex");
    let suffix = Path::new("vendor").join(triple).join("codex/codex.exe");
    [
        base.join("node_modules/@openai").join(pkg).join(&suffix),
        scope.join(pkg).join(&suffix),
        base.join(suffix),
    ]
}

fn skill_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !looks_like_secret(s)
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn scan_skills(dirs: &[PathBuf]) -> Vec<String> {
    // Limit each read. No walking the selected project here, no symlinks,
    // shell commands, parsing manifests, or exposing their contents over HTTP.
    let mut names = BTreeSet::new();
    for dir in dirs {
        if !local_absolute(dir) || dir.is_symlink() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.take(512).flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|s| skill_name(s)) else {
                continue;
            };
            if fs::symlink_metadata(entry.path().join("SKILL.md")).is_ok_and(|m| m.is_file()) {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().take(128).collect()
}

fn discover_skills(tool: Tool) -> Vec<String> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let dirs = match tool {
        Tool::Codex => {
            let legacy = env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("skills");
            vec![home.join(".agents/skills"), legacy]
        }
        Tool::Claude => {
            let dir = env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("skills");
            vec![dir.clone(), dir.join("synced")]
        }
    };
    scan_skills(&dirs)
}

/// Canonical paths are validated before stripping Windows' extended-length
/// prefix. Passing the ordinary drive form keeps the CLI and UI in agreement.
fn display_path(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    #[cfg(windows)]
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if path.chars().any(char::is_control) || looks_like_secret(path) {
        return None;
    }
    Some(path.to_owned())
}

pub(crate) fn project_path(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    let dir = Path::new(raw);
    if raw.len() > 4096
        || raw.starts_with(r"\\")
        || raw.starts_with("//")
        || raw.chars().any(char::is_control)
        || looks_like_secret(raw)
        || !local_absolute(dir)
        || dir.parent().is_none()
    {
        return Err("Укажите полный локальный путь к папке проекта, не к корню диска.");
    }
    let path = fs::canonicalize(dir)
        .ok()
        .filter(|p| local_absolute(p) && p.parent().is_some() && p.is_dir())
        .ok_or("Папка проекта недоступна.")?;
    display_path(&path).ok_or("Проверьте локальный путь к папке проекта.")
}

pub(crate) fn validate_override(
    provider: &str,
    workspace: &str,
    manual: &str,
) -> Result<(), &'static str> {
    let tool = Tool::parse(provider).map_err(|_| "Неизвестный провайдер.")?;
    if manual.len() > 4096
        || manual.starts_with(r"\\")
        || manual.starts_with("//")
        || manual.chars().any(char::is_control)
        || looks_like_secret(manual)
    {
        return Err("Укажите полный локальный путь к исполняемому файлу CLI.");
    }
    let found = tool.find_in(Some(manual.into()), Vec::new())
        .ok_or("Укажите существующий локальный исполняемый файл с именем codex.exe или claude.exe (Windows), либо codex или claude (Linux).")?;
    checked_paths(Path::new(workspace), &found)?;
    Ok(())
}

fn checked_paths(workspace: &Path, binary: &Path) -> Result<(String, String), &'static str> {
    let invalid = "Проверьте локальные пути к проекту и CLI.";
    if !local_absolute(workspace) || !local_absolute(binary) {
        return Err(invalid);
    }
    let workspace = fs::canonicalize(workspace)
        .ok()
        .filter(|p| local_absolute(p) && p.parent().is_some() && p.is_dir())
        .ok_or("Папка проекта недоступна.")?;
    let binary = checked_binary(binary.to_owned()).ok_or("Исполняемый файл CLI недоступен.")?;
    if binary.starts_with(&workspace) {
        return Err("Для безопасности установите CLI вне папки проекта.");
    }
    let workspace = display_path(&workspace).ok_or(invalid)?;
    let binary = display_path(&binary).ok_or(invalid)?;
    Ok((workspace, binary))
}

/// Metadata only: no CLI, login probe, model call, or project file reads.
pub fn resolve(
    provider: &str,
    workspace: &Path,
    manual: Option<&str>,
) -> Result<Preflight, &'static str> {
    let tool = Tool::parse(provider).map_err(|_| "Неизвестный провайдер.")?;
    if let Some(manual) = manual {
        validate_override(
            provider,
            &display_path(workspace).ok_or("Проверьте рабочую папку.")?,
            manual,
        )?;
    }
    let selected = tool.executable(manual);
    let binary = selected.path.ok_or(selected.issue)?;
    let (workspace, cli_path) = checked_paths(workspace, &binary)?;
    let skills = discover_skills(tool).into_iter().take(100).collect();
    Ok(Preflight {
        workspace,
        cli_path,
        skills,
    })
}

pub fn invoke(
    provider: &str,
    model: &str,
    preflight: &Preflight,
    prompt: &str,
    control: &Control,
) -> Result<String, String> {
    if control.cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let tool = Tool::parse(provider)?;
    let args = tool.arguments(model)?;
    if prompt.trim().is_empty() || prompt.len() > MAX_INPUT || prompt.contains('\0') {
        return Err("Пустой или слишком длинный запрос для CLI.".into());
    }
    // Pin the executable throughout this run. If a link is redirected or the
    // project moves, fail closed instead of resolving PATH a second time.
    let (workspace, binary) = checked_paths(
        Path::new(&preflight.workspace),
        Path::new(&preflight.cli_path),
    )?;
    if workspace != preflight.workspace || binary != preflight.cli_path {
        return Err("Путь к проекту или CLI изменился. Проверьте выбор заново.".into());
    }
    let mut command = Command::new(binary);
    command.current_dir(workspace).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Don't flash a console window for each worker.
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    execute(tool, command, prompt, control, TIME_LIMIT)
}

/// Never include raw stderr or a failing model response in an HTTP error.
/// CLIs can echo the original prompt, bearer tokens or data from project files.
fn diagnose(tool: Tool, stdout: &[u8], stderr: &[u8]) -> String {
    let err =
        String::from_utf8_lossy(&stderr[..stderr.len().min(ERROR_LIMIT)]).to_ascii_lowercase();
    let out =
        String::from_utf8_lossy(&stdout[..stdout.len().min(ERROR_LIMIT)]).to_ascii_lowercase();
    let contains = |keys: &[&str]| {
        keys.iter()
            .any(|key| err.contains(key) || out.contains(key))
    };
    let reason = if contains(&[
        "not logged",
        "authentication",
        "not authenticated",
        "unauthorized",
        "invalid api key",
        "login required",
        "sign in",
        "please run /login",
    ]) {
        "проверьте вход в CLI в отдельном терминале."
    } else if contains(&[
        "not inside a trusted directory",
        "git repo",
        "git repository",
        "not a git",
    ]) {
        "выберите доверенный проект Git."
    } else if contains(&["quota", "rate limit", "usage limit", "credit balance"]) {
        "проверьте лимиты и баланс у провайдера."
    } else if contains(&[
        "unsupported model",
        "model not found",
        "invalid model",
        "model is not supported",
    ]) {
        "модель недоступна. Попробуйте модель по умолчанию."
    } else if contains(&[
        "unexpected argument",
        "unknown option",
        "unrecognized option",
        "unknown argument",
    ]) {
        "текущая версия не поддерживает необходимые параметры. Обновите CLI."
    } else if contains(&["max_turns", "max turns"]) {
        "достигнут лимит шагов. Сузьте задачу."
    } else {
        "ошибка CLI. Проверьте версию, вход, модель и доступ к проекту в терминале."
    };
    format!("{}: {reason}", tool.label())
}

/// Windows: a job lets us request cancellation of CLI subprocesses too. The
/// direct CLI is always reaped even if membership is prohibited by another job.
#[cfg(windows)]
mod win_job {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;
    use std::ptr::null;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
    }

    pub struct Job(OwnedHandle);
    impl Job {
        pub fn attach(child: &Child) -> Option<Self> {
            // SAFETY: null attributes/name create a fresh anonymous kernel job.
            // Non-null handles are owned here once, and both handles remain live
            // and borrowed for the synchronous assignment call.
            unsafe {
                let raw = CreateJobObjectW(null(), null());
                if raw.is_null() {
                    return None;
                }
                let job = OwnedHandle::from_raw_handle(raw);
                (AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0)
                    .then_some(Self(job))
            }
        }
        pub fn stop(&self) {
            // SAFETY: self owns a valid job handle during this call.
            unsafe {
                TerminateJobObject(self.0.as_raw_handle(), 1);
            }
        }
    }
}

struct Process<'a> {
    child: Child,
    control: &'a Control,
    #[cfg(windows)]
    job: Option<win_job::Job>,
}

impl<'a> Process<'a> {
    fn new(child: Child, control: &'a Control) -> Self {
        Self {
            control,
            #[cfg(windows)]
            job: win_job::Job::attach(&child),
            child,
        }
    }
}

impl Drop for Process<'_> {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.stop();
        }
        // Child::kill is a no-op on an exited/reaped child. wait() also
        // avoids zombies on the timeout, cancellation and I/O error paths.
        let _ = self.child.kill();
        loop {
            match self.child.wait() {
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    // Never acknowledge a confirmed cancellation if the OS
                    // couldn't confirm that a direct child has exited.
                    self.control.wait_failed.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
}

fn capture_stdout(reader: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take(OUTPUT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO_FAILED)?;
    if bytes.len() > OUTPUT_LIMIT {
        return Err("Ответ CLI превысил 1 МиБ. Сузьте задачу.");
    }
    Ok(bytes)
}

fn capture_stderr(mut reader: impl Read) -> Vec<u8> {
    // Drain even if progress logs are large; do not hang on a full pipe.
    let mut bytes = Vec::new();
    let _ = (&mut reader)
        .take(ERROR_LIMIT as u64)
        .read_to_end(&mut bytes);
    let _ = io::copy(&mut reader, &mut io::sink());
    bytes
}

enum PipeEvent {
    Input(bool),
    Output(Result<Vec<u8>, &'static str>),
    Diagnostic(Vec<u8>),
}

fn execute(
    tool: Tool,
    mut command: Command,
    prompt: &str,
    control: &Control,
    limit: Duration,
) -> Result<String, String> {
    if control.cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    let started = Instant::now();
    let mut process = Process::new(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| {
                format!(
                    "Не удалось запустить {}. Проверьте права на исполняемый файл.",
                    tool.label()
                )
            })?,
        control,
    );
    let mut stdin = process.child.stdin.take().ok_or(IO_FAILED)?;
    let stdout = process.child.stdout.take().ok_or(IO_FAILED)?;
    let stderr = process.child.stderr.take().ok_or(IO_FAILED)?;
    let input = prompt.as_bytes().to_vec();
    let (tx, rx) = mpsc::channel();
    let input_tx = tx.clone();
    let output_tx = tx.clone();
    // Read and write concurrently so a provider that emits output before
    // accepting a long prompt, or hangs during startup, cannot block Stop.
    thread::Builder::new()
        .spawn(move || {
            let written = stdin.write_all(&input).is_ok();
            drop(stdin);
            let _ = input_tx.send(PipeEvent::Input(written));
        })
        .map_err(|_| IO_FAILED)?;
    thread::Builder::new()
        .spawn(move || {
            let _ = output_tx.send(PipeEvent::Output(capture_stdout(stdout)));
        })
        .map_err(|_| IO_FAILED)?;
    thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(PipeEvent::Diagnostic(capture_stderr(stderr)));
        })
        .map_err(|_| IO_FAILED)?;

    let mut output: Option<Vec<u8>> = None;
    let mut diagnostic: Option<Vec<u8>> = None;
    let mut written = None;
    let mut exited = None;
    const POLL: Duration = Duration::from_millis(40);
    loop {
        if control.cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        if started.elapsed() >= limit {
            return Err(format!(
                "{}: истекло время ожидания ({} с).",
                tool.label(),
                limit.as_secs()
            ));
        }
        if exited.is_none() {
            if let Some(status) = process.child.try_wait().map_err(|_| IO_FAILED)? {
                exited = Some((status, Instant::now()));
            }
        }
        let done = output.is_some() && diagnostic.is_some() && written.is_some();
        if let Some((status, when)) = exited {
            if done {
                let output = output.ok_or(IO_FAILED)?;
                if !status.success() {
                    return Err(diagnose(tool, &output, &diagnostic.ok_or(IO_FAILED)?));
                }
                if written != Some(true) {
                    return Err(IO_FAILED.into());
                }
                return tool.parse_answer(&output);
            }
            // A detached descendant may keep a handle open after the CLI exits.
            if when.elapsed() > Duration::from_secs(2) {
                return Err(IO_FAILED.into());
            }
        }
        if done {
            thread::sleep(POLL);
            continue;
        }
        match rx.recv_timeout(POLL) {
            Ok(PipeEvent::Input(ok)) => written = Some(ok),
            Ok(PipeEvent::Output(result)) => output = Some(result?),
            Ok(PipeEvent::Diagnostic(data)) => diagnostic = Some(data),
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => return Err(IO_FAILED.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn discovers_the_native_cli_bundled_with_codex_desktop() {
        let local = std::env::temp_dir().join(format!(
            "orbit-desktop-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = local.join("OpenAI/Codex/bin");
        let known = bin.join("9e1da79431da526b").join("codex.exe");
        let rejected = bin.join("unrelated-project").join("codex.exe");
        for exe in [&known, &rejected] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, b"fixture, not executed").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        assert_eq!(
            super::desktop_codex_executable(&local),
            Some(std::fs::canonicalize(&known).unwrap())
        );
        std::fs::remove_file(known).unwrap();
        assert_eq!(super::desktop_codex_executable(&local), None);
        std::fs::remove_dir_all(local).unwrap();
    }

    use super::*;
    #[cfg(unix)]
    use std::sync::Arc;

    #[test]
    fn only_known_providers_and_model_ids() {
        for name in ["demo", "../codex", "other", "powershell", "claude.exe"] {
            assert!(Tool::parse(name).is_err());
        }
        for id in ["", "default", "gpt-6.3-astra", "vendor/name:2026.1", "opus"] {
            assert!(valid_model(id), "{id}");
        }
        for id in ["--tools", "a --bad", "foo\nbar", "a&b", "$x", "a\0b", "/a"] {
            assert!(!valid_model(id), "{id}");
        }
        assert!(!valid_model(&"a".repeat(129)));
        assert!(Tool::Claude.arguments("--print").is_err());
    }

    #[test]
    fn arguments_forbid_implicit_edits_and_never_request_cli_auth() {
        for (tool, option, mode) in [
            (Tool::Codex, "--sandbox", "read-only"),
            (Tool::Claude, "--tools", "Read,Glob,Grep,Skill"),
        ] {
            let args = tool.arguments("default").unwrap();
            assert!(args.windows(2).any(|w| w == [option, mode]));
            assert!(!args
                .iter()
                .any(|a| a == "--model" || a.contains("bypass") || a == "login"));
            let selected = tool.arguments("custom-1").unwrap();
            assert!(selected.windows(2).any(|w| w == ["--model", "custom-1"]));
        }
        assert_eq!(Tool::Codex.arguments("").unwrap().last().unwrap(), "-");
    }

    #[test]
    fn windows_npm_layout_uses_direct_native_binary() {
        let root = Path::new("mock");
        for (arm64, arch) in [(true, "aarch64"), (false, "x86_64")] {
            let variants = npm_codex_paths(root, arm64);
            for p in variants {
                assert!(p.ends_with(format!("vendor/{arch}-pc-windows-msvc/codex/codex.exe")));
            }
        }
        assert!(Tool::Codex
            .find_in(Some("codex.cmd".into()), Vec::new())
            .is_none());
        assert!(Tool::Claude
            .find_in(None, vec![".".into(), "../bin".into()])
            .is_none());
    }

    #[test]
    fn skills_are_bounded_folder_names_not_manifest_contents() {
        let base = env::temp_dir().join(format!(
            "orbit-skills-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&base).unwrap();
        for name in [
            "design-sprint",
            "review_1",
            "empty",
            "do not send",
            ".hidden",
        ] {
            let dir = base.join(name);
            fs::create_dir(&dir).unwrap();
            if name != "empty" {
                fs::write(dir.join("SKILL.md"), b"PRIVATE BODY").unwrap();
            }
        }
        assert_eq!(
            scan_skills(&[base.clone(), base.clone()]),
            ["design-sprint", "review_1"]
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn claude_envelope_and_plain_codex_text_are_not_mixed() {
        let json = br#"{"type":"result","subtype":"success","result":"{\"tasks\":[]}","cost":1}"#;
        assert_eq!(Tool::Claude.parse_answer(json).unwrap(), r#"{"tasks":[]}"#);
        assert!(Tool::Claude.parse_answer(b"not-json").is_err());
        assert!(Tool::Claude
            .parse_answer(br#"{"result":"private","is_error":true}"#)
            .is_err());
        assert_eq!(Tool::Codex.parse_answer(b"  answer\n").unwrap(), "answer");
        assert!(Tool::Codex.parse_answer(b"  ").is_err());
        assert!(Tool::Codex.parse_answer(b"\xFF").is_err());
    }

    #[test]
    fn diagnostic_never_echoes_credentials_or_untrusted_messages() {
        let error = diagnose(
            Tool::Claude,
            b"private prompt / user",
            b"Not logged in: FAKE_SECRET",
        );
        assert!(error.contains("вход"));
        assert!(!error.contains("private") && !error.contains("FAKE_SECRET"));
    }

    #[test]
    fn paths_and_skill_labels_do_not_expose_obvious_credentials() {
        let marker = format!("ghp_{}", "a".repeat(36));
        assert!(!skill_name(&marker));
        assert!(display_path(&Path::new("folder").join(marker)).is_none());
        assert!(display_path(Path::new("line\nbreak")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn redirected_project_and_embedded_executable_are_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = env::temp_dir().join(format!("orbit-pin-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let project = root.join("original");
        let alternate = root.join("other");
        let binary = root.join("codex");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&alternate).unwrap();
        fs::write(&binary, b"fixture, not executed").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(checked_paths(&root, &binary).is_err());
        let (workspace, cli_path) = checked_paths(&project, &binary).unwrap();
        let verified = Preflight {
            workspace,
            cli_path,
            skills: vec![],
        };
        fs::remove_dir(&project).unwrap();
        symlink(&alternate, &project).unwrap();
        let err = invoke("codex", "default", &verified, "test", &Control::default()).unwrap_err();
        assert!(err.contains("изменился"), "{err}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_are_bounded() {
        assert!(capture_stdout(io::repeat(b'x')).is_err());
        assert_eq!(
            capture_stdout(io::repeat(b'x').take(OUTPUT_LIMIT as u64))
                .unwrap()
                .len(),
            OUTPUT_LIMIT
        );
        assert_eq!(
            capture_stderr(io::repeat(b'x').take(100_000)).len(),
            ERROR_LIMIT
        );
    }

    #[test]
    fn never_spawn_when_cancelled() {
        let stop = Control::default();
        stop.cancelled.store(true, Ordering::Release);
        assert_eq!(
            invoke("codex", "", &Preflight::default(), "Hi", &stop).unwrap_err(),
            CANCELLED
        );
    }

    #[cfg(unix)]
    #[test]
    fn pipes_unicode_and_long_prompts_as_stdin_instead_of_arguments() {
        let prompt = "Жидкое стекло & | < > ; '$model'\n".repeat(9000);
        let text = execute(
            Tool::Codex,
            Command::new("/bin/cat"),
            &prompt,
            &Control::default(),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(text, prompt.trim());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_and_stop_interrupt_a_blocked_stdin_writer() {
        let input = "f".repeat(1 << 20);
        for manual in [true, false] {
            let flag = Arc::new(Control::default());
            let clone = flag.clone();
            let limit = if manual {
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(100));
                    clone.cancelled.store(true, Ordering::Release);
                });
                Duration::from_secs(5)
            } else {
                Duration::from_millis(100)
            };
            let mut command = Command::new("/bin/sleep");
            command.arg("8");
            let start = Instant::now();
            let err = execute(Tool::Claude, command, &input, &flag, limit).unwrap_err();
            assert!(start.elapsed() < Duration::from_secs(3));
            assert_eq!(err == CANCELLED, manual);
            if !manual {
                assert!(err.contains("истекло"));
            }
        }
    }
}

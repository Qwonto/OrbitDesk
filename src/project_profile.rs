//! Explicitly saved project preferences, in the per-user app config directory.
//! Never persists prompts, provider responses, tokens, skills, or project files.
use crate::{providers, scheduler::MAX_AGENTS};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const LIMIT: usize = 256 * 1024;
const MAX_PROJECTS: usize = 20;
const READ_ERROR: &str = "Не удалось прочитать локальные профили. Файл не изменён.";
const SAVE_ERROR: &str = "Не удалось сохранить локальный профиль.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub workspace: String,
    pub provider: String,
    pub model: String,
    pub max_agents: usize,
    pub codex_path: String,
    pub claude_path: String,
}

impl Profile {
    pub fn path_for(&self, provider: &str) -> Option<&str> {
        let value = match provider {
            "codex" => &self.codex_path,
            "claude" => &self.claude_path,
            _ => return None,
        };
        (!value.is_empty()).then_some(value)
    }

    fn normalize(&mut self) -> Result<(), &'static str> {
        self.workspace = providers::project_path(&self.workspace)?;
        self.codex_path = self.codex_path.trim().trim_matches('"').to_owned();
        self.claude_path = self.claude_path.trim().trim_matches('"').to_owned();
        self.model = self.model.trim().to_owned();
        if self.model.is_empty() || self.provider == "demo" {
            self.model = "default".into();
        }
        if !matches!(self.provider.as_str(), "demo" | "codex" | "claude")
            || !providers::valid_model(&self.model)
            || providers::looks_like_secret(&self.model)
            || !(1..=MAX_AGENTS).contains(&self.max_agents)
        {
            return Err("Проверьте провайдера, модель и лимит агентов.");
        }
        for id in ["codex", "claude"] {
            if let Some(path) = self.path_for(id) {
                providers::validate_override(id, &self.workspace, path)?;
            }
        }
        Ok(())
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    list: Vec<Profile>, // most recently explicitly saved first
}

#[derive(Default)]
pub(crate) struct Store {
    path: Option<PathBuf>,
    gate: Mutex<()>,
}

fn same_path(a: &str, b: &str) -> bool {
    // Both paths came from canonical directory handles, including their
    // filesystem casing. Compare them exactly even for case-sensitive NTFS.
    a == b
}

fn safe_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
        && fs::canonicalize(path).is_ok_and(|p| providers::local_absolute(&p))
}

impl Store {
    pub fn open() -> Self {
        #[cfg(windows)]
        let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(not(windows))]
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| providers::local_absolute(p))
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
        let path = base
            .filter(|p| providers::local_absolute(p) && p.parent().is_some())
            .map(|p| p.join("OrbitDesk").join("profiles-v1.json"));
        Self {
            path,
            gate: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<Profiles, &'static str> {
        let Some(path) = &self.path else {
            return Ok(Profiles::default());
        };
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Profiles::default()),
            Err(_) => return Err(READ_ERROR),
        };
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || !path.parent().is_some_and(safe_folder)
            || metadata.len() > LIMIT as u64
        {
            return Err(READ_ERROR);
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|_| READ_ERROR)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| READ_ERROR)?;
        if bytes.len() > LIMIT {
            return Err(READ_ERROR);
        }
        let profiles: Profiles = serde_json::from_slice(&bytes).map_err(|_| READ_ERROR)?;
        if profiles.list.len() > MAX_PROJECTS {
            return Err(READ_ERROR);
        }
        // A manually edited configuration is not trusted just because it is on disk.
        // No validated CLI or project path is ever lifted from this file unchecked.
        if profiles.list.iter().any(|p| {
            p.workspace.len() > 4096
                || p.workspace.chars().any(char::is_control)
                || providers::looks_like_secret(&p.workspace)
                || p.model.len() > 128
                || !providers::valid_model(&p.model)
                || providers::looks_like_secret(&p.model)
                || !matches!(p.provider.as_str(), "demo" | "codex" | "claude")
                || !(1..=MAX_AGENTS).contains(&p.max_agents)
                || [&p.codex_path, &p.claude_path].iter().any(|path| {
                    path.len() > 4096
                        || path.chars().any(char::is_control)
                        || providers::looks_like_secret(path)
                        || (!path.is_empty() && !providers::local_absolute(Path::new(path)))
                })
        }) {
            return Err(READ_ERROR);
        }
        Ok(profiles)
    }

    fn write(&self, profiles: &Profiles) -> Result<(), &'static str> {
        let path = self
            .path
            .as_ref()
            .ok_or("Недоступна папка настроек пользователя.")?;
        let dir = path.parent().ok_or(SAVE_ERROR)?;
        fs::create_dir_all(dir).map_err(|_| SAVE_ERROR)?;
        if !safe_folder(dir) {
            return Err(SAVE_ERROR);
        }
        let bytes = serde_json::to_vec_pretty(profiles).map_err(|_| SAVE_ERROR)?;
        if bytes.len() > LIMIT {
            return Err("Локальные профили превышают допустимый размер.");
        }
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|_| SAVE_ERROR)?;
        let scratch = dir.join(format!(".profiles-{:016x}.tmp", u64::from_ne_bytes(random)));
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&scratch).map_err(|_| SAVE_ERROR)?;
        let written = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if written.and_then(|_| fs::rename(&scratch, path)).is_err() {
            let _ = fs::remove_file(scratch);
            return Err(SAVE_ERROR);
        }
        Ok(())
    }

    pub fn last_workspace(&self) -> Result<String, &'static str> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        Ok(self
            .read()?
            .list
            .into_iter()
            .find_map(|p| providers::project_path(&p.workspace).ok())
            .unwrap_or_default())
    }

    pub fn get(&self, path: &str) -> Result<Option<Profile>, &'static str> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        Ok(self
            .read()?
            .list
            .into_iter()
            .find(|p| same_path(&p.workspace, path)))
    }

    pub fn save(&self, mut profile: Profile) -> Result<Profile, &'static str> {
        profile.normalize()?;
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut profiles = self.read()?;
        profiles
            .list
            .retain(|p| !same_path(&p.workspace, &profile.workspace));
        if profiles.list.len() == MAX_PROJECTS {
            return Err("Сохранено 20 профилей. Сначала удалите один ненужный профиль.");
        }
        profiles.list.insert(0, profile.clone());
        self.write(&profiles)?;
        Ok(profile)
    }

    pub fn forget(&self, workspace: &str) -> Result<(), &'static str> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut profiles = self.read()?;
        let n = profiles.list.len();
        profiles
            .list
            .retain(|p| !same_path(&p.workspace, workspace));
        if n != profiles.list.len() {
            self.write(&profiles)?;
        }
        Ok(())
    }
}

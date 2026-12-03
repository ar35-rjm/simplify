use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// Recreate saved groups when the application or UI starts.
    #[serde(default)]
    pub restore_on_startup: bool,
    /// Desired group state, keyed by the raw (unsanitized) group name.
    #[serde(default)]
    pub groups: Vec<GroupConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupConfig {
    pub name: String,
    #[serde(default)]
    pub members: Vec<String>,
}

impl Config {
    pub fn group(&self, name: &str) -> Option<&GroupConfig> {
        self.groups.iter().find(|g| g.name == name)
    }

    pub fn upsert_group(&mut self, name: &str, members: Vec<String>) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.name == name) {
            group.members = members;
        } else {
            self.groups.push(GroupConfig {
                name: name.to_string(),
                members,
            });
        }
    }

    pub fn remove_group(&mut self, name: &str) {
        self.groups.retain(|g| g.name != name);
    }

    pub fn remove_member(&mut self, name: &str, member: &str) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.name == name) {
            group.members.retain(|m| m != member);
        }
    }
}

/// Reads and writes the config file. Writes go to a temp file and are renamed
/// into place so an interrupted write cannot corrupt the saved state.
pub struct ConfigStore {
    path: PathBuf,
}

impl Default for ConfigStore {
    fn default() -> Self {
        Self::default_path()
    }
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_path() -> Self {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        Self::new(base.join("simplify").join("config.json"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<Config> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("Failed to parse {}", self.path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("Failed to read {}", self.path.display())),
        }
    }

    pub fn save(&self, config: &Config) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(config)?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("Failed to write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("Failed to replace {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> ConfigStore {
        ConfigStore::new(std::env::temp_dir().join(format!(
            "simplify-config-{}-{name}.json",
            std::process::id()
        )))
    }

    #[test]
    fn missing_config_defaults_to_empty() {
        let store = store("missing");
        let _ = std::fs::remove_file(store.path());
        let config = store.load().unwrap();
        assert!(!config.restore_on_startup);
        assert!(config.groups.is_empty());
    }

    #[test]
    fn saves_and_reloads_groups_atomically() {
        let store = store("roundtrip");
        let mut config = Config {
            restore_on_startup: true,
            ..Default::default()
        };
        config.upsert_group("living-room", vec!["bluez_output.one".into()]);
        config.upsert_group("living_room", vec!["bluez_output.two".into()]);
        store.save(&config).unwrap();

        let loaded = store.load().unwrap();
        assert!(loaded.restore_on_startup);
        assert_eq!(loaded.groups.len(), 2, "raw names must not collide");
        assert_eq!(
            loaded.group("living-room").unwrap().members,
            vec!["bluez_output.one"]
        );

        let mut loaded = loaded;
        loaded.remove_member("living-room", "bluez_output.one");
        loaded.remove_group("living_room");
        store.save(&loaded).unwrap();
        let reloaded = store.load().unwrap();
        assert!(reloaded.group("living-room").unwrap().members.is_empty());
        assert!(reloaded.group("living_room").is_none());
        assert!(!store.path().with_extension("json.tmp").exists());

        let _ = std::fs::remove_file(store.path());
    }
}

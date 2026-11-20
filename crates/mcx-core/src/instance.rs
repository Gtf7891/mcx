use crate::error::{Error, Result};
use crate::paths::DataDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LoaderKind {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

impl LoaderKind {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "vanilla" | "none" => Ok(LoaderKind::Vanilla),
            "fabric" => Ok(LoaderKind::Fabric),
            "quilt" => Ok(LoaderKind::Quilt),
            "forge" => Ok(LoaderKind::Forge),
            "neoforge" | "neo-forge" => Ok(LoaderKind::NeoForge),
            other => Err(Error::msg(format!(
                "未知加载器「{other}」，可选：vanilla / fabric / quilt / forge / neoforge"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            LoaderKind::Vanilla => "vanilla",
            LoaderKind::Fabric => "fabric",
            LoaderKind::Quilt => "quilt",
            LoaderKind::Forge => "forge",
            LoaderKind::NeoForge => "neoforge",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoaderSpec {
    pub kind: LoaderKind,
    #[serde(default = "default_build")]
    pub build: String,
}

fn default_build() -> String {
    "latest".to_string()
}

impl LoaderSpec {
    pub fn new(kind: LoaderKind, build: impl Into<String>) -> Self {
        Self {
            kind,
            build: build.into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MemoryConfig {
    pub min: String,
    pub max: String,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            min: "1G".into(),
            max: "4G".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    #[serde(default)]
    pub loader: Option<LoaderSpec>,
    #[serde(default = "default_true")]
    pub isolated: bool,
    #[serde(default)]
    pub memory: MemoryConfig,
    /// 内存是否跟着全局设置走（默认是）；用 instance set 改过内存就变 false。
    #[serde(default = "default_true")]
    pub auto_memory: bool,
    #[serde(default)]
    pub java_override: Option<PathBuf>,
    #[serde(default)]
    pub jvm_args: Vec<String>,
    #[serde(default)]
    pub game_args: Vec<String>,
    /// 离线模式使用的玩家名；没填就用 Player。
    #[serde(default)]
    pub player: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Instance {
    pub fn loader_kind(&self) -> LoaderKind {
        self.loader
            .as_ref()
            .map(|l| l.kind)
            .unwrap_or(LoaderKind::Vanilla)
    }

    pub fn label(&self) -> String {
        let loader = self.loader_kind();
        if loader == LoaderKind::Vanilla {
            self.mc_version.clone()
        } else {
            format!("{} {}", self.mc_version, loader.as_str())
        }
    }
}

/// Persists one `instance.json` per instance directory.
pub struct InstanceStore {
    dirs: DataDirs,
}

impl InstanceStore {
    pub fn new(dirs: DataDirs) -> Self {
        Self { dirs }
    }

    pub fn dirs(&self) -> &DataDirs {
        &self.dirs
    }

    pub fn list(&self) -> Result<Vec<Instance>> {
        let mut out = Vec::new();
        let read = match std::fs::read_dir(&self.dirs.instances) {
            Ok(read) => read,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(err) => return Err(err.into()),
        };
        for entry in read {
            let entry = entry?;
            let file = entry.path().join("instance.json");
            if !file.is_file() {
                continue;
            }
            match std::fs::read_to_string(&file)
                .ok()
                .and_then(|raw| serde_json::from_str::<Instance>(&raw).ok())
            {
                Some(instance) => out.push(instance),
                None => continue, // tolerate half-written / foreign files
            }
        }
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(out)
    }

    pub fn load(&self, id: &str) -> Result<Instance> {
        let path = self.dirs.instance_file(id);
        let raw = std::fs::read_to_string(&path)
            .map_err(|_| Error::UnknownInstance(id.to_string()))?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, instance: &Instance) -> Result<()> {
        let dir = self.dirs.instance_dir(&instance.id);
        std::fs::create_dir_all(&dir)?;
        let raw = serde_json::to_vec_pretty(instance)?;
        std::fs::write(dir.join("instance.json"), raw)?;
        Ok(())
    }

    /// Resolve by id first, then by case-insensitive name.
    pub fn find(&self, name_or_id: &str) -> Result<Instance> {
        if let Ok(instance) = self.load(name_or_id) {
            return Ok(instance);
        }
        let needle = name_or_id.to_lowercase();
        self.list()?
            .into_iter()
            .find(|i| i.name.to_lowercase() == needle)
            .ok_or_else(|| Error::UnknownInstance(name_or_id.to_string()))
    }

    pub fn exists(&self, id: &str) -> bool {
        self.dirs.instance_file(id).is_file()
    }

    pub fn create(
        &self,
        name: &str,
        mc_version: &str,
        loader: Option<LoaderSpec>,
        isolated: bool,
        memory: MemoryConfig,
    ) -> Result<Instance> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::msg("实例名称不能为空"));
        }
        let id = self.unique_id(&slugify(name));
        let instance = Instance {
            id: id.clone(),
            name: name.to_string(),
            mc_version: mc_version.to_string(),
            loader,
            isolated,
            memory,
            auto_memory: true,
            java_override: None,
            jvm_args: Vec::new(),
            game_args: Vec::new(),
            player: None,
        };
        std::fs::create_dir_all(self.dirs.game_dir(&id, isolated))?;
        self.save(&instance)?;
        Ok(instance)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let dir = self.dirs.instance_dir(id);
        if !dir.is_dir() {
            return Err(Error::UnknownInstance(id.to_string()));
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    pub fn game_dir(&self, instance: &Instance) -> PathBuf {
        self.dirs.game_dir(&instance.id, instance.isolated)
    }

    fn unique_id(&self, base: &str) -> String {
        let base = if base.is_empty() { "instance" } else { base };
        if !self.exists(base) {
            return base.to_string();
        }
        for n in 2..10_000 {
            let candidate = format!("{base}-{n}");
            if !self.exists(&candidate) {
                return candidate;
            }
        }
        format!("{base}-{}", std::process::id())
    }
}

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_alphanumeric() {
            // keep CJK / other unicode letters, they are valid directory names
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_keeps_words() {
        assert_eq!(slugify("My Cool Pack!"), "my-cool-pack");
        assert_eq!(slugify("整合包 1"), "整合包-1");
    }
}

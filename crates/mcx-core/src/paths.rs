use std::path::{Path, PathBuf};

/// Layout of the launcher's data directory.
///
/// ```text
/// <root>/
///   instances/<id>/instance.json
///   instances/<id>/game/            <- isolated game dir
///   minecraft/                      <- shared game dir (non-isolated instances)
///   versions/<id>/<id>.json|.jar
///   libraries/
///   assets/indexes|objects/
///   natives/<version>/
///   java/                           <- managed runtimes (later)
/// ```
#[derive(Clone, Debug)]
pub struct DataDirs {
    pub root: PathBuf,
    pub instances: PathBuf,
    pub versions: PathBuf,
    pub libraries: PathBuf,
    pub assets: PathBuf,
    pub natives: PathBuf,
    pub java: PathBuf,
}

impl DataDirs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            instances: root.join("instances"),
            versions: root.join("versions"),
            libraries: root.join("libraries"),
            assets: root.join("assets"),
            natives: root.join("natives"),
            java: root.join("java"),
            root,
        }
    }

    /// `<root>` from `$MCX_HOME`, otherwise a per-user location.
    pub fn default_root() -> PathBuf {
        if let Ok(home) = std::env::var("MCX_HOME") {
            if !home.is_empty() {
                return PathBuf::from(home);
            }
        }
        if cfg!(windows) {
            if let Ok(appdata) = std::env::var("APPDATA") {
                return PathBuf::from(appdata).join("mcx");
            }
        }
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("mcx");
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".local/share/mcx");
        }
        PathBuf::from(".mcx")
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [
            &self.root,
            &self.instances,
            &self.versions,
            &self.libraries,
            &self.assets,
            &self.natives,
            &self.java,
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn instance_dir(&self, id: &str) -> PathBuf {
        self.instances.join(id)
    }

    pub fn instance_file(&self, id: &str) -> PathBuf {
        self.instance_dir(id).join("instance.json")
    }

    /// Game directory for an instance. Isolation is *only* this path switch.
    pub fn game_dir(&self, id: &str, isolated: bool) -> PathBuf {
        if isolated {
            self.instance_dir(id).join("game")
        } else {
            self.root.join("minecraft")
        }
    }

    pub fn version_dir(&self, id: &str) -> PathBuf {
        self.versions.join(id)
    }

    pub fn version_json(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.json"))
    }

    pub fn version_jar(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.jar"))
    }

    pub fn assets_indexes(&self) -> PathBuf {
        self.assets.join("indexes")
    }

    pub fn asset_objects(&self) -> PathBuf {
        self.assets.join("objects")
    }
}

pub fn ensure_parent(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

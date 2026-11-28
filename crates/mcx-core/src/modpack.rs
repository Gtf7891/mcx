use crate::download::{Downloader, Task};
use crate::error::{Error, Result};
use crate::instance::{Instance, InstanceStore, LoaderKind, LoaderSpec, MemoryConfig};
use crate::modrinth::{self, ContentKind};
use crate::paths::DataDirs;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Deserialize)]
pub struct ModpackIndex {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version_id: String,
    #[serde(default)]
    pub files: Vec<ModpackFile>,
    #[serde(default)]
    pub dependencies: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct ModpackFile {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub hashes: ModpackHashes,
    #[serde(default)]
    pub downloads: Vec<String>,
    #[serde(default)]
    pub file_size: u64,
    #[serde(default)]
    pub env: Option<ModpackEnv>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ModpackHashes {
    #[serde(default)]
    pub sha1: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ModpackEnv {
    #[serde(default)]
    pub client: Option<String>,
}

pub struct ModpackOutcome {
    pub instance: Instance,
    pub files: usize,
    pub overrides: usize,
    pub version_id: String,
}

/// 从 modrinth.index.json 的 dependencies 里读出 Minecraft 版本和加载器。
pub fn resolve_game(dependencies: &HashMap<String, String>) -> Result<(String, Option<LoaderSpec>)> {
    let mc_version = dependencies
        .get("minecraft")
        .cloned()
        .ok_or_else(|| Error::msg("整合包没有声明 Minecraft 版本"))?;

    let loader = if let Some(build) = dependencies.get("fabric-loader") {
        Some(LoaderSpec::new(LoaderKind::Fabric, build.clone()))
    } else if let Some(build) = dependencies.get("quilt-loader") {
        Some(LoaderSpec::new(LoaderKind::Quilt, build.clone()))
    } else if let Some(build) = dependencies.get("forge") {
        Some(LoaderSpec::new(LoaderKind::Forge, build.clone()))
    } else if let Some(build) = dependencies.get("neoforge") {
        Some(LoaderSpec::new(LoaderKind::NeoForge, build.clone()))
    } else {
        None
    };
    Ok((mc_version, loader))
}

/// 收下 .mrpack，建实例，把 files[] 和 overrides 落进游戏目录。
pub async fn install<F>(
    http: &reqwest::Client,
    dirs: &DataDirs,
    store: &InstanceStore,
    project: &str,
    version_hint: Option<&str>,
    name_override: Option<&str>,
    mut log: F,
) -> Result<ModpackOutcome>
where
    F: FnMut(String),
{
    log(format!("查找整合包 {project}…"));
    let candidates = modrinth::versions(http, project, ContentKind::Modpack, None, None).await?;
    let chosen = match version_hint {
        Some(hint) => candidates
            .iter()
            .find(|version| version.id == hint || version.version_number == hint)
            .cloned(),
        None => candidates.first().cloned(),
    }
    .ok_or_else(|| Error::msg(format!("「{project}」没有可用的整合包版本")))?;

    let file = chosen
        .primary_file()
        .cloned()
        .ok_or_else(|| Error::msg(format!("整合包版本 {} 没有文件", chosen.id)))?;

    let cache = dirs.root.join("cache").join("modpacks");
    let local: PathBuf = cache.join(&file.filename);
    log(format!("下载 {}", file.filename));
    Downloader::new(http.clone(), 1)
        .run(
            vec![Task::new(&file.url, &local)
                .with_sha1(file.hashes.sha1.clone())
                .with_size((file.size > 0).then_some(file.size))],
            |_| {},
        )
        .await?;

    let index = read_index(&local)?;
    let (mc_version, loader) = resolve_game(&index.dependencies)?;
    log(format!(
        "整合包 {} · Minecraft {}{} · {} 个文件",
        if index.name.is_empty() { project } else { &index.name },
        mc_version,
        loader
            .as_ref()
            .map(|spec| format!(" + {}", spec.kind.as_str()))
            .unwrap_or_default(),
        index.files.len()
    ));

    let display_name = name_override
        .map(str::to_string)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| {
            if index.name.is_empty() {
                project.to_string()
            } else {
                index.name.clone()
            }
        });
    let instance = store.create(
        &display_name,
        &mc_version,
        loader,
        true,
        MemoryConfig {
            min: "2G".into(),
            max: "6G".into(),
        },
    )?;
    log(format!(
        "已创建实例「{}」（{}）",
        instance.name,
        instance.label()
    ));

    let game_dir = dirs.game_dir(&instance.id, instance.isolated);
    let mut tasks = Vec::new();
    let mut skipped = 0usize;
    for entry in &index.files {
        if entry
            .env
            .as_ref()
            .and_then(|env| env.client.as_deref())
            == Some("unsupported")
        {
            skipped += 1;
            continue;
        }
        let Some(url) = entry.downloads.first() else {
            continue;
        };
        let dest = safe_join(&game_dir, &entry.path)?;
        tasks.push(
            Task::new(url.clone(), dest)
                .with_sha1(entry.hashes.sha1.clone())
                .with_size((entry.file_size > 0).then_some(entry.file_size)),
        );
    }

    let total = tasks.len();
    log(format!("下载 {total} 个文件（跳过仅服务端 {skipped} 个）"));
    let mut last_pct = -10.0f32;
    Downloader::new(http.clone(), 8)
        .run(tasks, |progress| {
            let pct = progress.percent();
            if progress.done_files >= progress.total_files || pct - last_pct >= 5.0 {
                last_pct = pct;
                log(format!("  {progress}"));
            }
        })
        .await?;

    let overrides_count = extract_overrides(&local, &game_dir, &mut log)?;
    log(format!(
        "完成：{} 个文件 + {} 个覆盖文件",
        total, overrides_count
    ));

    Ok(ModpackOutcome {
        instance,
        files: total,
        overrides: overrides_count,
        version_id: chosen.version_number,
    })
}

fn read_index(path: &Path) -> Result<ModpackIndex> {
    let file = std::fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut index_file = archive
        .by_name("modrinth.index.json")
        .map_err(|_| Error::msg("这个 .mrpack 里没有 modrinth.index.json"))?;
    let mut raw = String::new();
    index_file.read_to_string(&mut raw)?;
    let index: ModpackIndex = serde_json::from_str(&raw)?;
    Ok(index)
}

/// 把 overrides/ 和 client-overrides/ 解到游戏目录，跳过路径穿越条目。
fn extract_overrides<F>(archive_path: &Path, game_dir: &Path, log: &mut F) -> Result<usize>
where
    F: FnMut(String),
{
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut count = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw = entry.name().map(|n| n.to_string()).unwrap_or_default().replace('\\', "/");
        if entry.is_dir() {
            continue;
        }
        let relative = raw
            .strip_prefix("overrides/")
            .or_else(|| raw.strip_prefix("client-overrides/"));
        let Some(relative) = relative else {
            continue;
        };
        if relative.is_empty() || relative.contains("..") {
            continue;
        }
        let out = safe_join(game_dir, relative)?;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut writer)?;
        count += 1;
    }

    if count > 0 {
        log(format!("已解压 {count} 个覆盖文件"));
    }
    Ok(count)
}

/// 只允许相对路径，且不允许 `..` 跳出游戏目录。
fn safe_join(base: &Path, relative: &str) -> Result<PathBuf> {
    let candidate = Path::new(relative);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(Error::msg(format!("整合包里有非法路径：{relative}")));
    }
    Ok(base.join(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_fabric_pack() {
        let mut deps = HashMap::new();
        deps.insert("minecraft".to_string(), "1.21.8".to_string());
        deps.insert("fabric-loader".to_string(), "0.16.5".to_string());
        let (mc, loader) = resolve_game(&deps).unwrap();
        assert_eq!(mc, "1.21.8");
        assert_eq!(loader.unwrap().kind, LoaderKind::Fabric);
    }

    #[test]
    fn resolves_forge_pack() {
        let mut deps = HashMap::new();
        deps.insert("minecraft".to_string(), "1.20.1".to_string());
        deps.insert("forge".to_string(), "47.2.0".to_string());
        let (mc, loader) = resolve_game(&deps).unwrap();
        assert_eq!(mc, "1.20.1");
        assert_eq!(loader.unwrap().kind, LoaderKind::Forge);
    }

    #[test]
    fn safe_join_blocks_escape() {
        let base = Path::new("C:/game");
        assert!(safe_join(base, "mods/a.jar").is_ok());
        assert!(safe_join(base, "../evil.jar").is_err());
        assert!(safe_join(base, "C:/evil.jar").is_err());
    }
}

use crate::download::{Downloader, Task};
use crate::error::{Error, Result};
use crate::instance::{Instance, LoaderKind};
use crate::paths::DataDirs;
use serde::Deserialize;
use std::collections::HashSet;
use std::path::PathBuf;

const API: &str = "https://api.modrinth.com/v2";

/// Modrinth 上能“点一下装进游戏目录”的几类内容。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentKind {
    Mod,
    ResourcePack,
    Shader,
    Datapack,
    Modpack,
}

impl ContentKind {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
            "mod" | "mods" => Ok(ContentKind::Mod),
            "resourcepack" | "resourcepacks" | "resource" | "pack" => Ok(ContentKind::ResourcePack),
            "shader" | "shaders" | "shaderpack" | "shaderpacks" => Ok(ContentKind::Shader),
            "datapack" | "datapacks" | "数据包" => Ok(ContentKind::Datapack),
            "modpack" | "modpacks" | "整合包" => Ok(ContentKind::Modpack),
            other => Err(Error::msg(format!(
                "未知内容类型「{other}」，可选：mod / resourcepack / shader / datapack / modpack"
            ))),
        }
    }

    /// Modrinth 的 `project_type` 取值。
    pub fn as_str(&self) -> &'static str {
        match self {
            ContentKind::Mod => "mod",
            ContentKind::ResourcePack => "resourcepack",
            ContentKind::Shader => "shader",
            ContentKind::Datapack => "datapack",
            ContentKind::Modpack => "modpack",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ContentKind::Mod => "模组",
            ContentKind::ResourcePack => "资源包",
            ContentKind::Shader => "光影",
            ContentKind::Datapack => "数据包",
            ContentKind::Modpack => "整合包",
        }
    }

    /// 装到实例游戏目录下的哪个子目录（数据包要看世界，整合包要建实例）。
    pub fn folder(&self) -> Option<&'static str> {
        match self {
            ContentKind::Mod => Some("mods"),
            ContentKind::ResourcePack => Some("resourcepacks"),
            ContentKind::Shader => Some("shaderpacks"),
            ContentKind::Datapack => Some("datapacks"),
            ContentKind::Modpack => None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
pub struct Project {
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub date_modified: String,
    #[serde(default)]
    pub follows: u64,
}

impl Project {
    /// 命令行里能直接用的标识：优先 slug。
    pub fn key(&self) -> &str {
        if self.slug.is_empty() {
            &self.project_id
        } else {
            &self.slug
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Hashes {
    #[serde(default)]
    pub sha1: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FileEntry {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hashes: Hashes,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Dependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub dependency_type: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProjectVersion {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub date_published: String,
    #[serde(default)]
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

impl ProjectVersion {
    pub fn primary_file(&self) -> Option<&FileEntry> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| self.files.first())
    }

    pub fn label(&self) -> String {
        let number = if self.version_number.is_empty() {
            self.name.clone()
        } else {
            self.version_number.clone()
        };
        if self.loaders.is_empty() {
            number
        } else {
            format!("{number}（{}）", self.loaders.join("/"))
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    hits: Vec<Project>,
}

pub struct SearchOptions {
    pub query: String,
    pub kind: ContentKind,
    pub loader: Option<String>,
    pub mc_version: Option<String>,
    pub limit: usize,
    /// relevance / downloads / updated / newest / follows
    pub sort: Option<String>,
    /// 分类标签，如 optimization、adventure
    pub category: Option<String>,
}

/// 把「相关度 / 下载量 / 最近更新」翻成 Modrinth 的 index 参数。
fn sort_index(sort: Option<&str>, query: &str) -> &'static str {
    match sort.unwrap_or("").trim().to_lowercase().as_str() {
        "downloads" => "downloads",
        "updated" => "updated",
        "newest" => "newest",
        "follows" => "follows",
        _ if query.trim().is_empty() => "downloads",
        _ => "relevance",
    }
}

/// modrinth 的 facets 是「外层 AND、内层 OR」的字符串数组。
pub fn facets_json(kind: ContentKind, loader: Option<&str>, mc_version: Option<&str>) -> String {
    facets_json_full(kind, loader, mc_version, None)
}

pub fn facets_json_full(
    kind: ContentKind,
    loader: Option<&str>,
    mc_version: Option<&str>,
    category: Option<&str>,
) -> String {
    let mut groups: Vec<Vec<String>> = vec![vec![format!("project_type:{}", kind.as_str())]];
    if kind == ContentKind::Mod {
        if let Some(loader) = loader {
            groups.push(vec![format!("categories:{loader}")]);
        }
    }
    if let Some(mc) = mc_version {
        groups.push(vec![format!("versions:{mc}")]);
    }
    if let Some(category) = category.filter(|value| !value.trim().is_empty()) {
        groups.push(vec![format!("categories:{category}")]);
    }
    serde_json::to_string(&groups).unwrap_or_else(|_| "[]".to_string())
}

pub async fn search(http: &reqwest::Client, options: &SearchOptions) -> Result<Vec<Project>> {
    let limit = options.limit.clamp(1, 50);
    let index = sort_index(options.sort.as_deref(), &options.query);
    let mut params: Vec<(&str, String)> = vec![
        ("query", options.query.clone()),
        ("limit", limit.to_string()),
        ("index", index.to_string()),
        (
            "facets",
            facets_json_full(
                options.kind,
                options.loader.as_deref(),
                options.mc_version.as_deref(),
                options.category.as_deref(),
            ),
        ),
    ];
    params.retain(|(_, value)| !value.is_empty());

    let response: SearchResponse = http
        .get(format!("{API}/search"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(response.hits)
}

pub async fn versions(
    http: &reqwest::Client,
    project: &str,
    kind: ContentKind,
    loader: Option<&str>,
    mc_version: Option<&str>,
) -> Result<Vec<ProjectVersion>> {
    let mut params: Vec<(&str, String)> = Vec::new();
    if let Some(mc) = mc_version {
        params.push(("game_versions", format!("[\"{mc}\"]")));
    }
    if kind == ContentKind::Mod {
        if let Some(loader) = loader {
            params.push(("loaders", format!("[\"{loader}\"]")));
        }
    }

    let mut versions: Vec<ProjectVersion> = http
        .get(format!("{API}/project/{project}/version"))
        .query(&params)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}

fn loader_for(instance: &Instance) -> Option<&'static str> {
    match instance.loader_kind() {
        LoaderKind::Fabric => Some("fabric"),
        LoaderKind::Quilt => Some("quilt"),
        _ => None,
    }
}

pub struct InstallRequest<'a> {
    pub kind: ContentKind,
    pub project: &'a str,
    pub version_hint: Option<&'a str>,
    /// 数据包要装进哪个世界；留空就用最新的存档。
    pub world: Option<&'a str>,
}

/// 装一个项目（含必装依赖）到实例，返回落盘的文件路径。
pub async fn install<F>(
    http: &reqwest::Client,
    dirs: &DataDirs,
    instance: &Instance,
    request: InstallRequest<'_>,
    mut log: F,
) -> Result<Vec<PathBuf>>
where
    F: FnMut(String),
{
    let kind = request.kind;
    if kind == ContentKind::Modpack {
        return Err(Error::msg(
            "整合包请用 mcx download modpack，会新建一个实例",
        ));
    }

    let game_dir = dirs.game_dir(&instance.id, instance.isolated);
    let loader = loader_for(instance);

    let target_dir = match kind {
        ContentKind::Datapack => {
            let world = match request.world {
                Some(world) => world.to_string(),
                None => crate::saves::newest(&game_dir).ok_or_else(|| {
                    Error::msg(
                        "这个实例还没有存档；先创建一个世界，或用 --world 指定",
                    )
                })?,
            };
            log(format!("装进世界「{world}」"));
            game_dir.join("saves").join(&world).join("datapacks")
        }
        other => game_dir.join(other.folder().expect("非整合包都有目录")),
    };

    let mut queue: Vec<(String, Option<String>)> = vec![(
        request.project.to_string(),
        request.version_hint.map(str::to_string),
    )];
    let mut visited: HashSet<String> = HashSet::new();
    let mut installed: Vec<PathBuf> = Vec::new();

    while let Some((project_ref, wanted)) = queue.pop() {
        if !visited.insert(project_ref.clone()) {
            continue;
        }
        if visited.len() > 12 {
            log("依赖超过 12 个，已停止继续展开".to_string());
            break;
        }

        let candidates = versions(http, &project_ref, kind, loader, Some(&instance.mc_version)).await?;
        let chosen = match wanted.as_deref() {
            Some(hint) => candidates
                .iter()
                .find(|v| v.id == hint || v.version_number == hint)
                .cloned(),
            None => candidates.first().cloned(),
        }
        .ok_or_else(|| {
            Error::msg(format!(
                "「{project_ref}」没有适配 Minecraft {}{} 的文件",
                instance.mc_version,
                loader.map(|l| format!(" + {l}")).unwrap_or_default()
            ))
        })?;

        let file = chosen
            .primary_file()
            .cloned()
            .ok_or_else(|| Error::msg(format!("「{project_ref}」的版本 {} 没有文件", chosen.id)))?;

        let dest = target_dir.join(&file.filename);
        log(format!(
            "{} {} {}",
            kind.label(),
            chosen.name,
            file.filename
        ));

        Downloader::new(http.clone(), 2)
            .run(
                vec![Task::new(&file.url, &dest)
                    .with_sha1(file.hashes.sha1.clone())
                    .with_size((file.size > 0).then_some(file.size))],
                |_| {},
            )
            .await?;
        installed.push(dest);

        if kind != ContentKind::Mod {
            continue;
        }
        for dep in &chosen.dependencies {
            if dep.dependency_type != "required" {
                continue;
            }
            if let Some(project_id) = &dep.project_id {
                if !visited.contains(project_id) {
                    log(format!("  需要依赖 {project_id}"));
                    queue.push((project_id.clone(), dep.version_id.clone()));
                }
            }
        }
    }

    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facets_are_and_of_or() {
        let raw = facets_json(ContentKind::Mod, Some("fabric"), Some("1.21.8"));
        let parsed: Vec<Vec<String>> = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], vec!["project_type:mod".to_string()]);
        assert_eq!(parsed[1], vec!["categories:fabric".to_string()]);
        assert_eq!(parsed[2], vec!["versions:1.21.8".to_string()]);
    }

    #[test]
    fn shader_ignores_loader_facet() {
        let raw = facets_json(ContentKind::Shader, Some("fabric"), None);
        assert!(!raw.contains("categories"));
    }

    #[test]
    fn sort_and_category_facets() {
        let raw = facets_json_full(ContentKind::Mod, None, Some("1.21.8"), Some("optimization"));
        assert!(raw.contains("categories:optimization"));
        assert_eq!(sort_index(None, ""), "downloads");
        assert_eq!(sort_index(Some("updated"), "sodium"), "updated");
        assert_eq!(sort_index(Some("downloads"), ""), "downloads");
    }

    #[test]
    fn kind_parsing() {
        assert_eq!(ContentKind::parse("mods").unwrap(), ContentKind::Mod);
        assert_eq!(
            ContentKind::parse("resource-pack").unwrap(),
            ContentKind::ResourcePack
        );
        assert_eq!(ContentKind::parse("shaders").unwrap(), ContentKind::Shader);
        assert!(ContentKind::parse("整合包").is_ok());
        assert!(ContentKind::parse("不知道").is_err());
        assert_eq!(ContentKind::Shader.folder(), Some("shaderpacks"));
        assert_eq!(ContentKind::parse("数据包").unwrap(), ContentKind::Datapack);
        assert_eq!(ContentKind::parse("modpack").unwrap(), ContentKind::Modpack);
        assert_eq!(ContentKind::Modpack.folder(), None);
    }
}

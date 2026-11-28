use crate::error::{Error, Result};
use crate::instance::{LoaderKind, LoaderSpec};
use crate::mojang::VersionJson;
use crate::paths::DataDirs;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

const FABRIC_META: &str = "https://meta.fabricmc.net/v2";
const QUILT_META: &str = "https://meta.quiltmc.org/v3";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases";

/// Install a mod loader profile and return the version id to resolve.
///
/// The profile is a small JSON with `inheritsFrom` pointing at vanilla, so the
/// client jar / assets / libraries stay shared instead of duplicated.
pub async fn install(
    dirs: &DataDirs,
    http: &reqwest::Client,
    mc_version: &str,
    spec: &LoaderSpec,
    mut log: impl FnMut(String),
) -> Result<String> {
    match spec.kind {
        LoaderKind::Vanilla => Ok(mc_version.to_string()),
        LoaderKind::Fabric => {
            let loader = pick_loader(
                http,
                &format!("{FABRIC_META}/versions/loader/{mc_version}"),
                &spec.build,
            )
            .await?;
            log(format!("Fabric 加载器 {loader}（Minecraft {mc_version}）"));
            fetch_profile(
                dirs,
                http,
                &format!("{FABRIC_META}/versions/loader/{mc_version}/{loader}/profile/json"),
            )
            .await
        }
        LoaderKind::Quilt => {
            let loader = pick_loader(
                http,
                &format!("{QUILT_META}/versions/loader/{mc_version}"),
                &spec.build,
            )
            .await?;
            log(format!("Quilt 加载器 {loader}（Minecraft {mc_version}）"));
            fetch_profile(
                dirs,
                http,
                &format!("{QUILT_META}/versions/loader/{mc_version}/{loader}/profile/json"),
            )
            .await
        }
        LoaderKind::Forge => {
            install_with_installer(dirs, http, mc_version, spec, Flavor::Forge, &mut log).await
        }
        LoaderKind::NeoForge => {
            install_with_installer(dirs, http, mc_version, spec, Flavor::NeoForge, &mut log).await
        }
    }
}

/// `/versions/loader/<mc>` returns a list; entries may nest the version under
/// `loader` or expose it directly, so read both shapes.
async fn pick_loader(http: &reqwest::Client, url: &str, wanted: &str) -> Result<String> {
    let response = http.get(url).send().await?.error_for_status()?;
    let payload: Value = response.json().await?;
    let list = payload
        .as_array()
        .ok_or_else(|| Error::msg(format!("加载器列表格式异常：{url}")))?;

    let version_of = |item: &Value| -> Option<String> {
        item.get("loader")
            .and_then(|l| l.get("version"))
            .or_else(|| item.get("version"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };

    if wanted.eq_ignore_ascii_case("latest") {
        return list
            .iter()
            .find_map(version_of)
            .ok_or_else(|| Error::msg("加载器列表为空"));
    }

    list.iter()
        .filter_map(version_of)
        .find(|v| v == wanted)
        .ok_or_else(|| Error::msg(format!("找不到加载器版本「{wanted}」")))
}

async fn fetch_profile(dirs: &DataDirs, http: &reqwest::Client, url: &str) -> Result<String> {
    let text = crate::mojang::fetch_text(http, url).await?;
    let json: VersionJson = serde_json::from_str(&text)?;
    let id = json.id.clone();
    if json.inherits_from.is_none() {
        return Err(Error::msg(format!(
            "加载器配置「{id}」缺少 inheritsFrom，已拒绝写入"
        )));
    }
    let path = dirs.version_json(&id);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&path, &text).await?;
    Ok(id)
}

#[derive(Clone, Copy)]
enum Flavor {
    Forge,
    NeoForge,
}

impl Flavor {
    fn keyword(self) -> &'static str {
        match self {
            Flavor::Forge => "forge",
            Flavor::NeoForge => "neoforge",
        }
    }

    fn matches(self, id: &str) -> bool {
        let id = id.to_lowercase();
        match self {
            // 注意 forge 是 neoforge 的子串，这里必须带上分隔符。
            Flavor::Forge => id.contains("-forge-"),
            Flavor::NeoForge => id.contains("neoforge"),
        }
    }
}

/// Forge / NeoForge 官方只提供 installer，所以直接借用官方安装器：
/// 它会把 libraries 和带 inheritsFrom 的版本 json 写进我们的数据目录，
/// 后续解析 / 启动走和 Fabric 完全相同的路径。
async fn install_with_installer(
    dirs: &DataDirs,
    http: &reqwest::Client,
    mc_version: &str,
    spec: &LoaderSpec,
    flavor: Flavor,
    log: &mut impl FnMut(String),
) -> Result<String> {
    if let Some(id) = installed_version(dirs, mc_version, flavor, &spec.build) {
        log(format!("{} 已安装（{id}）", flavor.keyword()));
        return Ok(id);
    }

    let (label, installer_url, fallback_id) =
        resolve_installer(http, mc_version, &spec.build, flavor).await?;
    log(format!("正在下载 {label} 安装器"));

    let file_name = installer_url.rsplit('/').next().unwrap_or("installer.jar");
    let installer = dirs.root.join("installers").join(file_name);
    let downloader = crate::download::Downloader::new(http.clone(), 1);
    downloader
        .run(
            vec![crate::download::Task::new(&installer_url, &installer)],
            |_| {},
        )
        .await?;

    let profile_id = install_profile_version(&installer).unwrap_or(fallback_id);

    // 官方安装器只认自己的 maven，国内经常连不上；先把安装器和它需要的库
    // 用多源下载器铺好，安装器检查到文件存在就跳过网络。
    let prefetched = prefetch_installer_libraries(&installer, dirs, http).await?;
    if prefetched > 0 {
        log(format!("已预下载 {prefetched} 个安装器依赖"));
    }

    // 官方安装器要求数据目录里有一个 launcher_profiles.json，并依赖原版
    // 版本 json 来补全继承链；jar 不需要，启动时再下。
    let profiles = dirs.root.join("launcher_profiles.json");
    if !profiles.is_file() {
        std::fs::write(&profiles, r#"{"profiles":{}}"#)?;
    }
    let vanilla = crate::version::load_json(dirs, http, mc_version).await?;
    // Forge 安装器会自己重下原版客户端 jar，网络差时会超时；先走我们的多源下载器。
    if let Some(client) = vanilla
        .downloads
        .as_ref()
        .and_then(|downloads| downloads.client.as_ref())
    {
        let jar = dirs.version_jar(mc_version);
        if !jar.is_file() {
            crate::download::Downloader::new(http.clone(), 1)
                .run(
                    vec![crate::download::Task::new(&client.url, &jar)
                        .with_sha1(client.sha1.clone())
                        .with_size(client.size)],
                    |_| {},
                )
                .await?;
        }
    }
    let required = vanilla.java_major().unwrap_or(8);
    let component = vanilla
        .java_version
        .as_ref()
        .map(|version| version.component.clone())
        .filter(|component| !component.is_empty());
    let java = crate::runtime::select_or_install(
        dirs,
        http,
        Some(required),
        component.as_deref(),
        None,
        &mut *log,
    )
    .await?;
    log(format!(
        "正在运行 {} 安装器（Java {}）",
        flavor.keyword(),
        java.major
    ));

    let output = run_installer(&java.path, &installer, &dirs.root, log).await?;

    if dirs.version_json(&profile_id).is_file() {
        // 安装器可能中途失败但已经把版本 json 写出来了；用标记文件区分
        // “真的跑完处理器”和“只写了一半”。
        std::fs::write(dirs.version_dir(&profile_id).join(".mcx-installed"), b"1")?;
        return Ok(profile_id);
    }
    if let Some(id) = find_version(dirs, mc_version, flavor, &spec.build, false) {
        let _ = std::fs::write(dirs.version_dir(&id).join(".mcx-installed"), b"1");
        return Ok(id);
    }
    Err(Error::msg(format!(
        "{} 安装器结束了，但没有生成版本配置。输出：\n{}",
        flavor.keyword(),
        output
    )))
}

/// 返回（显示名, installer 下载地址, 兜底版本 id）。
async fn resolve_installer(
    http: &reqwest::Client,
    mc_version: &str,
    build: &str,
    flavor: Flavor,
) -> Result<(String, String, String)> {
    match flavor {
        Flavor::Forge => {
            let url = format!("{FORGE_MAVEN}/net/minecraftforge/forge/maven-metadata.xml");
            let versions = maven_versions(http, &url).await?;
            let prefix = format!("{mc_version}-");
            let matching: Vec<String> = versions
                .into_iter()
                .filter(|version| version.starts_with(&prefix))
                .collect();
            let full = pick_build(&matching, build)?;
            let short = full.strip_prefix(&prefix).unwrap_or(&full);
            Ok((
                format!("Forge {short}"),
                format!(
                    "{FORGE_MAVEN}/net/minecraftforge/forge/{full}/forge-{full}-installer.jar"
                ),
                format!("{mc_version}-forge-{short}"),
            ))
        }
        Flavor::NeoForge => {
            // 1.20.1 仍发布在 net/neoforged/forge 下；之后按 MC 次版本号命名。
            let (artifact, prefix) = if mc_version == "1.20.1" {
                ("forge", "1.20.1-".to_string())
            } else {
                // 1.21.8 -> 21.8.，1.21 -> 21.0.
                let mut parts = mc_version.split('.');
                let minor = parts.nth(1).unwrap_or("0");
                let patch = parts.next().unwrap_or("0");
                ("neoforge", format!("{minor}.{patch}."))
            };
            let group = format!("{NEOFORGE_MAVEN}/net/neoforged/{artifact}");
            let versions = maven_versions(http, &format!("{group}/maven-metadata.xml")).await?;
            let matching: Vec<String> = versions
                .into_iter()
                .filter(|version| version.starts_with(&prefix))
                .collect();
            let version = pick_build(&matching, build)?;
            Ok((
                format!("NeoForge {version}"),
                format!("{group}/{version}/{artifact}-{version}-installer.jar"),
                format!("neoforge-{version}"),
            ))
        }
    }
}

async fn maven_versions(http: &reqwest::Client, url: &str) -> Result<Vec<String>> {
    let text = crate::mojang::fetch_text(http, url).await?;
    Ok(text
        .split("<version>")
        .skip(1)
        .filter_map(|chunk| chunk.split("</version>").next())
        .map(str::trim)
        .filter(|version| !version.is_empty() && !version.contains('<'))
        .map(str::to_string)
        .collect())
}

fn pick_build(versions: &[String], build: &str) -> Result<String> {
    if build.eq_ignore_ascii_case("latest") {
        return versions
            .iter()
            .max_by_key(|version| version_key(version))
            .cloned()
            .ok_or_else(|| Error::msg("镜像里没有适合这个 Minecraft 版本的加载器"));
    }
    let wanted = build.trim();
    versions
        .iter()
        .find(|version| version.as_str() == wanted || version.ends_with(wanted))
        .cloned()
        .ok_or_else(|| Error::msg(format!("找不到加载器版本「{build}」")))
}

/// 按数字段比较，避免 "52.0.10" 被 "52.0.9" 排到后面。
fn version_key(version: &str) -> Vec<u32> {
    version
        .split(['.', '-', '+'])
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// 已经装好就直接用，省掉每次启动都访问 maven。
fn installed_version(
    dirs: &DataDirs,
    mc_version: &str,
    flavor: Flavor,
    build: &str,
) -> Option<String> {
    find_version(dirs, mc_version, flavor, build, true)
}

fn find_version(
    dirs: &DataDirs,
    mc_version: &str,
    flavor: Flavor,
    build: &str,
    require_marker: bool,
) -> Option<String> {
    let entries = std::fs::read_dir(&dirs.versions).ok()?;
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().to_string();
        if !flavor.matches(&id) {
            continue;
        }
        if require_marker && !entry.path().join(".mcx-installed").is_file() {
            continue;
        }
        if !build.eq_ignore_ascii_case("latest") && !id.contains(build) {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(entry.path().join(format!("{id}.json"))) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if json.get("inheritsFrom").and_then(Value::as_str) == Some(mc_version) {
            return Some(id);
        }
    }
    None
}

fn install_profile_version(jar: &Path) -> Option<String> {
    let json = installer_json(jar, "install_profile.json")?;
    json.get("version")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn installer_json(jar: &Path, name: &str) -> Option<Value> {
    let file = std::fs::File::open(jar).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut entry = archive.by_name(name).ok()?;
    let mut raw = String::new();
    entry.read_to_string(&mut raw).ok()?;
    serde_json::from_str(&raw).ok()
}

/// 把 installer 自带的 install_profile.json / version.json 里的库全部下好。
async fn prefetch_installer_libraries(
    installer: &Path,
    dirs: &DataDirs,
    http: &reqwest::Client,
) -> Result<usize> {
    let mut libraries: Vec<Value> = Vec::new();
    for name in ["install_profile.json", "version.json"] {
        if let Some(json) = installer_json(installer, name) {
            libraries.extend(
                json.get("libraries")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
    }

    let mut tasks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for library in libraries {
        let artifact = library.get("downloads").and_then(|d| d.get("artifact"));
        let url = artifact
            .and_then(|a| a.get("url"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let coordinate = library.get("name").and_then(Value::as_str).unwrap_or_default();
        let relative = artifact
            .and_then(|a| a.get("path"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| crate::mojang::maven_path(coordinate));
        if url.is_empty() || relative.is_empty() || !seen.insert(relative.clone()) {
            continue;
        }
        let dest = dirs.libraries.join(&relative);
        tasks.push(
            crate::download::Task::new(url, dest)
                .with_sha1(artifact.and_then(|a| a.get("sha1")).and_then(Value::as_str).map(str::to_string))
                .with_size(artifact.and_then(|a| a.get("size")).and_then(Value::as_u64)),
        );
    }

    let count = tasks.len();
    if count > 0 {
        crate::download::Downloader::new(http.clone(), 8)
            .run(tasks, |_| {})
            .await?;
    }
    Ok(count)
}

async fn run_installer(
    java: &Path,
    installer: &Path,
    root: &Path,
    log: &mut impl FnMut(String),
) -> Result<String> {
    let mut child = tokio::process::Command::new(java)
        .arg("-jar")
        .arg(installer)
        .arg("--installClient")
        .arg(root)
        // installer 会在工作目录写日志；固定到数据目录，别弄脏启动器所在目录。
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        pump_lines(stdout, tx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        pump_lines(stderr, tx.clone());
    }
    drop(tx);

    let mut tail: Vec<String> = Vec::new();
    while let Some(line) = rx.recv().await {
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        log(format!("  {line}"));
        tail.push(line);
        if tail.len() > 20 {
            tail.remove(0);
        }
    }

    let status = child.wait().await?;
    if !status.success() {
        return Err(Error::msg(format!(
            "安装器退出码 {}：\n{}",
            status.code().unwrap_or(-1),
            tail.join("\n")
        )));
    }
    Ok(tail.join("\n"))
}

fn pump_lines<R>(reader: R, tx: tokio::sync::mpsc::UnboundedSender<String>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    use tokio::io::AsyncBufReadExt;
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

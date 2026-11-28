use crate::download::{Downloader, Task};
use crate::error::{Error, Result};
use crate::java::{self, JavaInfo};
use crate::paths::DataDirs;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Mojang 托管运行时的总清单。版本号是官方启动器使用的固定哈希。
const MANIFEST: &str =
    "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

fn os_key() -> &'static str {
    match (cfg!(windows), cfg!(target_os = "macos"), cfg!(target_arch = "x86_64")) {
        (true, _, true) => "windows-x64",
        (true, _, false) => "windows-x86",
        (_, true, true) => "mac-os-arm64",
        (_, true, false) => "mac-os",
        (_, false, true) => "linux",
        _ => "linux-i686",
    }
}

/// 没有可用 Java 时，下载 Mojang 官方运行时到 `<数据目录>/java`。
pub async fn ensure<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    required: u32,
    component: Option<&str>,
    mut log: F,
) -> Result<JavaInfo>
where
    F: FnMut(String),
{
    let all: Value = crate::mojang::fetch_json(http, MANIFEST).await?;
    let list = all
        .get(os_key())
        .and_then(Value::as_object)
        .ok_or_else(|| Error::msg(format!("Mojang 没有为 {} 提供 Java 运行时", os_key())))?;

    let (name, entry) = pick_runtime(list, required, component)
        .ok_or_else(|| Error::msg(format!("找不到 Java {required} 的托管运行时")))?;
    let manifest_url = entry
        .get("manifest")
        .and_then(|m| m.get("url"))
        .and_then(Value::as_str)
        .ok_or_else(|| Error::msg("运行时清单缺少下载地址"))?;
    log(format!("正在下载 Mojang 运行时 {name}…"));

    let manifest: Value = crate::mojang::fetch_json(http, manifest_url).await?;
    let base = dirs.java.join(&name).join(os_key());
    let files = manifest
        .get("files")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::msg("运行时清单格式异常"))?;

    let mut tasks = Vec::new();
    let mut executables: Vec<PathBuf> = Vec::new();
    for (relative, info) in files {
        let dest = base.join(relative.replace('\\', "/"));
        match info.get("type").and_then(Value::as_str).unwrap_or("file") {
            "directory" => {
                std::fs::create_dir_all(&dest)?;
            }
            "link" => {}
            _ => {
                if let Some(raw) = info.get("downloads").and_then(|d| d.get("raw")) {
                    if let Some(url) = raw.get("url").and_then(Value::as_str) {
                        tasks.push(
                            Task::new(url, dest.clone())
                                .with_sha1(raw.get("sha1").and_then(Value::as_str).map(str::to_string))
                                .with_size(raw.get("size").and_then(Value::as_u64)),
                        );
                    }
                }
                if info.get("executable").and_then(Value::as_bool) == Some(true) {
                    executables.push(dest);
                }
            }
        }
    }

    let mut last_pct = -10.0f32;
    Downloader::new(http.clone(), 8)
        .run(tasks, |progress| {
            let pct = progress.percent();
            if pct - last_pct >= 10.0 || progress.done_files >= progress.total_files {
                last_pct = pct;
                log(format!("  {}", progress));
            }
        })
        .await?;

    #[cfg(unix)]
    for path in executables {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&path) {
            let mut permissions = meta.permissions();
            permissions.set_mode(0o755);
            let _ = std::fs::set_permissions(&path, permissions);
        }
    }
    #[cfg(not(unix))]
    let _ = executables;

    let binary = base.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" });
    if !binary.is_file() {
        return Err(Error::msg(format!(
            "运行时下载完成，但没有找到 {}",
            binary.display()
        )));
    }
    java::probe(&binary).await
}

/// 优先用版本 json 指定的组件；否则按大版本号挑一个最新的。
fn pick_runtime(
    list: &serde_json::Map<String, Value>,
    required: u32,
    component: Option<&str>,
) -> Option<(String, Value)> {
    if let Some(name) = component {
        if let Some(entry) = list.get(name).and_then(Value::as_array).and_then(|a| a.first()) {
            return Some((name.to_string(), entry.clone()));
        }
    }
    let mut best: Option<(u32, String, Value)> = None;
    for (name, entries) in list {
        for entry in entries.as_array().into_iter().flatten() {
            let version = entry
                .get("version")
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(major) = java::major_from_version(version) else {
                continue;
            };
            if major != required {
                continue;
            }
            if best.as_ref().map(|(m, _, _)| major > *m).unwrap_or(true) {
                best = Some((major, name.clone(), entry.clone()));
            }
        }
    }
    best.map(|(_, name, entry)| (name, entry))
}

/// 探测本机 + 已下载的运行时；都没有就装一个。
pub async fn select_or_install<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    required: Option<u32>,
    component: Option<&str>,
    override_path: Option<&Path>,
    mut log: F,
) -> Result<JavaInfo>
where
    F: FnMut(String),
{
    match java::select(dirs, required, override_path).await {
        Ok(info) => Ok(info),
        Err(Error::NoJava(_)) if override_path.is_none() && required.is_some() => {
            log("本机没有合适的 Java，改用 Mojang 托管运行时".to_string());
            ensure(dirs, http, required.unwrap_or(21), component, &mut log).await
        }
        Err(err) => Err(err),
    }
}

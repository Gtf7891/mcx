use crate::error::{Error, Result};
use crate::instance::{LoaderKind, LoaderSpec};
use crate::mojang::VersionJson;
use crate::paths::DataDirs;
use serde_json::Value;

const FABRIC_META: &str = "https://meta.fabricmc.net/v2";
const QUILT_META: &str = "https://meta.quiltmc.org/v3";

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
        LoaderKind::Forge | LoaderKind::NeoForge => Err(Error::Unsupported(format!(
            "{} 安装尚未支持；目前可用 vanilla / fabric / quilt",
            spec.kind.as_str()
        ))),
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

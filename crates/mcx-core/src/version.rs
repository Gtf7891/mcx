use crate::instance::Instance;
use crate::mojang::{self, Argument, ArgValue, VersionJson};
use crate::paths::DataDirs;
use crate::Result;
use std::path::PathBuf;

pub struct ResolvedVersion {
    pub id: String,
    /// The vanilla version that actually carries the client jar and assets.
    pub vanilla_id: String,
    pub main_class: String,
    pub asset_index: Option<mojang::AssetIndexRef>,
    pub java_major: Option<u32>,
    pub java_component: Option<String>,
    pub libraries: Vec<mojang::Library>,
    pub jvm_args: Vec<Argument>,
    pub game_args: Vec<Argument>,
    pub minecraft_arguments: Option<String>,
    pub client: Option<mojang::Artifact>,
    pub logging: Option<mojang::LoggingClient>,
    pub kind: String,
}

pub async fn load_json(dirs: &DataDirs, http: &reqwest::Client, id: &str) -> Result<VersionJson> {
    let path = dirs.version_json(id);
    if let Ok(raw) = tokio::fs::read_to_string(&path).await {
        if let Ok(json) = serde_json::from_str::<VersionJson>(&raw) {
            return Ok(json);
        }
    }

    let manifest = mojang::fetch_manifest(http).await?;
    let summary = manifest
        .versions
        .iter()
        .find(|v| v.id == id)
        .ok_or_else(|| crate::Error::UnknownVersion(id.to_string()))?;
    let text = mojang::fetch_text(http, &summary.url).await?;
    let json: VersionJson = serde_json::from_str(&text)?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    // Persist the original bytes so the cache stays lossless.
    tokio::fs::write(&path, &text).await?;
    Ok(json)
}

/// Walk `inheritsFrom` and merge child over parent.
pub async fn resolve(dirs: &DataDirs, http: &reqwest::Client, id: &str) -> Result<ResolvedVersion> {
    let mut chain: Vec<VersionJson> = Vec::new();
    let mut current = id.to_string();
    loop {
        let json = load_json(dirs, http, &current).await?;
        let next = json.inherits_from.clone();
        chain.push(json);
        match next {
            Some(parent) if !parent.is_empty() => {
                if chain.len() > 8 {
                    return Err(crate::Error::msg(format!(
                        "版本「{id}」的继承链过深"
                    )));
                }
                current = parent;
            }
            _ => break,
        }
    }

    let root = chain
        .last()
        .ok_or_else(|| crate::Error::msg("版本继承链为空"))?;
    let vanilla_id = root.id.clone();

    // Merge libraries root -> child, child wins on duplicate coordinates.
    let mut merged: Vec<(String, mojang::Library)> = Vec::new();
    for json in chain.iter().rev() {
        for library in &json.libraries {
            let key = mojang::library_key(&library.name);
            if let Some(slot) = merged.iter_mut().find(|(k, _)| *k == key) {
                slot.1 = library.clone();
            } else {
                merged.push((key, library.clone()));
            }
        }
    }

    let jvm_args = chain
        .iter()
        .rev()
        .filter_map(|j| j.arguments.as_ref().map(|a| a.jvm.clone()))
        .flatten()
        .collect::<Vec<_>>();
    let game_args = chain
        .iter()
        .rev()
        .filter_map(|j| j.arguments.as_ref().map(|a| a.game.clone()))
        .flatten()
        .collect::<Vec<_>>();

    let main_class = chain
        .iter()
        .find_map(|j| j.main_class.clone())
        .ok_or_else(|| crate::Error::msg(format!("版本「{id}」没有 mainClass")))?;
    let asset_index = chain.iter().find_map(|j| j.asset_index.clone());
    let java_major = chain.iter().find_map(|j| j.java_version.as_ref().map(|v| v.major_version));
    let java_component = chain
        .iter()
        .find_map(|j| j.java_version.as_ref().map(|v| v.component.clone()))
        .filter(|component| !component.is_empty());
    let minecraft_arguments = chain.iter().find_map(|j| j.minecraft_arguments.clone());
    let logging = chain
        .iter()
        .find_map(|j| j.logging.as_ref().and_then(|l| l.client.clone()));
    let kind = chain
        .iter()
        .find_map(|j| j.kind.clone())
        .unwrap_or_else(|| "release".to_string());

    let client = chain
        .iter()
        .rev()
        .find_map(|j| j.downloads.as_ref().and_then(|d| d.client.clone()))
        .or_else(|| {
            let path = dirs.version_jar(&vanilla_id);
            path.is_file().then(|| mojang::Artifact {
                url: String::new(),
                sha1: None,
                size: None,
                path: None,
            })
        });

    Ok(ResolvedVersion {
        id: chain[0].id.clone(),
        vanilla_id,
        main_class,
        asset_index,
        java_major,
        java_component,
        libraries: merged.into_iter().map(|(_, lib)| lib).collect(),
        jvm_args,
        game_args,
        minecraft_arguments,
        client,
        logging,
        kind,
    })
}

/// Substitute `${key}` placeholders in a single argument string.
pub fn substitute(input: &str, vars: &std::collections::HashMap<&str, String>) -> String {
    if !input.contains("${") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let key = &after[..end];
            if let Some(value) = vars.get(key) {
                out.push_str(value);
            } else {
                // Leave unknown placeholders untouched so the failure is visible.
                out.push_str("${");
                out.push_str(key);
                out.push('}');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn push_argument(
    argument: &Argument,
    vars: &std::collections::HashMap<&str, String>,
    out: &mut Vec<String>,
) {
    match argument {
        Argument::Plain(value) => out.push(substitute(value, vars)),
        Argument::Conditional { rules, value } => {
            if !mojang::rules_allow(Some(rules)) {
                return;
            }
            push_value(value, vars, out);
        }
    }
}

fn push_value(
    value: &ArgValue,
    vars: &std::collections::HashMap<&str, String>,
    out: &mut Vec<String>,
) {
    for item in value.iter() {
        out.push(substitute(item, vars));
    }
}

/// Absolute paths for the version's game directory.
pub fn game_dir_for(dirs: &DataDirs, instance: &Instance) -> PathBuf {
    dirs.game_dir(&instance.id, instance.isolated)
}

use crate::error::{Error, Result};
use crate::paths::DataDirs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JavaInfo {
    pub path: PathBuf,
    pub major: u32,
    pub version: String,
    pub vendor: Option<String>,
}

impl JavaInfo {
    pub fn label(&self) -> String {
        let vendor = self.vendor.clone().unwrap_or_else(|| "java".to_string());
        format!("{vendor} {}（{}）", self.version, self.path.display())
    }
}

fn java_binary() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

/// 候选 `java` 可执行文件，从最容易探测到的地方开始。
pub fn candidates(dirs: &DataDirs) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();

    if let Ok(java_home) = std::env::var("JAVA_HOME") {
        if !java_home.is_empty() {
            out.push(PathBuf::from(java_home).join("bin").join(java_binary()));
        }
    }

    // where java / which java
    let which = if cfg!(windows) { "where" } else { "which" };
    if let Ok(output) = std::process::Command::new(which).arg("java").output() {
        if output.status.success() {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let line = line.trim();
                if !line.is_empty() {
                    out.push(PathBuf::from(line));
                }
            }
        }
    }

    // 本启动器托管下载的运行时
    if let Ok(entries) = std::fs::read_dir(&dirs.java) {
        for entry in entries.flatten() {
            for nested in jdk_bin_dirs(&entry.path()) {
                out.push(nested);
            }
        }
    }

    // 官方启动器自带的运行时
    if let Ok(appdata) = std::env::var("APPDATA") {
        let runtime = PathBuf::from(appdata).join(".minecraft").join("runtime");
        if let Ok(entries) = std::fs::read_dir(runtime) {
            for entry in entries.flatten() {
                for nested in jdk_bin_dirs(&entry.path()) {
                    out.push(nested);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let roots = [
            r"C:\Program Files\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\Zulu",
            r"C:\Program Files\BellSoft",
            r"C:\Program Files\Amazon Corretto",
            r"C:\Program Files\Semeru",
        ];
        for root in roots {
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    for nested in jdk_bin_dirs(&entry.path()) {
                        out.push(nested);
                    }
                }
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            for root in [
                PathBuf::from(&local).join("Programs").join("Eclipse Adoptium"),
                PathBuf::from(&local).join("Programs").join("Microsoft"),
            ] {
                if let Ok(entries) = std::fs::read_dir(root) {
                    for entry in entries.flatten() {
                        for nested in jdk_bin_dirs(&entry.path()) {
                            out.push(nested);
                        }
                    }
                }
            }
        }
    }

    out.retain(|p| p.is_file());
    dedupe(out)
}

/// 给定 JDK/JRE 根目录（或装着若干 JDK 的目录），找出下面的 `bin/java`。
fn jdk_bin_dirs(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let direct = root.join("bin").join(java_binary());
    if direct.is_file() {
        found.push(direct);
        return found;
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("bin").join(java_binary());
            if candidate.is_file() {
                found.push(candidate);
            }
        }
    }
    found
}

fn dedupe(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for path in paths {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(path);
    }
    out
}

pub async fn probe(path: &Path) -> Result<JavaInfo> {
    let output = tokio::process::Command::new(path)
        .arg("-version")
        .output()
        .await
        .map_err(|err| Error::msg(format!("无法运行 {}：{err}", path.display())))?;
    let mut text = String::from_utf8_lossy(&output.stderr).to_string();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stdout).to_string();
    }
    parse_version_output(path, &text)
}

pub fn parse_version_output(path: &Path, text: &str) -> Result<JavaInfo> {
    let version = extract_quoted_version(text).ok_or_else(|| {
        Error::msg(format!(
            "无法解析 {} 的 `java -version` 输出",
            path.display()
        ))
    })?;
    let major = major_from_version(&version)
        .ok_or_else(|| Error::msg(format!("无法识别 Java 版本号「{version}」")))?;
    let vendor = text
        .lines()
        .next()
        .map(|line| line.split_whitespace().next().unwrap_or("").to_string())
        .filter(|s| !s.is_empty());
    Ok(JavaInfo {
        path: path.to_path_buf(),
        major,
        version,
        vendor,
    })
}

fn extract_quoted_version(text: &str) -> Option<String> {
    let start = text.find("version \"")? + "version \"".len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

pub fn major_from_version(version: &str) -> Option<u32> {
    // 1.8.0_401 -> 8 ; 21.0.5 -> 21 ; 17-ea -> 17
    let cleaned = version.trim_start_matches(|c: char| !c.is_ascii_digit());
    let mut parts = cleaned.split(|c: char| c == '.' || c == '-' || c == '_' || c == '+');
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

/// 探测所有候选，只保留真能跑的。
pub async fn detect_all(dirs: &DataDirs) -> Vec<JavaInfo> {
    let mut out = Vec::new();
    for path in candidates(dirs) {
        if let Ok(info) = probe(&path).await {
            out.push(info);
        }
    }
    out.sort_by_key(|j| std::cmp::Reverse(j.major));
    out
}

/// 选择运行时：优先选「刚好满足要求的最低版本」，否则退回最新的。
pub async fn select(
    dirs: &DataDirs,
    required: Option<u32>,
    override_path: Option<&Path>,
) -> Result<JavaInfo> {
    if let Some(path) = override_path {
        let info = probe(path).await?;
        if let Some(required) = required {
            if info.major < required {
                return Err(Error::msg(format!(
                    "{} 是 Java {}，但这个版本需要 Java {required}",
                    path.display(),
                    info.major
                )));
            }
        }
        return Ok(info);
    }

    let available = detect_all(dirs).await;
    if available.is_empty() {
        return Err(Error::NoJava(
            "。请安装一个 JDK，或启动时用 --java 指定路径".to_string(),
        ));
    }

    if let Some(required) = required {
        if let Some(found) = available
            .iter()
            .filter(|j| j.major >= required)
            .min_by_key(|j| j.major)
            .cloned()
        {
            return Ok(found);
        }
        return Err(Error::NoJava(format!(
            "能运行 Java {required}（本机最高只有 Java {}）。用 --java 指定路径",
            available[0].major
        )));
    }

    Ok(available[0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(major_from_version("1.8.0_401"), Some(8));
        assert_eq!(major_from_version("21.0.5"), Some(21));
        assert_eq!(major_from_version("17-ea"), Some(17));
    }

    #[test]
    fn parses_output() {
        let text = "openjdk version \"21.0.5\" 2024-10-15 LTS\nOpenJDK Runtime Environment Temurin-21.0.5+11 (build 21.0.5+11-LTS)\n";
        let info = parse_version_output(Path::new("java"), text).unwrap();
        assert_eq!(info.major, 21);
        assert_eq!(info.vendor.as_deref(), Some("openjdk"));
    }
}

use crate::error::{Error, Result};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use zip::write::SimpleFileOptions;

#[derive(Clone, Debug)]
pub struct SaveEntry {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
}

/// 存档就是 `saves/<名字>` 且里面有 `level.dat` 的目录。
pub fn list(game_dir: &Path) -> Vec<SaveEntry> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(game_dir.join("saves")) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !path.join("level.dat").is_file() {
            continue;
        }
        out.push(SaveEntry {
            name: entry.file_name().to_string_lossy().to_string(),
            bytes: dir_size(&path),
            modified: std::fs::metadata(&path)
                .ok()
                .and_then(|meta| meta.modified().ok()),
            path,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.modified));
    out
}

pub fn newest(game_dir: &Path) -> Option<String> {
    list(game_dir).into_iter().next().map(|save| save.name)
}

/// 只要名字，不统计大小 —— 给弹窗选项用，比 `list` 快得多。
pub fn names(game_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(game_dir.join("saves")) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("level.dat").is_file() {
            out.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    out.sort();
    out
}

/// 校验名字，避免 `..` 或分隔符跑出 saves 目录。
pub fn dir_of(game_dir: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(Error::msg(format!("存档名「{name}」不合法")));
    }
    let path = game_dir.join("saves").join(name);
    if !path.join("level.dat").is_file() {
        return Err(Error::msg(format!("没有找到存档「{name}」")));
    }
    Ok(path)
}

/// 把一个存档目录打成 zip（内部保留 `<名字>/...` 结构）。
pub fn export(game_dir: &Path, name: &str, dest: &Path) -> Result<PathBuf> {
    let source = dir_of(game_dir, name)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::create(dest)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut stack = vec![source.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(&source)
                .map_err(|_| Error::msg("路径不在存档目录里"))?
                .to_string_lossy()
                .replace('\\', "/");
            zip.start_file(format!("{name}/{relative}"), options)?;
            let mut input = std::fs::File::open(&path)?;
            std::io::copy(&mut input, &mut zip)?;
        }
    }
    zip.finish()?;
    Ok(dest.to_path_buf())
}

/// 导入 zip：自动识别「根目录就是一个存档」和「zip 里平铺 level.dat」两种打包方式。
pub fn import_zip(game_dir: &Path, archive_path: &Path) -> Result<SaveEntry> {
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    let mut root = None;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let name = entry.name().map(|n| n.to_string()).unwrap_or_default().replace('\\', "/");
        if name.ends_with("level.dat") {
            root = Some(name.trim_end_matches("level.dat").to_string());
            break;
        }
    }
    let root = root.ok_or_else(|| Error::msg("这个压缩包不是 Minecraft 存档（缺少 level.dat）"))?;

    let suggested = if root.is_empty() {
        archive_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "导入的存档".to_string())
    } else {
        root.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("导入的存档")
            .to_string()
    };

    let saves = game_dir.join("saves");
    std::fs::create_dir_all(&saves)?;
    let mut target_name = suggested.clone();
    let mut target = saves.join(&target_name);
    let mut suffix = 2;
    while target.exists() {
        target_name = format!("{suggested}-{suffix}");
        target = saves.join(&target_name);
        suffix += 1;
    }

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw = entry.name().map(|n| n.to_string()).unwrap_or_default().replace('\\', "/");
        if !raw.starts_with(&root) || entry.is_dir() {
            continue;
        }
        let relative = &raw[root.len()..];
        if relative.is_empty() || relative.contains("..") {
            continue;
        }
        let out = target.join(relative);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut writer)?;
    }

    if !target.join("level.dat").is_file() {
        return Err(Error::msg("解压后没有 level.dat，导入失败"));
    }
    Ok(SaveEntry {
        name: target_name,
        bytes: dir_size(&target),
        modified: std::fs::metadata(&target)
            .ok()
            .and_then(|meta| meta.modified().ok()),
        path: target,
    })
}

pub fn remove(game_dir: &Path, name: &str) -> Result<()> {
    let path = dir_of(game_dir, name)?;
    std::fs::remove_dir_all(path)?;
    Ok(())
}

pub fn rename(game_dir: &Path, from: &str, to: &str) -> Result<()> {
    let to = to.trim();
    if to.is_empty() || to.contains('/') || to.contains('\\') || to.contains("..") {
        return Err(Error::msg(format!("存档名「{to}」不合法")));
    }
    let source = dir_of(game_dir, from)?;
    let target = game_dir.join("saves").join(to);
    if target.exists() {
        return Err(Error::msg(format!("已经有叫「{to}」的存档了")));
    }
    std::fs::rename(source, target)?;
    Ok(())
}

fn temp_zip_path() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("mcx-world-{stamp}-{}.zip", std::process::id()))
}

/// 从网址（或本地路径）拿一个世界压缩包，导入到实例。
///
/// Modrinth 不托管世界存档，所以这里不假装有“世界商店”：
/// 你给 zip 链接，我负责下下来、校验目录结构、铺进 `saves/`。
pub async fn download(
    http: &reqwest::Client,
    game_dir: &Path,
    source: &str,
    name: Option<&str>,
) -> Result<SaveEntry> {
    let source = source.trim();
    let temp = temp_zip_path();

    if source.starts_with("http://") || source.starts_with("https://") {
        let response = http
            .get(source)
            .send()
            .await
            .map_err(|err| Error::msg(format!("下载失败：{err}")))?;
        if !response.status().is_success() {
            return Err(Error::msg(format!(
                "下载失败：服务器返回 {}",
                response.status()
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| Error::msg(format!("读取下载内容失败：{err}")))?;
        std::fs::write(&temp, &bytes)?;
    } else {
        let path = source
            .strip_prefix("file://")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(source));
        if !path.is_file() {
            return Err(Error::msg(format!("找不到文件：{}", path.display())));
        }
        std::fs::copy(&path, &temp)?;
    }

    let entry = import_zip(game_dir, &temp);
    let _ = std::fs::remove_file(&temp);
    let entry = entry?;
    if let Some(name) = name.map(str::trim).filter(|value| !value.is_empty()) {
        if name != entry.name {
            rename(game_dir, &entry.name, name)?;
            return Ok(SaveEntry {
                name: name.to_string(),
                path: game_dir.join("saves").join(name),
                ..entry
            });
        }
    }
    Ok(entry)
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

/// 给命令行/界面用的字节数格式。
pub fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn make_world(game_dir: &Path, name: &str) {
        let dir = game_dir.join("saves").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("level.dat"), b"fake").unwrap();
        std::fs::write(dir.join("region").with_extension("tmp"), b"x").unwrap();
    }

    #[test]
    fn lists_worlds() {
        let root = std::env::temp_dir().join("mcx-saves-list");
        let _ = std::fs::remove_dir_all(&root);
        make_world(&root, "生存");
        make_world(&root, "创造");
        let saves = list(&root);
        assert_eq!(saves.len(), 2);
        assert!(newest(&root).is_some());
    }

    #[test]
    fn rejects_traversal() {
        let root = std::env::temp_dir().join("mcx-saves-traversal");
        let _ = std::fs::remove_dir_all(&root);
        assert!(dir_of(&root, "../x").is_err());
        assert!(dir_of(&root, "a/b").is_err());
    }

    #[test]
    fn export_then_import_roundtrip() {
        let root = std::env::temp_dir().join("mcx-saves-roundtrip");
        let _ = std::fs::remove_dir_all(&root);
        make_world(&root, "生存");
        let zip_path = root.join("backup.zip");
        export(&root, "生存", &zip_path).unwrap();
        assert!(zip_path.is_file());

        let other = std::env::temp_dir().join("mcx-saves-roundtrip-2");
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&other).unwrap();
        let entry = import_zip(&other, &zip_path).unwrap();
        assert!(entry.path.join("level.dat").is_file());
        assert_eq!(list(&other).len(), 1);
    }

    #[test]
    fn import_flat_pack() {
        let root = std::env::temp_dir().join("mcx-saves-flat");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("flat.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("level.dat", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"fake").unwrap();
            zip.finish().unwrap();
        }
        let entry = import_zip(&root, &zip_path).unwrap();
        assert_eq!(entry.name, "flat");
        assert!(entry.path.join("level.dat").is_file());
    }
}

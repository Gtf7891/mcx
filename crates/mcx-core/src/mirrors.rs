use std::sync::atomic::{AtomicU8, Ordering};

/// BMCLAPI：国内常用的 Mojang / Fabric 镜像，路径与原站一一对应。
pub const BMCLAPI: &str = "https://bmclapi2.bangbang93.com";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceMode {
    /// 官方优先，失败自动切镜像（默认）。
    #[default]
    Auto,
    /// 只用官方。
    Official,
    /// 镜像优先，失败回官方。
    Mirror,
}

impl SourceMode {
    pub fn parse(raw: &str) -> crate::error::Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "自动" => Ok(SourceMode::Auto),
            "official" | "mojang" | "官方" => Ok(SourceMode::Official),
            "mirror" | "bmclapi" | "镜像" => Ok(SourceMode::Mirror),
            other => Err(crate::error::Error::msg(format!(
                "未知下载源「{other}」，可选：auto / official / mirror"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SourceMode::Auto => "auto",
            SourceMode::Official => "official",
            SourceMode::Mirror => "mirror",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SourceMode::Auto => "自动（国内镜像优先，失败回官方）",
            SourceMode::Official => "仅官方",
            SourceMode::Mirror => "镜像优先（BMCLAPI）",
        }
    }
}

static MODE: AtomicU8 = AtomicU8::new(0);

pub fn set_mode(mode: SourceMode) {
    let value = match mode {
        SourceMode::Auto => 0,
        SourceMode::Official => 1,
        SourceMode::Mirror => 2,
    };
    MODE.store(value, Ordering::Relaxed);
}

pub fn mode() -> SourceMode {
    match MODE.load(Ordering::Relaxed) {
        1 => SourceMode::Official,
        2 => SourceMode::Mirror,
        _ => SourceMode::Auto,
    }
}

/// 把官方 URL 映射到 BMCLAPI；不是已知站点就返回 `None`。
pub fn mirror_for(url: &str) -> Option<String> {
    let map: [(&str, &str); 8] = [
        ("https://piston-meta.mojang.com", ""),
        ("https://piston-data.mojang.com", ""),
        ("https://launchermeta.mojang.com", ""),
        ("https://launcher.mojang.com", ""),
        ("https://resources.download.minecraft.net", "/assets"),
        ("https://libraries.minecraft.net", "/maven"),
        ("https://maven.minecraftforge.net", "/maven"),
        ("https://maven.neoforged.net/releases", "/maven"),
    ];
    for (official, suffix) in map {
        if let Some(rest) = url.strip_prefix(official) {
            return Some(format!("{BMCLAPI}{suffix}{rest}"));
        }
    }
    // Fabric / Quilt 的 profile 与 maven
    if let Some(rest) = url.strip_prefix("https://meta.fabricmc.net") {
        return Some(format!("{BMCLAPI}/fabric-meta{rest}"));
    }
    if let Some(rest) = url.strip_prefix("https://maven.fabricmc.net") {
        return Some(format!("{BMCLAPI}/maven{rest}"));
    }
    if let Some(rest) = url.strip_prefix("https://meta.quiltmc.org") {
        return Some(format!("{BMCLAPI}/quilt-meta{rest}"));
    }
    if let Some(rest) = url.strip_prefix("https://maven.quiltmc.org") {
        return Some(format!("{BMCLAPI}/maven{rest}"));
    }
    None
}

/// 按当前模式给出尝试顺序：官方、镜像（或其反序）。
pub fn candidates(url: &str) -> Vec<String> {
    let mirror = mirror_for(url);
    let mut out = Vec::with_capacity(2);
    match mode() {
        SourceMode::Official => out.push(url.to_string()),
        SourceMode::Mirror => {
            if let Some(mirror) = &mirror {
                out.push(mirror.clone());
            }
            out.push(url.to_string());
        }
        SourceMode::Auto => {
            if let Some(mirror) = mirror {
                out.push(mirror);
            }
            out.push(url.to_string());
        }
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_mojang_hosts() {
        assert_eq!(
            mirror_for("https://libraries.minecraft.net/org/x/a.jar").as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/org/x/a.jar")
        );
        assert_eq!(
            mirror_for("https://resources.download.minecraft.net/ab/abcd").as_deref(),
            Some("https://bmclapi2.bangbang93.com/assets/ab/abcd")
        );
        assert_eq!(
            mirror_for("https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml")
                .as_deref(),
            Some("https://bmclapi2.bangbang93.com/maven/net/neoforged/neoforge/maven-metadata.xml")
        );
        assert!(mirror_for("https://cdn.modrinth.com/x").is_none());
    }

    #[test]
    fn auto_prefers_mirror() {
        set_mode(SourceMode::Auto);
        let list = candidates("https://libraries.minecraft.net/a.jar");
        assert_eq!(list.len(), 2);
        assert!(list[0].contains("bmclapi2"));
        assert!(list[1].starts_with("https://libraries.minecraft.net"));

        set_mode(SourceMode::Official);
        let list = candidates("https://libraries.minecraft.net/a.jar");
        assert_eq!(list.len(), 1);
        assert!(list[0].starts_with("https://libraries.minecraft.net"));
        set_mode(SourceMode::Auto);
    }
}

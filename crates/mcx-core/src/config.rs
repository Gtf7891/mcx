use crate::error::Result;
use crate::instance::MemoryConfig;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 全局设置：界面上能调的、CLI 也能调的，都放在这里。
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    /// 按物理内存自动分配（默认）；关掉后用下面的显式值。
    #[serde(default = "default_true")]
    pub memory_auto: bool,
    /// 显式上限（MB），`memory_auto` 为真时忽略。
    #[serde(default)]
    pub memory_max_mb: Option<u32>,
    #[serde(default)]
    pub memory_min_mb: Option<u32>,
    /// 全局 Java 路径；留空则自动查找。
    #[serde(default)]
    pub java: Option<PathBuf>,
    /// 全局玩家名（离线登录）。
    #[serde(default)]
    pub player: Option<String>,
    /// 搜索结果翻译：off / online（Google 公开接口，可关）。
    #[serde(default)]
    pub translate: TranslateMode,
    #[serde(default)]
    pub translate_endpoint: Option<String>,
    #[serde(default)]
    pub translate_model: Option<String>,
    /// 列表缓动动画；老终端可以关掉。
    #[serde(default = "default_true")]
    pub animation: bool,
    /// 下载源：auto（官方优先，失败切镜像）/ official / mirror。
    #[serde(default)]
    pub source: crate::mirrors::SourceMode,
    /// 微软登录用的客户端 ID；留空用内置的公开 ID。
    #[serde(default)]
    pub ms_client_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TranslateMode {
    #[default]
    Off,
    Online,
    Local,
}

impl TranslateMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "off" | "none" | "关" => Ok(TranslateMode::Off),
            "online" | "on" | "google" | "开" | "在线" => Ok(TranslateMode::Online),
            "local" | "ollama" | "本地" | "模型" => Ok(TranslateMode::Local),
            other => Err(crate::error::Error::msg(format!(
                "未知翻译模式「{other}」，可选：off / online / local"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TranslateMode::Off => "off",
            TranslateMode::Online => "online",
            TranslateMode::Local => "local",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TranslateMode::Off => "关闭",
            TranslateMode::Online => "在线翻译",
            TranslateMode::Local => "本地模型",
        }
    }
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory_auto: true,
            memory_max_mb: None,
            memory_min_mb: None,
            java: None,
            player: None,
            translate: TranslateMode::Off,
            translate_endpoint: None,
            translate_model: None,
            animation: true,
            source: crate::mirrors::SourceMode::Auto,
            ms_client_id: None,
        }
    }
}

impl Config {
    pub fn path(root: &Path) -> PathBuf {
        root.join("config.json")
    }

    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        std::fs::write(Self::path(root), serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    /// 真正传给 JVM 的内存：自动模式按物理内存算，否则用配置值。
    pub fn effective_memory(&self) -> MemoryConfig {
        if self.memory_auto {
            auto_memory()
        } else {
            let max = self.memory_max_mb.unwrap_or(4096).max(512);
            let min = self.memory_min_mb.unwrap_or(max / 4).clamp(256, max);
            MemoryConfig {
                min: mb_to_jvm(min),
                max: mb_to_jvm(max),
            }
        }
    }

    pub fn summary(&self) -> String {
        let memory = self.effective_memory();
        let source = if self.memory_auto { "自动" } else { "手动" };
        format!("{source} {} / {}", memory.max, memory.min)
    }

    pub fn translate_endpoint(&self) -> String {
        self.translate_endpoint
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:11434".to_string())
    }

    pub fn translate_model(&self) -> String {
        self.translate_model
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "qwen2.5:0.5b".to_string())
    }

    pub fn ms_client_id(&self) -> String {
        self.ms_client_id
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| crate::auth::DEFAULT_CLIENT_ID.to_string())
    }
}

/// `8G` / `6144M` / `4096` -> MB。
pub fn parse_memory_mb(raw: &str) -> crate::error::Result<u32> {
    let text = raw.trim().to_ascii_uppercase();
    let (number, multiplier) = if let Some(rest) = text.strip_suffix('G') {
        (rest, 1024)
    } else if let Some(rest) = text.strip_suffix('M') {
        (rest, 1)
    } else {
        (text.as_str(), 1)
    };
    let value: u32 = number
        .trim()
        .parse()
        .map_err(|_| crate::error::Error::msg(format!("看不懂的内存大小「{raw}」，试试 8G / 6144M")))?;
    let mb = value.saturating_mul(multiplier);
    if mb < 256 {
        return Err(crate::error::Error::msg("内存至少要 256M"));
    }
    Ok(mb)
}

pub fn mb_to_jvm(mb: u32) -> String {
    if mb % 1024 == 0 {
        format!("{}G", mb / 1024)
    } else {
        format!("{mb}M")
    }
}

/// 读物理内存（MB）。
pub fn total_ram_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 {
            return Some(status.ullTotalPhys / (1024 * 1024));
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb: u64 = rest.trim().trim_end_matches(" kB").trim().parse().ok()?;
                return Some(kb / 1024);
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(bytes / (1024 * 1024))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// 给了总内存就想一个“不容易卡死也不会撑爆”的默认值：
/// 一半内存，夹在 2G–16G，按 512M 取整，给系统留够余量。
pub fn auto_memory() -> MemoryConfig {
    let total = total_ram_mb().unwrap_or(8192);
    let half = (total / 2) as u32;
    // 取整到 1G，界面上显示成 15G 这种好读的数字。
    let max = ((half.clamp(2048, 16384) / 1024) * 1024).max(2048);
    let min = ((max / 4) / 1024 * 1024).max(1024);
    MemoryConfig {
        min: mb_to_jvm(min),
        max: mb_to_jvm(max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_memory_is_sane() {
        let memory = auto_memory();
        assert!(memory.max.ends_with('G') || memory.max.ends_with('M'));
    }

    #[test]
    fn manual_memory_roundtrip() {
        let config = Config {
            memory_auto: false,
            memory_max_mb: Some(8192),
            memory_min_mb: Some(2048),
            ..Config::default()
        };
        let memory = config.effective_memory();
        assert_eq!(memory.max, "8G");
        assert_eq!(memory.min, "2G");
    }

    #[test]
    fn translate_mode_parses() {
        assert_eq!(TranslateMode::parse("在线").unwrap(), TranslateMode::Online);
        assert_eq!(TranslateMode::parse("off").unwrap(), TranslateMode::Off);
    }
}

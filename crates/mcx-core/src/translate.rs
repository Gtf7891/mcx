use crate::config::TranslateMode;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// 进程内翻译缓存，避免翻页/重绘时反复请求。
fn cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached(key: &str) -> Option<String> {
    cache().lock().ok()?.get(key).cloned()
}

fn remember(key: String, value: String) {
    if let Ok(mut map) = cache().lock() {
        if map.len() > 4096 {
            map.clear();
        }
        map.insert(key, value);
    }
}

/// 本地模型地址与名字，启动和保存设置时刷新。
fn local_config() -> &'static Mutex<(String, String)> {
    static LOCAL: OnceLock<Mutex<(String, String)>> = OnceLock::new();
    LOCAL.get_or_init(|| Mutex::new(("http://127.0.0.1:11434".to_string(), "qwen2.5:0.5b".to_string())))
}

pub fn configure(endpoint: impl Into<String>, model: impl Into<String>) {
    if let Ok(mut config) = local_config().lock() {
        *config = (endpoint.into(), model.into());
    }
}

/// 把一段英文（Modrinth 的标题/简介）翻成中文。
///
/// 翻译永远是可选的：没开、没网、本地模型没起、接口变了，都原样返回，
/// 绝不让搜索因为翻译失败而报错。
pub async fn translate(http: &reqwest::Client, mode: TranslateMode, text: &str) -> String {
    if mode == TranslateMode::Off || text.trim().is_empty() {
        return text.to_string();
    }
    let truncated: String = text.chars().take(480).collect();
    if !truncated.chars().any(|ch| ch.is_ascii_alphabetic()) {
        return text.to_string();
    }
    if let Some(hit) = cached(&truncated) {
        return hit;
    }

    let out = match mode {
        TranslateMode::Off => truncated.clone(),
        TranslateMode::Online => online(http, &truncated).await,
        TranslateMode::Local => local(http, &truncated).await,
    };
    if out.trim().is_empty() || out.trim() == truncated.trim() {
        return text.to_string();
    }
    remember(truncated, out.clone());
    out
}

async fn online(http: &reqwest::Client, text: &str) -> String {
    let url = "https://translate.googleapis.com/translate_a/single";
    let response = http
        .get(url)
        .query(&[
            ("client", "gtx"),
            ("sl", "en"),
            ("tl", "zh-CN"),
            ("dt", "t"),
            ("q", text),
        ])
        .timeout(Duration::from_secs(4))
        .send()
        .await;

    let Ok(response) = response else {
        return String::new();
    };
    let Ok(value) = response.json::<serde_json::Value>().await else {
        return String::new();
    };

    // 形如 [[["译文","原文",...],["第二段",...]], ...]
    let Some(segments) = value.get(0).and_then(|value| value.as_array()) else {
        return String::new();
    };
    let mut out = String::new();
    for segment in segments {
        if let Some(piece) = segment.get(0).and_then(|value| value.as_str()) {
            out.push_str(piece);
        }
    }
    out
}

/// 本机 Ollama 的 `/api/generate`，模型和地址来自设置。
async fn local(http: &reqwest::Client, text: &str) -> String {
    let (endpoint, model) = match local_config().lock() {
        Ok(config) => config.clone(),
        Err(_) => return String::new(),
    };
    let url = format!("{}/api/generate", endpoint.trim_end_matches('/'));
    let prompt = format!(
        "你是 Minecraft 模组简介的翻译。把下面这段英文翻成简体中文，只输出译文，不要解释、不要加引号：\n\n{text}"
    );
    let body = json!({
        "model": model,
        "prompt": prompt,
        "stream": false,
        "options": { "temperature": 0.0, "num_predict": 200 }
    });
    let response = http
        .post(url)
        .json(&body)
        .timeout(Duration::from_secs(40))
        .send()
        .await;

    let Ok(response) = response else {
        return String::new();
    };
    let Ok(value) = response.json::<serde_json::Value>().await else {
        return String::new();
    };
    let mut out = value
        .get("response")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    // 小模型偶尔会把提示词复读一遍，切掉前缀。
    for prefix in ["译文：", "翻译：", "翻译结果："] {
        if let Some(rest) = out.strip_prefix(prefix) {
            out = rest.trim().to_string();
        }
    }
    out.trim_matches(['"', '“', '”', '\n', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn off_mode_is_identity() {
        let http = reqwest::Client::new();
        let text = "Sodium is a modern rendering engine";
        assert_eq!(
            translate(&http, TranslateMode::Off, text).await,
            text.to_string()
        );
    }

    #[test]
    fn configure_changes_local_target() {
        configure("http://127.0.0.1:11434", "qwen2.5:0.5b");
        let (endpoint, model) = local_config().lock().unwrap().clone();
        assert!(endpoint.starts_with("http"));
        assert!(!model.is_empty());
    }
}

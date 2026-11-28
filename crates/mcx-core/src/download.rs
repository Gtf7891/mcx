use crate::error::{Error, Result};
use crate::paths::ensure_parent;
use futures::StreamExt;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub struct Task {
    pub url: String,
    /// 备用下载地址（官方失败自动切镜像）。
    pub mirrors: Vec<String>,
    pub dest: PathBuf,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

impl Task {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>) -> Self {
        let url = url.into();
        let mirrors = crate::mirrors::candidates(&url);
        Self {
            mirrors,
            url,
            dest: dest.into(),
            sha1: None,
            size: None,
        }
    }

    pub fn with_sha1(mut self, sha1: Option<String>) -> Self {
        self.sha1 = sha1;
        self
    }

    pub fn with_size(mut self, size: Option<u64>) -> Self {
        self.size = size;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done_files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
    pub skipped_files: u64,
    pub failed_files: u64,
    pub current: String,
}

impl Progress {
    /// 百分比：优先按字节算，没有体积信息就退回按文件数。
    pub fn percent(&self) -> f32 {
        if self.total_bytes > 0 {
            (self.bytes as f32 / self.total_bytes as f32 * 100.0).clamp(0.0, 100.0)
        } else if self.total_files > 0 {
            (self.done_files as f32 / self.total_files as f32 * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        }
    }

    /// 终端里的进度条：`[##########          ] 50%`
    pub fn bar(&self, width: usize) -> String {
        let width = width.max(4);
        let pct = self.percent();
        let filled = ((pct / 100.0) * width as f32).round() as usize;
        let filled = filled.min(width);
        let mut out = String::with_capacity(width + 12);
        out.push('[');
        out.push_str(&"#".repeat(filled));
        out.push_str(&" ".repeat(width - filled));
        out.push(']');
        out.push_str(&format!("{pct:>3.0}%"));
        out
    }
}

impl std::fmt::Display for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {}/{}",
            self.bar(24),
            self.done_files,
            self.total_files
        )
    }
}

pub struct Downloader {
    http: reqwest::Client,
    concurrency: usize,
}

impl Downloader {
    pub fn new(http: reqwest::Client, concurrency: usize) -> Self {
        Self {
            http,
            concurrency: concurrency.max(1),
        }
    }

    /// Download every task, verifying SHA-1 when the manifest provides it.
    /// Existing files with a matching hash are skipped.
    pub async fn run<F>(&self, tasks: Vec<Task>, mut on_progress: F) -> Result<Progress>
    where
        F: FnMut(&Progress),
    {
        if tasks.is_empty() {
            return Ok(Progress::default());
        }

        let total = tasks.len() as u64;
        let total_bytes: u64 = tasks.iter().filter_map(|task| task.size).sum();
        let done = Arc::new(AtomicU64::new(0));
        let skipped = Arc::new(AtomicU64::new(0));
        let bytes = Arc::new(AtomicU64::new(0));

        let mut stream = futures::stream::iter(tasks.into_iter().map(|task| {
            let http = self.http.clone();
            let done = done.clone();
            let skipped = skipped.clone();
            let bytes = bytes.clone();
            async move {
                let size = task.size;
                let outcome = match download_one(&http, &task, &bytes).await {
                    Ok(outcome) => outcome,
                    Err(err) => return Err((task.dest.display().to_string(), err)),
                };
                if matches!(outcome, Outcome::Skipped) {
                    skipped.fetch_add(1, Ordering::Relaxed);
                    // 已存在的文件也算“已完成”，进度条才不会卡住。
                    if let Some(size) = size {
                        bytes.fetch_add(size, Ordering::Relaxed);
                    }
                }
                let progress = Progress {
                    done_files: done.fetch_add(1, Ordering::Relaxed) + 1,
                    total_files: total,
                    bytes: bytes.load(Ordering::Relaxed),
                    total_bytes,
                    skipped_files: skipped.load(Ordering::Relaxed),
                    failed_files: 0,
                    current: task.dest.display().to_string(),
                };
                Ok::<Progress, (String, Error)>(progress)
            }
        }))
        .buffer_unordered(self.concurrency);

        let mut last = Progress::default();
        let mut failures: Vec<(String, Error)> = Vec::new();
        // 每 150ms 推一次快照，进度条才是“流动”的，而不是一个文件跳一格。
        let mut ticker = tokio::time::interval(Duration::from_millis(150));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                item = stream.next() => match item {
                    Some(Ok(progress)) => {
                        last = progress;
                        on_progress(&last);
                    }
                    // 单个文件失败不拖垮整批：记下来，最后一起报。
                    Some(Err((path, err))) => failures.push((path, err)),
                    None => break,
                },
                _ = ticker.tick() => {
                    let snapshot = Progress {
                        done_files: done.load(Ordering::Relaxed),
                        total_files: total,
                        bytes: bytes.load(Ordering::Relaxed),
                        total_bytes,
                        skipped_files: skipped.load(Ordering::Relaxed),
                        failed_files: failures.len() as u64,
                        current: last.current.clone(),
                    };
                    on_progress(&snapshot);
                }
            }
        }

        if !failures.is_empty() {
            let mut message = format!("{} 个文件下载失败：", failures.len());
            for (path, err) in failures.iter().take(3) {
                message.push_str(&format!("\n  {path}：{err}"));
            }
            if failures.len() > 3 {
                message.push_str(&format!("\n  …还有 {} 个", failures.len() - 3));
            }
            return Err(Error::msg(message));
        }
        Ok(last)
    }
}

enum Outcome {
    Fetched,
    Skipped,
}

async fn download_one(http: &reqwest::Client, task: &Task, progress: &AtomicU64) -> Result<Outcome> {
    if task.dest.is_file() {
        if let Some(expected) = &task.sha1 {
            if file_sha1(&task.dest).await? == expected.to_ascii_lowercase() {
                return Ok(Outcome::Skipped);
            }
        } else if task
            .size
            .map(|size| std::fs::metadata(&task.dest).map(|m| m.len() == size).unwrap_or(false))
            .unwrap_or(true)
        {
            return Ok(Outcome::Skipped);
        }
    }

    // 多个源：官方 / 镜像按配置排序，一个不行就换下一个。
    let urls = if task.mirrors.is_empty() {
        vec![task.url.clone()]
    } else {
        task.mirrors.clone()
    };
    let mut last_error = None;
    let mut attempted = 0usize;
    for url in urls {
        for attempt in 0..3u32 {
            attempted += 1;
            match fetch(http, &url, task, progress).await {
                Ok(outcome) => return Ok(outcome),
                Err(err) => {
                    let retryable = !matches!(err, Error::HashMismatch { .. });
                    last_error = Some(err);
                    if !retryable {
                        break;
                    }
                    let pause = Duration::from_millis(350 * u64::from(attempt + 1));
                    tokio::time::sleep(pause).await;
                }
            }
        }
    }
    match last_error {
        Some(err) => Err(Error::msg(format!(
            "{err}（已尝试 {attempted} 次，官方与镜像都不可用）"
        ))),
        None => Err(Error::msg("下载失败：没有可用地址")),
    }
}

async fn fetch(
    http: &reqwest::Client,
    url: &str,
    task: &Task,
    progress: &AtomicU64,
) -> Result<Outcome> {
    ensure_parent(&task.dest)?;
    let tmp = part_path(&task.dest);

    // 上次断掉的 .part 接着下（Range），慢盘 / 大文件不用从头再来。
    let mut existing = tokio::fs::metadata(&tmp)
        .await
        .map(|meta| meta.len())
        .unwrap_or(0);

    let mut request = http.get(url).timeout(Duration::from_secs(1200));
    if existing > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    let response = request.send().await?;

    // 服务器不认 Range 就从头写；416 说明 .part 已经不可续，也删掉重来。
    if existing > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(Error::msg("续传位置无效，已重新开始"));
    }
    let response = response.error_for_status()?;
    if existing > 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        existing = 0;
        let _ = tokio::fs::remove_file(&tmp).await;
    }

    let mut hasher = Sha1::new();
    if existing > 0 {
        // 已经落盘的部分也要进 SHA-1，否则校验必然对不上。
        let mut old = tokio::fs::File::open(&tmp).await?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = old.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        progress.fetch_add(existing, Ordering::Relaxed);
    }

    let mut file = if existing > 0 {
        tokio::fs::OpenOptions::new().append(true).open(&tmp).await?
    } else {
        tokio::fs::File::create(&tmp).await?
    };

    let mut written = 0u64;
    let mut body = response.bytes_stream();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(45), body.next()).await;
        let chunk = match next {
            // 卡住 45 秒没数据：保留 .part，交给下一轮续传。
            Err(_) => {
                progress.fetch_sub(existing + written, Ordering::Relaxed);
                return Err(Error::msg("连接停滞超过 45 秒"));
            }
            Ok(None) => break,
            Ok(Some(Ok(chunk))) => chunk,
            Ok(Some(Err(err))) => {
                progress.fetch_sub(existing + written, Ordering::Relaxed);
                return Err(err.into());
            }
        };
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        written += chunk.len() as u64;
        progress.fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    file.flush().await?;
    drop(file);

    let actual = hex_digest(&hasher.finalize());
    if let Some(expected) = &task.sha1 {
        if !actual.eq_ignore_ascii_case(expected) {
            progress.fetch_sub(existing + written, Ordering::Relaxed);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::HashMismatch {
                path: task.dest.clone(),
                expected: expected.clone(),
                actual,
            });
        }
    }

    tokio::fs::rename(&tmp, &task.dest).await?;
    Ok(Outcome::Fetched)
}

/// 断点续传的临时文件：保留完整文件名，只加 `.part`。
/// `with_extension` 会让 java.exe / java.dll 都变成 java.part。
pub fn part_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    dest.with_file_name(format!("{name}.part"))
}

pub async fn file_sha1(path: &Path) -> Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha1::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_digest(&hasher.finalize()))
}

pub fn hex_sha1(bytes: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    hex_digest(&hasher.finalize())
}

fn hex_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Quick existence check keyed by content hash (asset objects are content addressed).
pub fn object_path(objects_root: &Path, hash: &str) -> PathBuf {
    let prefix = &hash[..2];
    objects_root.join(prefix).join(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_of_empty() {
        assert_eq!(hex_sha1(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    #[test]
    fn progress_bar_reads_like_pcl() {
        let progress = Progress {
            done_files: 23,
            total_files: 46,
            bytes: 800,
            total_bytes: 1000,
            ..Progress::default()
        };
        assert_eq!(progress.percent().round() as u32, 80);
        assert_eq!(progress.bar(10), "[########  ] 80%");
    }

    #[test]
    fn object_layout() {
        let p = object_path(Path::new("objects"), "abcdef1234");
        assert!(p.ends_with("objects/ab/abcdef1234"));
    }

    #[test]
    fn part_file_keeps_full_name() {
        assert_eq!(
            part_path(Path::new("C:/rt/bin/java.exe")),
            Path::new("C:/rt/bin/java.exe.part")
        );
        assert_ne!(
            part_path(Path::new("C:/rt/bin/java.exe")),
            part_path(Path::new("C:/rt/bin/java.dll"))
        );
    }
}

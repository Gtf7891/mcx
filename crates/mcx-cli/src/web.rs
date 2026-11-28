//! 图形界面：一个只监听 127.0.0.1 的微型 HTTP 服务，浏览器就是窗口。
//!
//! 为什么不做原生窗口：这样 GUI / TUI / CLI 共用同一套核心和同一份 config.json，
//! 不新增重量级依赖，二进制依然是一个文件；界面里改设置、装模组、启动游戏
//! 走的是和命令行完全相同的代码路径。

use mcx_core::auth::AuthSession;
use mcx_core::config::{self, Config, TranslateMode};
use mcx_core::error::Result;
use mcx_core::instance::{Instance, InstanceStore, LoaderKind, LoaderSpec, MemoryConfig};
use mcx_core::launch::{self, LaunchRequest};
use mcx_core::mirrors::{self, SourceMode};
use mcx_core::modrinth::{self, ContentKind, InstallRequest, SearchOptions};
use mcx_core::paths::DataDirs;
use mcx_core::{modpack, mojang, saves, translate};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const INDEX: &str = include_str!("../web/index.html");
const CSS: &str = include_str!("../web/style.css");
const JS: &str = include_str!("../web/app.js");

// ------------------------------------------------------------------ 共享状态

#[derive(Default)]
struct Logs {
    lines: VecDeque<String>,
    seq: u64,
}

struct Running {
    pid: u32,
    name: String,
    since: Instant,
}

struct Shared {
    dirs: DataDirs,
    store: InstanceStore,
    http: reqwest::Client,
    config: Mutex<Config>,
    logs: Mutex<Logs>,
    /// 正在跑的长任务（下载 / 安装），同一时间只放一个，避免互相抢文件。
    job: Mutex<Option<String>>,
    game: Mutex<Option<Running>>,
}

impl Shared {
    fn log(&self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        if let Ok(mut logs) = self.logs.lock() {
            while logs.lines.len() >= 2000 {
                logs.lines.pop_front();
            }
            logs.lines.push_back(line);
            logs.seq += 1;
        }
    }

    fn config(&self) -> Config {
        self.config
            .lock()
            .map(|config| config.clone())
            .unwrap_or_default()
    }

    /// 候选实例：不填就用第一个。
    fn instance(&self, id: Option<&str>) -> Result<Instance> {
        match id.filter(|value| !value.is_empty() && *value != "auto") {
            Some(id) => self.store.find(id),
            None => self
                .store
                .list()?
                .into_iter()
                .next()
                .ok_or_else(|| mcx_core::error::Error::msg("还没有实例，先去「下载」装一个版本")),
        }
    }
}

// ------------------------------------------------------------------ HTTP 骨架

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn param(&self, key: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json(value: Value) -> Self {
        Response {
            status: 200,
            content_type: "application/json; charset=utf-8",
            body: value.to_string().into_bytes(),
        }
    }

    fn err(message: impl Into<String>) -> Self {
        Response {
            status: 200,
            content_type: "application/json; charset=utf-8",
            body: json!({ "error": message.into() }).to_string().into_bytes(),
        }
    }

    fn asset(text: &'static str, content_type: &'static str) -> Self {
        Response {
            status: 200,
            content_type,
            body: text.as_bytes().to_vec(),
        }
    }
}

pub async fn run(
    dirs: DataDirs,
    store: InstanceStore,
    http: reqwest::Client,
    port: u16,
    no_open: bool,
) -> color_eyre::Result<()> {
    let config = Config::load(&dirs.root);
    mirrors::set_mode(config.source);
    translate::configure(config.translate_endpoint(), config.translate_model());

    let shared = Arc::new(Shared {
        dirs: dirs.clone(),
        store,
        http,
        config: Mutex::new(config),
        logs: Mutex::new(Logs::default()),
        job: Mutex::new(None),
        game: Mutex::new(None),
    });
    shared.log(format!("mcx 图形界面 · 数据目录 {}", dirs.root.display()));

    // 端口被占用时顺延，避免第二次打开直接报错。
    let mut listener = None;
    let mut chosen = port;
    for offset in 0..20u16 {
        let candidate = port.saturating_add(offset);
        match TcpListener::bind(("127.0.0.1", candidate)).await {
            Ok(found) => {
                chosen = candidate;
                listener = Some(found);
                break;
            }
            Err(_) => continue,
        }
    }
    let listener = listener.ok_or_else(|| {
        color_eyre::eyre::eyre!("端口 {port} 附近都被占用了，用 --port 换一个")
    })?;

    let url = format!("http://127.0.0.1:{chosen}");
    println!("图形界面已启动：{url}");
    println!("关闭窗口后按 Ctrl+C 结束服务");
    if !no_open {
        open_browser(&url);
    }

    loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(err) => {
                shared.log(format!("连接失败：{err}"));
                continue;
            }
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            if let Err(err) = serve(stream, shared).await {
                // 浏览器提前断开很常见，不当错误刷屏。
                let _ = err;
            }
        });
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        // 优先用 Edge 的 app 模式：没有地址栏和标签页，就是一个启动器自己的窗口。
        for base in [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ] {
            if std::path::Path::new(base).is_file()
                && std::process::Command::new(base)
                    .args([format!("--app={url}"), "--window-size=1180,780".to_string()])
                    .spawn()
                    .is_ok()
            {
                return;
            }
        }
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

async fn serve(mut stream: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    let Some(request) = read_request(&mut stream).await? else {
        return Ok(());
    };
    let response = route(&request, &shared).await;
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        response.status,
        if response.status == 200 { "OK" } else { "ERR" },
        response.content_type,
        response.body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&response.body).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut chunk = [0u8; 8192];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..read]);
        let Some(head_end) = find(&buf, b"\r\n\r\n") else {
            if buf.len() > 1 << 20 {
                return Ok(None);
            }
            continue;
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split_whitespace();
        let method = first.next().unwrap_or("GET").to_string();
        let target = first.next().unwrap_or("/").to_string();
        let mut content_length = 0usize;
        let mut host = String::new();
        for line in lines {
            if let Some((key, value)) = line.split_once(':') {
                let key = key.trim().to_ascii_lowercase();
                if key == "content-length" {
                    content_length = value.trim().parse().unwrap_or(0);
                } else if key == "host" {
                    host = value.trim().to_string();
                }
            }
        }
        // 只认本机访问，挡住 DNS rebinding。
        if !host.is_empty()
            && !host.starts_with("127.0.0.1")
            && !host.starts_with("localhost")
        {
            return Ok(None);
        }
        let mut body = buf[head_end + 4..].to_vec();
        while body.len() < content_length {
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        body.truncate(content_length);
        let (path, query) = split_target(&target);
        return Ok(Some(Request {
            method,
            path,
            query,
            body,
        }));
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn split_target(target: &str) -> (String, Vec<(String, String)>) {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    let pairs = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (percent_decode(key), percent_decode(value)),
            None => (percent_decode(pair), String::new()),
        })
        .collect();
    (path.to_string(), pairs)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

// ------------------------------------------------------------------ 路由

async fn route(request: &Request, shared: &Arc<Shared>) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") => Response::asset(INDEX, "text/html; charset=utf-8"),
        ("GET", "/style.css") => Response::asset(CSS, "text/css; charset=utf-8"),
        ("GET", "/app.js") => Response::asset(JS, "application/javascript; charset=utf-8"),
        ("GET", "/api/state") => Response::json(state(shared)),
        ("GET", "/api/logs") => Response::json(logs(shared, request)),
        ("GET", "/api/search") => Response::json(search(shared, request).await),
        ("GET", "/api/game-versions") => Response::json(game_versions(shared, request).await),
        ("GET", "/api/project") => Response::json(project_versions(shared, request).await),
        ("GET", "/api/worlds") => Response::json(worlds(shared, request)),
        ("POST", "/api/launch") => Response::json(launch_instance(shared, request)),
        ("POST", "/api/stop") => Response::json(stop(shared)),
        ("POST", "/api/install") => Response::json(install(shared, request)),
        ("POST", "/api/modpack") => Response::json(install_modpack(shared, request)),
        ("POST", "/api/install-version") => Response::json(install_version(shared, request)),
        ("POST", "/api/config") => Response::json(save_config(shared, request)),
        ("POST", "/api/translate") => Response::json(translate_texts(shared, request).await),
        ("POST", "/api/world/import") => Response::json(world_import(shared, request)),
        ("POST", "/api/world/export") => Response::json(world_export(shared, request)),
        ("POST", "/api/instance/delete") => Response::json(delete_instance(shared, request)),
        ("POST", "/api/instance/config") => Response::json(instance_config(shared, request)),
        ("GET", path) if path.starts_with("/api/") => Response::err("没有这个接口"),
        _ => Response {
            status: 404,
            content_type: "text/plain; charset=utf-8",
            body: b"404".to_vec(),
        },
    }
}

// ------------------------------------------------------------------ 数据

fn state(shared: &Arc<Shared>) -> Value {
    let config = shared.config();
    let memory = config.effective_memory();
    let instances: Vec<Value> = shared
        .store
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|instance| {
            let game_dir = shared.store.game_dir(&instance);
            let mods = std::fs::read_dir(game_dir.join("mods"))
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|entry| entry.path().is_file())
                        .count()
                })
                .unwrap_or(0);
            let worlds = saves::names(&game_dir).len();
            json!({
                "id": instance.id,
                "name": instance.name,
                "mc_version": instance.mc_version,
                "loader": instance.loader_kind().as_str(),
                "loader_build": instance.loader.as_ref().map(|spec| spec.build.clone()),
                "isolated": instance.isolated,
                "memory": { "min": instance.memory.min, "max": instance.memory.max },
                "auto_memory": instance.auto_memory,
                "player": instance.player,
                "java": instance.java_override.map(|path| path.display().to_string()),
                "mods": mods,
                "worlds": worlds,
            })
        })
        .collect();

    let game = shared.game.lock().ok().and_then(|game| {
        game.as_ref().map(|running| {
            json!({
                "pid": running.pid,
                "name": running.name,
                "seconds": running.since.elapsed().as_secs(),
            })
        })
    });
    let job = shared.job.lock().ok().and_then(|job| job.clone());
    let auto = config::auto_memory();
    let mb = |value: &str| config::parse_memory_mb(value).unwrap_or(0);
    let account = mcx_core::auth::saved(&shared.dirs).map(|account| {
        json!({
            "name": account.name,
            "uuid": account.uuid,
            "online": !account.is_offline(),
        })
    });

    json!({
        "version": mcx_core::LAUNCHER_VERSION,
        "home": shared.dirs.root.display().to_string(),
        "account": account,
        "instances": instances,
        "game": game,
        "job": job,
        "config": {
            "memory_auto": config.memory_auto,
            "memory_max_mb": config.memory_max_mb,
            "memory_min_mb": config.memory_min_mb,
            "effective": { "min": memory.min, "max": memory.max, "min_mb": mb(&memory.min), "max_mb": mb(&memory.max) },
            "total_ram_mb": config::total_ram_mb(),
            "auto": { "min": auto.min, "max": auto.max, "min_mb": mb(&auto.min), "max_mb": mb(&auto.max) },
            "player": config.player,
            "java": config.java.as_ref().map(|path| path.display().to_string()),
            "translate": config.translate.as_str(),
            "translate_label": config.translate.label(),
            "translate_endpoint": config.translate_endpoint(),
            "translate_model": config.translate_model(),
            "source": config.source.as_str(),
            "animation": config.animation,
        }
    })
}

fn logs(shared: &Arc<Shared>, request: &Request) -> Value {
    let after: u64 = request
        .param("after")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let Ok(logs) = shared.logs.lock() else {
        return json!({ "next": after, "lines": [] });
    };
    let total = logs.seq;
    let skip = total.saturating_sub(logs.lines.len() as u64);
    let start = after.saturating_sub(skip) as usize;
    let lines: Vec<&String> = logs.lines.iter().skip(start).collect();
    json!({ "next": total, "lines": lines })
}

async fn search(shared: &Arc<Shared>, request: &Request) -> Value {
    let kind_raw = request.param("kind").unwrap_or("mod");
    let query = request.param("query").unwrap_or("").to_string();
    let instance = request
        .param("instance")
        .and_then(|id| shared.store.find(id).ok());
    let kind = match ContentKind::parse(kind_raw) {
        Ok(kind) => kind,
        Err(err) => return fail(err.to_string()),
    };
    let options = SearchOptions {
        query,
        kind,
        loader: instance
            .as_ref()
            .filter(|_| kind == ContentKind::Mod)
            .map(|instance| instance.loader_kind().as_str().to_string())
            .filter(|loader| loader != "vanilla"),
        mc_version: match request.param("version") {
            Some("all") => None,
            Some(version) if !version.trim().is_empty() => Some(version.to_string()),
            _ => instance.as_ref().map(|instance| instance.mc_version.clone()),
        },
        limit: 30,
        sort: request.param("sort").map(str::to_string),
        category: request.param("category").map(str::to_string),
    };
    match modrinth::search(&shared.http, &options).await {
        Ok(hits) => json!({
            "projects": hits.into_iter().map(|project| json!({
                "id": project.project_id,
                "slug": project.slug,
                "title": project.title,
                "description": project.description,
                "downloads": project.downloads,
                "follows": project.follows,
                "categories": project.categories,
                "author": project.author,
                "icon_url": project.icon_url,
                "date_modified": project.date_modified,
            })).collect::<Vec<_>>()
        }),
        Err(err) => json!({ "error": err.to_string() }),
    }
}

async fn game_versions(shared: &Arc<Shared>, request: &Request) -> Value {
    match mojang::fetch_manifest(&shared.http).await {
        Ok(manifest) => {
            let needle = request
                .param("query")
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let mut rows: Vec<_> = manifest
                .versions
                .into_iter()
                .filter(|entry| needle.is_empty() || entry.id.to_lowercase().contains(&needle))
                .collect();
            // 正式版排前面，快照放在后面，免得一打开全是 snapshot。
            rows.sort_by_key(|entry| if entry.kind == "release" { 0 } else { 1 });
            let versions: Vec<Value> = rows
                .into_iter()
                .take(120)
                .map(|entry| json!({ "id": entry.id, "kind": entry.kind, "released": entry.release_time }))
                .collect();
            json!({ "versions": versions })
        }
        Err(err) => json!({ "error": err.to_string() }),
    }
}

async fn project_versions(shared: &Arc<Shared>, request: &Request) -> Value {
    let project = request.param("project").unwrap_or("").to_string();
    let kind = match ContentKind::parse(request.param("kind").unwrap_or("mod")) {
        Ok(kind) => kind,
        Err(err) => return fail(err.to_string()),
    };
    let mc = request
        .param("instance")
        .and_then(|id| shared.store.find(id).ok())
        .map(|instance| instance.mc_version);
    match modrinth::versions(&shared.http, &project, kind, None, mc.as_deref()).await {
        Ok(rows) => json!({
            "versions": rows.into_iter().map(|row| json!({
                "id": row.id,
                "name": row.label(),
                "number": row.version_number,
                "game_versions": row.game_versions,
                "loaders": row.loaders,
                "file": row.primary_file().map(|file| file.filename.clone()),
                "size": row.primary_file().map(|file| file.size).unwrap_or(0),
            })).collect::<Vec<_>>()
        }),
        Err(err) => json!({ "error": err.to_string() }),
    }
}

fn worlds(shared: &Arc<Shared>, request: &Request) -> Value {
    let id = request.param("instance");
    match shared.instance(id) {
        Ok(instance) => {
            let game_dir = shared.store.game_dir(&instance);
            let names = saves::names(&game_dir);
            json!({ "worlds": names, "newest": names.first() })
        }
        Err(_) => json!({ "worlds": [] }),
    }
}

// ------------------------------------------------------------------ 动作

fn launch_instance(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let id = body.get("id").and_then(Value::as_str);
    let instance = match shared.instance(id) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    if let Ok(game) = shared.game.lock() {
        if game.is_some() {
            return fail("游戏已经在运行了");
        }
    }

    let config = shared.config();
    let player = instance
        .player
        .clone()
        .or_else(|| config.player.clone())
        .unwrap_or_else(|| "Player".to_string());
    let java = instance
        .java_override
        .clone()
        .or_else(|| config.java.clone());
    let memory = if instance.auto_memory {
        Some(config.effective_memory())
    } else {
        None
    };
    let name = instance.name.clone();
    let shared = shared.clone();
    tokio::spawn(async move {
        shared.log(format!("正在启动「{name}」…"));
        let auth = mcx_core::auth::current(&shared.dirs, &shared.http)
            .await
            .unwrap_or_else(|| AuthSession::offline(&player));
        let request = LaunchRequest {
            instance: instance.clone(),
            auth,
            java,
            memory,
            game_args: Vec::new(),
            jvm_args: Vec::new(),
            dry_run: false,
        };
        let log_shared = shared.clone();
        let plan = match launch::prepare(&shared.dirs, &shared.http, request, move |line| {
            log_shared.log(line);
        })
        .await
        {
            Ok(plan) => plan,
            Err(err) => {
                shared.log(format!("启动失败：{err}"));
                return;
            }
        };
        shared.log(format!(
            "已就绪 · {} · Java {} · {} 个依赖",
            plan.version_id, plan.java.major, plan.classpath_entries
        ));
        let mut child = match launch::spawn(&plan) {
            Ok(child) => child,
            Err(err) => {
                shared.log(format!("无法启动游戏进程：{err}"));
                return;
            }
        };
        let pid = child.id().unwrap_or(0);
        if let Ok(mut game) = shared.game.lock() {
            *game = Some(Running {
                pid,
                name: name.clone(),
                since: Instant::now(),
            });
        }
        shared.log(format!("游戏进程已启动（PID {pid}）"));
        if let Some(out) = child.stdout.take() {
            let shared = shared.clone();
            tokio::spawn(async move { pump(out, shared).await });
        }
        if let Some(err) = child.stderr.take() {
            let shared = shared.clone();
            tokio::spawn(async move { pump(err, shared).await });
        }
        match child.wait().await {
            Ok(status) => {
                let code = status
                    .code()
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "未知".to_string());
                shared.log(format!("游戏已退出（退出码 {code}）"));
            }
            Err(err) => shared.log(format!("等待进程失败：{err}")),
        }
        if let Ok(mut game) = shared.game.lock() {
            *game = None;
        }
    });
    json!({ "ok": true })
}

async fn pump<R>(reader: R, shared: Arc<Shared>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        shared.log(line);
    }
}

fn stop(shared: &Arc<Shared>) -> Value {
    let (pid, name) = match shared.game.lock() {
        Ok(game) => match game.as_ref() {
            Some(running) => (running.pid, running.name.clone()),
            None => return fail("现在没有在运行的游戏"),
        },
        Err(_) => return fail("状态锁坏了"),
    };
    #[cfg(windows)]
    let result = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    #[cfg(not(windows))]
    let result = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    match result {
        Ok(status) if status.success() => {
            shared.log(format!("已结束「{name}」（PID {pid}）"));
            json!({ "ok": true })
        }
        Ok(_) => fail("进程可能已经退出"),
        Err(err) => fail(err.to_string()),
    }
}

fn begin_job(shared: &Arc<Shared>, label: &str) -> std::result::Result<(), String> {
    let mut job = match shared.job.lock() {
        Ok(job) => job,
        Err(_) => return Err("任务状态锁坏了".to_string()),
    };
    if let Some(current) = job.as_ref() {
        return Err(format!("「{current}」还没结束，稍等一下"));
    }
    *job = Some(label.to_string());
    shared.log(format!("▶ {label}"));
    Ok(())
}

fn end_job(shared: &Arc<Shared>) {
    if let Ok(mut job) = shared.job.lock() {
        *job = None;
    }
}

fn install(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let kind = match ContentKind::parse(body.get("kind").and_then(Value::as_str).unwrap_or("mod")) {
        Ok(kind) => kind,
        Err(err) => return fail(err.to_string()),
    };
    let project = body
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let version = body
        .get("version")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let instance_id = body.get("instance").and_then(Value::as_str);
    let world = body
        .get("world")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    let instance = match shared.instance(instance_id) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    if project.is_empty() {
        return fail("缺少项目 ID");
    }
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&project)
        .to_string();
    if let Err(message) = begin_job(shared, &format!("安装 {title}")) {
        return fail(message);
    }

    let shared = shared.clone();
    tokio::spawn(async move {
        let log_shared = shared.clone();
        let request = InstallRequest {
            kind,
            project: &project,
            version_hint: version.as_deref(),
            world: world.as_deref(),
        };
        match modrinth::install(&shared.http, &shared.dirs, &instance, request, move |line| {
            log_shared.log(line);
        })
        .await
        {
            Ok(files) => shared.log(format!("✓ {title} 安装完成（{} 个文件）", files.len())),
            Err(err) => shared.log(format!("✗ {title} 安装失败：{err}")),
        }
        end_job(&shared);
    });
    json!({ "ok": true })
}

fn install_modpack(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let project = body
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if project.is_empty() {
        return fail("缺少项目 ID");
    }
    let version = body
        .get("version")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&project)
        .to_string();
    if let Err(message) = begin_job(shared, &format!("安装整合包 {title}")) {
        return fail(message);
    }

    let shared = shared.clone();
    tokio::spawn(async move {
        let log_shared = shared.clone();
        match modpack::install(
            &shared.http,
            &shared.dirs,
            &shared.store,
            &project,
            version.as_deref(),
            name.as_deref(),
            move |line| log_shared.log(line),
        )
        .await
        {
            Ok(outcome) => shared.log(format!(
                "✓ 整合包「{}」已就绪（{} 个文件 + {} 个覆盖文件）",
                outcome.instance.name,
                outcome.files,
                outcome.overrides
            )),
            Err(err) => shared.log(format!("✗ 整合包安装失败：{err}")),
        }
        end_job(&shared);
    });
    json!({ "ok": true })
}

fn install_version(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let mc = body
        .get("mc")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if mc.is_empty() {
        return fail("缺少游戏版本");
    }
    let loader = match LoaderKind::parse(body.get("loader").and_then(Value::as_str).unwrap_or("vanilla")) {
        Ok(kind) => kind,
        Err(err) => return fail(err.to_string()),
    };
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| mc.clone());
    let spec = if loader == LoaderKind::Vanilla {
        None
    } else {
        Some(LoaderSpec::new(loader, "latest"))
    };
    let instance = match shared
        .store
        .create(&name, &mc, spec, true, MemoryConfig::default())
    {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    if let Err(message) = begin_job(shared, &format!("下载 {mc}（{}）", instance.name)) {
        return fail(message);
    }

    let shared = shared.clone();
    tokio::spawn(async move {
        let request = LaunchRequest {
            instance: instance.clone(),
            auth: AuthSession::offline("Player"),
            java: None,
            memory: None,
            game_args: Vec::new(),
            jvm_args: Vec::new(),
            dry_run: false,
        };
        let log_shared = shared.clone();
        match launch::prepare(&shared.dirs, &shared.http, request, move |line| {
            log_shared.log(line);
        })
        .await
        {
            Ok(plan) => shared.log(format!(
                "✓ {} 下载完成 · {} 个依赖 · {} 个资源",
                plan.version_id, plan.classpath_entries, plan.asset_objects
            )),
            Err(err) => shared.log(format!("✗ 下载失败：{err}")),
        }
        end_job(&shared);
    });
    json!({ "ok": true })
}

fn save_config(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let mut config = shared.config();
    let mut restart = false;

    if let Some(value) = body.get("memory_auto").and_then(Value::as_bool) {
        config.memory_auto = value;
    }
    if let Some(value) = body.get("memory_max_mb").and_then(Value::as_u64) {
        config.memory_max_mb = Some(value as u32);
        if config.memory_auto && body.get("memory_auto").is_none() {
            config.memory_auto = false;
        }
    }
    if let Some(value) = body.get("memory_min_mb").and_then(Value::as_u64) {
        config.memory_min_mb = Some(value as u32);
    }
    if let Some(value) = body.get("player") {
        config.player = value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("auto"))
            .map(str::to_string);
    }
    if let Some(value) = body.get("java") {
        config.java = value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("auto"))
            .map(std::path::PathBuf::from);
    }
    if let Some(value) = body.get("translate") {
        match TranslateMode::parse(value.as_str().unwrap_or("off")) {
            Ok(mode) => config.translate = mode,
            Err(err) => return fail(err.to_string()),
        }
    }
    for (key, target) in [
        ("translate_endpoint", &mut config.translate_endpoint),
        ("translate_model", &mut config.translate_model),
    ] {
        if let Some(value) = body.get(key) {
            *target = value
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
        }
    }
    if let Some(value) = body.get("source").and_then(Value::as_str) {
        match SourceMode::parse(value) {
            Ok(mode) => config.source = mode,
            Err(err) => return fail(err.to_string()),
        }
        restart = true;
    }
    if let Some(value) = body.get("animation").and_then(Value::as_bool) {
        config.animation = value;
    }

    // 下限不能超过上限。
    if let (Some(max), Some(min)) = (config.memory_max_mb, config.memory_min_mb) {
        if min > max {
            config.memory_min_mb = Some(max / 2);
        }
    }

    if let Err(err) = config.save(&shared.dirs.root) {
        return fail(err.to_string());
    }
    if restart {
        mirrors::set_mode(config.source);
    }
    translate::configure(config.translate_endpoint(), config.translate_model());
    shared.log(format!("设置已保存：{}", config.summary()));
    if let Ok(mut current) = shared.config.lock() {
        *current = config.clone();
    }
    json!({ "ok": true, "summary": config.summary() })
}

async fn translate_texts(shared: &Arc<Shared>, request: &Request) -> Value {
    let config = shared.config();
    let body = request.json();
    let texts: Vec<String> = body
        .get("texts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::with_capacity(texts.len());
    for text in texts.iter().take(30) {
        out.push(translate::translate(&shared.http, config.translate, text).await);
    }
    json!({ "texts": out })
}

fn world_import(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let instance = match shared.instance(body.get("instance").and_then(Value::as_str)) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    let source = body
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if source.is_empty() {
        return fail("请填写 zip 链接或本地路径");
    }
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string);
    if let Err(message) = begin_job(shared, "导入世界") {
        return fail(message);
    }
    let shared = shared.clone();
    tokio::spawn(async move {
        let game_dir = shared.store.game_dir(&instance);
        match saves::download(&shared.http, &game_dir, &source, name.as_deref()).await {
            Ok(entry) => shared.log(format!(
                "✓ 世界「{}」已导入（{}）",
                entry.name,
                saves::human_bytes(entry.bytes)
            )),
            Err(err) => shared.log(format!("✗ 导入失败：{err}")),
        }
        end_job(&shared);
    });
    json!({ "ok": true })
}

fn world_export(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let instance = match shared.instance(body.get("instance").and_then(Value::as_str)) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    let world = body
        .get("world")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if world.is_empty() {
        return fail("请选择要备份的世界");
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let dest = shared
        .dirs
        .root
        .join("backups")
        .join(&instance.id)
        .join(format!("{world}-{stamp}.zip"));
    let game_dir = shared.store.game_dir(&instance);
    let label = world.clone();
    let shared = shared.clone();
    shared.log(format!("正在备份「{label}」…"));
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || saves::export(&game_dir, &world, &dest))
            .await
            .unwrap_or_else(|err| Err(mcx_core::error::Error::msg(err.to_string())));
        match result {
            Ok(path) => shared.log(format!("✓ 已备份到 {}", path.display())),
            Err(err) => shared.log(format!("✗ 备份失败：{err}")),
        }
    });
    json!({ "ok": true })
}

fn instance_config(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let id = body.get("id").and_then(Value::as_str).unwrap_or("");
    let mut instance = match shared.store.find(id) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    if let Some(value) = body.get("auto_memory").and_then(Value::as_bool) {
        instance.auto_memory = value;
    }
    if let Some(mb) = body.get("memory_max_mb").and_then(Value::as_u64) {
        instance.memory.max = config::mb_to_jvm(mb.min(1 << 20) as u32);
        instance.auto_memory = false;
    }
    if let Some(mb) = body.get("memory_min_mb").and_then(Value::as_u64) {
        instance.memory.min = config::mb_to_jvm(mb.min(1 << 20) as u32);
        instance.auto_memory = false;
    }
    if let Some(value) = body.get("java").and_then(Value::as_str) {
        instance.java_override = if value.trim().is_empty() || value == "auto" {
            None
        } else {
            Some(value.into())
        };
    }
    if let Some(value) = body.get("player").and_then(Value::as_str) {
        instance.player = if value.trim().is_empty() {
            None
        } else {
            Some(value.trim().to_string())
        };
    }
    if let Some(value) = body.get("isolated").and_then(Value::as_bool) {
        instance.isolated = value;
        let _ = std::fs::create_dir_all(shared.store.game_dir(&instance));
    }
    match shared.store.save(&instance) {
        Ok(()) => {
            shared.log(format!("已更新实例「{}」的设置", instance.name));
            json!({ "ok": true })
        }
        Err(err) => fail(err.to_string()),
    }
}

fn delete_instance(shared: &Arc<Shared>, request: &Request) -> Value {
    let body = request.json();
    let id = body.get("id").and_then(Value::as_str).unwrap_or("");
    let instance = match shared.store.find(id) {
        Ok(instance) => instance,
        Err(err) => return fail(err.to_string()),
    };
    if let Ok(game) = shared.game.lock() {
        if let Some(running) = game.as_ref() {
            if running.name == instance.name {
                return fail("先停止这个实例，再删除");
            }
        }
    }
    match shared.store.delete(&instance.id) {
        Ok(()) => {
            shared.log(format!("已删除实例「{}」", instance.name));
            json!({ "ok": true })
        }
        Err(err) => fail(err.to_string()),
    }
}

fn fail(message: impl Into<String>) -> Value {
    json!({ "error": message.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_target_and_decodes_query() {
        let (path, query) = split_target("/api/search?kind=mod&query=sodium%20%2B%20iris");
        assert_eq!(path, "/api/search");
        assert_eq!(query.len(), 2);
        assert_eq!(query[0], ("kind".to_string(), "mod".to_string()));
        assert_eq!(query[1].1, "sodium + iris");
    }

    #[test]
    fn decodes_plus_and_utf8() {
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        // 坏转义保持原样，不 panic。
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%4"), "%4");
    }

    #[test]
    fn finds_header_terminator() {
        assert_eq!(find(b"GET / HTTP/1.1\r\n\r\n", b"\r\n\r\n"), Some(14));
        assert_eq!(find(b"no terminator", b"\r\n\r\n"), None);
    }
}

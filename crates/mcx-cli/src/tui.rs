use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use mcx_core::auth::{self, AuthSession};
use mcx_core::config::{self, Config, TranslateMode};
use mcx_core::instance::{
    Instance, InstanceStore, LoaderKind, LoaderSpec, MemoryConfig,
};
use mcx_core::launch::{self, LaunchRequest};
use mcx_core::mojang::{self, VersionSummary};
use mcx_core::modpack;
use mcx_core::modrinth::{self, ContentKind, InstallRequest, Project};
use mcx_core::paths::DataDirs;
use mcx_core::saves::{self, human_bytes, SaveEntry};
use mcx_core::translate;
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Gauge, List, ListItem, ListState, Padding, Paragraph,
        Wrap,
    },
    Frame, Terminal,
};
use std::collections::HashMap;
use std::io::stdout;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

// 深色终端下的低饱和配色，重点信息才用高对比色。
const ACCENT: Color = Color::Rgb(122, 162, 247);
const ACCENT_SOFT: Color = Color::Rgb(187, 154, 247);
const OK: Color = Color::Rgb(158, 206, 106);
const WARN: Color = Color::Rgb(224, 175, 104);
const ERR: Color = Color::Rgb(247, 118, 142);
const DIM: Color = Color::Rgb(86, 95, 137);
const TEXT: Color = Color::Rgb(192, 202, 245);
const ROW_BG: Color = Color::Rgb(36, 40, 59);
const BAR: Color = Color::Rgb(48, 54, 78);
const GLOW: Color = Color::Rgb(56, 66, 100);

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub async fn run(
    dirs: DataDirs,
    store: InstanceStore,
    http: reqwest::Client,
) -> color_eyre::Result<()> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend)?;

    let result = event_loop(&mut terminal, dirs, store, http).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    result
}

// ------------------------------------------------------------------ 状态

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Launch,
    Download,
    Settings,
}

const TABS: [(Tab, &str); 3] = [
    (Tab::Launch, "启动"),
    (Tab::Download, "下载"),
    (Tab::Settings, "设置"),
];

/// 下载页左侧分类，对齐 PCL 的下载页。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cat {
    Version,
    Modpack,
    Mod,
    Datapack,
    ResourcePack,
    Shader,
    Saves,
}

const CATS: [Cat; 7] = [
    Cat::Version,
    Cat::Modpack,
    Cat::Mod,
    Cat::Datapack,
    Cat::ResourcePack,
    Cat::Shader,
    Cat::Saves,
];

impl Cat {
    fn label(self) -> &'static str {
        match self {
            Cat::Version => "游戏版本",
            Cat::Modpack => "整合包",
            Cat::Mod => "模组",
            Cat::Datapack => "数据包",
            Cat::ResourcePack => "资源包",
            Cat::Shader => "光影",
            Cat::Saves => "存档 / 世界",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Cat::Version => "◆",
            Cat::Modpack => "▣",
            Cat::Mod => "◇",
            Cat::Datapack => "◈",
            Cat::ResourcePack => "▤",
            Cat::Shader => "✧",
            Cat::Saves => "▦",
        }
    }

    fn kind(self) -> Option<ContentKind> {
        match self {
            Cat::Version | Cat::Saves => None,
            Cat::Modpack => Some(ContentKind::Modpack),
            Cat::Mod => Some(ContentKind::Mod),
            Cat::Datapack => Some(ContentKind::Datapack),
            Cat::ResourcePack => Some(ContentKind::ResourcePack),
            Cat::Shader => Some(ContentKind::Shader),
        }
    }

    fn needs_world(self) -> bool {
        matches!(self, Cat::Datapack)
    }

}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    MemoryAuto,
    MemoryMax,
    MemoryMin,
    Player,
    Translate,
    Animation,
    Source,
    Java,
}

const SETTINGS: [Setting; 8] = [
    Setting::MemoryAuto,
    Setting::MemoryMax,
    Setting::MemoryMin,
    Setting::Player,
    Setting::Translate,
    Setting::Animation,
    Setting::Source,
    Setting::Java,
];

impl Setting {
    fn label(self) -> &'static str {
        match self {
            Setting::MemoryAuto => "内存分配",
            Setting::MemoryMax => "内存上限",
            Setting::MemoryMin => "内存下限",
            Setting::Player => "玩家名",
            Setting::Translate => "结果翻译",
            Setting::Animation => "列表动画",
            Setting::Source => "下载源",
            Setting::Java => "Java 路径",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Setting::MemoryAuto => "按物理内存自动分配（一半，2–16G）",
            Setting::MemoryMax => "所有跟随全局的实例共用的上限",
            Setting::MemoryMin => "初始堆大小，过低会频繁 GC",
            Setting::Player => "离线登录用的名字",
            Setting::Translate => "下载页英文简介译为中文：在线 Google / 本地 Ollama",
            Setting::Animation => "列表滚动缓动，老终端可关",
            Setting::Source => "镜像优先（BMCLAPI），失败回官方",
            Setting::Java => "留空表示按版本要求自动挑选",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Search,
    WorldUrl,
    Player,
    Java,
    MemoryMax,
    MemoryMin,
}

enum Msg {
    Log(String),
    Idle,
    Hits(Vec<Project>),
    Versions(Vec<VersionSummary>),
    Instances,
    Translated(Vec<(String, String)>),
    DialogVersions(Vec<String>),
    Counts(String, usize, usize),
    Started(u32),
    Saves(Vec<SaveEntry>),
    WorldImported(String),
    Exited,
}

#[derive(Clone, Copy)]
enum Act {
    Tab(Tab),
    Cat(Cat),
    Instance(usize),
    Result(usize),
    Setting(usize),
    LaunchButton,
    PlayerName,
}

/// 安装前问清楚：装到哪个实例、哪个版本、哪个世界。
enum Action {
    Content {
        cat: Cat,
        title: String,
        project: String,
        kind: ContentKind,
    },
    Modpack {
        title: String,
        project: String,
    },
    Version {
        row: VersionSummary,
    },
    World {
        source: String,
    },
}

struct Field {
    label: &'static str,
    options: Vec<String>,
    index: usize,
    text: bool,
}

impl Field {
    fn choice(label: &'static str, options: Vec<String>, index: usize) -> Self {
        Self {
            label,
            options,
            index,
            text: false,
        }
    }

    fn text(label: &'static str, value: String) -> Self {
        Self {
            label,
            options: vec![value],
            index: 0,
            text: true,
        }
    }

    fn value(&self) -> String {
        self.options
            .get(self.index)
            .cloned()
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    fn cycle(&mut self, delta: isize) {
        if self.text || self.options.is_empty() {
            return;
        }
        let len = self.options.len() as isize;
        self.index = (self.index as isize + delta).rem_euclid(len) as usize;
    }
}

struct Dialog {
    title: String,
    fields: Vec<Field>,
    focus: usize,
    editing: bool,
    action: Action,
}

struct App {
    dirs: DataDirs,    store: InstanceStore,
    http: reqwest::Client,
    tx: mpsc::UnboundedSender<Msg>,
    config: Config,
    logs: Vec<String>,
    /// 0 全部 / 1 只看问题 / 2 只看错误。
    log_filter: u8,
    account: Option<AuthSession>,
    busy: bool,
    running: bool,
    /// 正在准备/启动（和 usy 分开：搜索、下载也叫 busy，但不该挡住启动）。
    launching: bool,
    /// 正在运行的 Minecraft 进程 id，用来「停止」。
    game_pid: Option<u32>,
    started: Instant,
    instances: Vec<Instance>,
    selected: usize,
    tab: Tab,
    cat: Cat,
    query: String,
    input: Option<(InputKind, String)>,
    dialog: Option<Dialog>,
    hits: Vec<Project>,
    versions: Vec<VersionSummary>,
    saves: Vec<SaveEntry>,
    dselected: usize,
    translations: HashMap<String, String>,
    translating: bool,
    translation_batches: usize,
    setting: usize,
    // 缓动状态：滚动位置、选中闪光、切页滑入
    off_launch: f32,
    off_dl: f32,
    launch_target: f32,
    dl_target: f32,
    quit: bool,
    pulse: f32,
    slide: f32,
    hits_map: Vec<(Rect, Act)>,
    /// 详情页的「内容」统计，按帧缓存，避免每帧遍历目录。
    detail_counts: (usize, usize),
    /// 已经请求过统计的实例 id，避免反复起后台任务。
    counts_for: Option<String>,
}

impl App {
    fn reload(&mut self) {
        match self.store.list() {
            Ok(instances) => {
                self.instances = instances;
                if self.selected >= self.instances.len() {
                    self.selected = self.instances.len().saturating_sub(1);
                }
            }
            Err(err) => self.logs.push(format!("读取实例失败：{err}")),
        }
        self.refresh_counts();
    }

    /// 目录统计放到后台线程：世界多了以后 `saves/` 的递归算大小很慢，
    /// 放在 UI 线程会直接卡住界面。
    fn refresh_counts(&mut self) {
        let Some(instance) = self.target() else {
            self.detail_counts = (0, 0);
            return;
        };
        if self.counts_for.as_deref() == Some(instance.id.as_str()) {
            return;
        }
        self.counts_for = Some(instance.id.clone());
        let game_dir = self.store.game_dir(&instance);
        let id = instance.id.clone();
        let tx = self.tx.clone();
        let task = move || {
            let mods = std::fs::read_dir(game_dir.join("mods"))
                .map(|entries| entries.flatten().filter(|e| e.path().is_file()).count())
                .unwrap_or(0);
            let worlds = saves::list(&game_dir).len();
            (mods, worlds)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(async move {
                    let counts = tokio::task::spawn_blocking(task).await.unwrap_or((0, 0));
                    let _ = tx.send(Msg::Counts(id, counts.0, counts.1));
                });
            }
            // 没有异步运行时（例如渲染测试）就直接算，反正只有一两次。
            Err(_) => self.detail_counts = task(),
        }
    }

    fn reload_config(&mut self) {
        self.config = Config::load(&self.dirs.root);
        translate::configure(self.config.translate_endpoint(), self.config.translate_model());
    }

    fn log(&mut self, line: impl Into<String>) {
        self.logs.push(line.into());
    }

    fn target(&self) -> Option<Instance> {
        self.instances.get(self.selected).cloned()
    }

    fn move_instance(&mut self, delta: isize) {
        if self.instances.is_empty() {
            return;
        }
        let len = self.instances.len() as isize;
        self.selected = (self.selected as isize + delta).clamp(0, len - 1) as usize;
        self.pulse = 1.0;
        self.refresh_counts();
    }

    fn move_result(&mut self, delta: isize) {
        let len = self.result_len() as isize;
        if len == 0 {
            return;
        }
        self.dselected = (self.dselected as isize + delta).clamp(0, len - 1) as usize;
        self.pulse = 1.0;
    }

    fn result_len(&self) -> usize {
        match self.cat {
            Cat::Version => self.versions.len(),
            Cat::Saves => self.saves.len(),
            _ => self.hits.len(),
        }
    }

    fn open_tab(&mut self, tab: Tab) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.slide = 8.0;
        if tab == Tab::Download && self.result_len() == 0 && !self.busy {
            self.search();
        }
        if tab == Tab::Settings {
            self.reload_config();
        }
    }

    fn set_cat(&mut self, cat: Cat) {
        if self.cat == cat {
            return;
        }
        self.cat = cat;
        self.dselected = 0;
        self.off_dl = 0.0;
        self.search();
    }

    /// 当前分类的数据来源：游戏版本走 Mojang，存档读本地，其余走 Modrinth。
    fn search(&mut self) {
        if self.busy {
            return;
        }
        if self.cat == Cat::Saves {
            let Some(instance) = self.target() else {
                self.saves.clear();
                self.log("还没有实例");
                return;
            };
            self.busy = true;
            let game_dir = self.store.game_dir(&instance);
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let rows = tokio::task::spawn_blocking(move || saves::list(&game_dir))
                    .await
                    .unwrap_or_default();
                let _ = tx.send(Msg::Log(format!("存档：{} 个", rows.len())));
                let _ = tx.send(Msg::Saves(rows));
                let _ = tx.send(Msg::Idle);
            });
            return;
        }
        self.busy = true;
        let cat = self.cat;
        let query = self.query.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        // 整合包会新建实例，不按当前实例的版本过滤。
        let (loader, mc_version) = if cat == Cat::Modpack {
            (None, None)
        } else {
            match self.target() {
                Some(instance) => (
                    match instance.loader_kind() {
                        LoaderKind::Fabric => Some("fabric".to_string()),
                        LoaderKind::Quilt => Some("quilt".to_string()),
                        _ => None,
                    },
                    Some(instance.mc_version),
                ),
                None => (None, None),
            }
        };

        tokio::spawn(async move {
            match cat {
                Cat::Version => match mojang::fetch_manifest(&http).await {
                    Ok(manifest) => {
                        let needle = query.trim().to_lowercase();
                        let rows: Vec<VersionSummary> = manifest
                            .versions
                            .into_iter()
                            .filter(|entry| {
                                needle.is_empty() || entry.id.to_lowercase().contains(&needle)
                            })
                            .take(80)
                            .collect();
                        let _ = tx.send(Msg::Log(format!("版本清单：{} 条", rows.len())));
                        let _ = tx.send(Msg::Versions(rows));
                    }
                    Err(err) => {
                        let _ = tx.send(Msg::Log(format!("错误：{err}")));
                    }
                },
                _ => {
                    let options = modrinth::SearchOptions {
                        query: query.clone(),
                        kind: cat.kind().expect("非游戏版本分类必有内容类型"),
                        loader: loader.clone(),
                        mc_version: mc_version.clone(),
                        limit: 30,
                        sort: None,
                        category: None,
                    };
                    match modrinth::search(&http, &options).await {
                        Ok(hits) => {
                            let _ = tx.send(Msg::Log(format!(
                                "{}：找到 {} 个结果",
                                cat.label(),
                                hits.len()
                            )));
                            let _ = tx.send(Msg::Hits(hits));
                        }
                        Err(err) => {
                            let _ = tx.send(Msg::Log(format!("错误：{err}")));
                        }
                    }
                }
            }
            let _ = tx.send(Msg::Idle);
        });
    }

    /// 翻译当前结果的前若干条简介（只翻一次，缓存住）。
    ///
    /// 分成 3 路并发，避免一条条串行等 6 秒把界面“晾”在那儿。
    fn request_translations(&mut self) {
        if self.config.translate == TranslateMode::Off
            || self.translating
            || self.cat == Cat::Version
            || self.cat == Cat::Saves
        {
            return;
        }
        let missing: Vec<(String, String)> = self
            .hits
            .iter()
            .take(12)
            .filter(|hit| !self.translations.contains_key(&hit.project_id))
            .map(|hit| (hit.project_id.clone(), hit.description.clone()))
            .collect();
        if missing.is_empty() {
            return;
        }

        let chunk = missing.len().div_ceil(3);
        let batches: Vec<Vec<(String, String)>> = missing
            .chunks(chunk.max(1))
            .map(|slice| slice.to_vec())
            .collect();
        self.translating = true;
        self.translation_batches = batches.len();
        let mode = self.config.translate;

        for batch in batches {
            let http = self.http.clone();
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let mut out = Vec::new();
                for (id, text) in batch {
                    let zh = translate::translate(&http, mode, &text).await;
                    if zh != text {
                        out.push((id, zh));
                    }
                }
                let _ = tx.send(Msg::Translated(out));
            });
        }
    }

    fn install_selected(&mut self) {
        if self.busy {
            self.log("正在忙，稍等一下");
            return;
        }
        match self.cat {
            Cat::Modpack => {
                if let Some(hit) = self.hits.get(self.dselected).cloned() {
                    self.open_modpack_dialog(hit);
                }
            }
            Cat::Saves => self.export_save(),
            Cat::Version => {
                if let Some(row) = self.versions.get(self.dselected).cloned() {
                    self.open_version_dialog(row);
                }
            }
            cat => {
                if let Some(hit) = self.hits.get(self.dselected).cloned() {
                    self.open_content_dialog(cat, hit);
                }
            }
        }
    }

    // ---------------------------------------------------------- 安装询问框

    fn instance_names(&self) -> Vec<String> {
        self.instances.iter().map(|i| i.name.clone()).collect()
    }

    fn world_names_for(&self, instance_name: &str) -> Vec<String> {
        self.instances
            .iter()
            .find(|instance| instance.name == instance_name)
            .map(|instance| saves::names(&self.store.game_dir(instance)))
            .unwrap_or_default()
    }

    fn open_content_dialog(&mut self, cat: Cat, hit: Project) {
        let Some(kind) = cat.kind() else {
            return;
        };
        let names = self.instance_names();
        if names.is_empty() {
            self.log("还没有实例：去下载页 1 游戏版本 / 2 整合包");
            return;
        }
        let current = self
            .instances
            .get(self.selected)
            .map(|instance| instance.name.clone());
        let default = current
            .and_then(|name| names.iter().position(|item| item == &name))
            .unwrap_or(0);
        let mut fields = vec![
            Field::choice("目标实例", names, default),
            Field::choice("版本", vec!["最新".to_string()], 0),
        ];
        if cat.needs_world() {
            let mut worlds = vec!["最新存档".to_string()];
            worlds.extend(self.world_names_for(&fields[0].value()));
            fields.push(Field::choice("目标世界", worlds, 0));
        }
        self.dialog = Some(Dialog {
            title: format!("安装 · {}", hit.title),
            fields,
            focus: 0,
            editing: false,
            action: Action::Content {
                cat,
                title: hit.title.clone(),
                project: hit.key().to_string(),
                kind,
            },
        });
        self.fetch_dialog_versions(hit.key(), kind);
    }

    fn open_modpack_dialog(&mut self, hit: Project) {
        self.dialog = Some(Dialog {
            title: format!("安装整合包 · {}", hit.title),
            fields: vec![
                Field::text("实例名", truncate_width(&hit.title, 24)),
                Field::choice("版本", vec!["最新".to_string()], 0),
            ],
            focus: 0,
            editing: false,
            action: Action::Modpack {
                title: hit.title.clone(),
                project: hit.key().to_string(),
            },
        });
        self.fetch_dialog_versions(hit.key(), ContentKind::Modpack);
    }

    fn open_version_dialog(&mut self, row: VersionSummary) {
        self.dialog = Some(Dialog {
            title: format!("下载游戏版本 · {}", row.id),
            fields: vec![
                Field::choice(
                    "加载器",
                    vec!["原版".to_string(), "Fabric".to_string(), "Quilt".to_string()],
                    0,
                ),
                Field::text("实例名", row.id.clone()),
            ],
            focus: 0,
            editing: false,
            action: Action::Version { row },
        });
    }

    fn open_world_dialog(&mut self, source: String) {
        let names = self.instance_names();
        if names.is_empty() {
            self.log("还没有实例：先建一个");
            return;
        }
        let current = self
            .instances
            .get(self.selected)
            .map(|instance| instance.name.clone());
        let default = current
            .and_then(|name| names.iter().position(|item| item == &name))
            .unwrap_or(0);
        self.dialog = Some(Dialog {
            title: "下载世界".to_string(),
            fields: vec![
                Field::choice("目标实例", names, default),
                Field::text("世界名", String::new()),
            ],
            focus: 0,
            editing: false,
            action: Action::World { source },
        });
    }

    fn fetch_dialog_versions(&mut self, project: &str, kind: ContentKind) {
        let http = self.http.clone();
        let tx = self.tx.clone();
        let project = project.to_string();
        tokio::spawn(async move {
            if let Ok(rows) = modrinth::versions(&http, &project, kind, None, None).await {
                let list: Vec<String> = rows
                    .iter()
                    .take(15)
                    .map(|row| {
                        if row.game_versions.is_empty() {
                            row.version_number.clone()
                        } else {
                            format!(
                                "{} · {}",
                                row.version_number,
                                truncate_width(&row.game_versions.join(","), 20)
                            )
                        }
                    })
                    .collect();
                let _ = tx.send(Msg::DialogVersions(list));
            }
        });
    }

    fn rebuild_dialog_worlds(&mut self) {
        let Some(dialog) = self.dialog.as_ref() else {
            return;
        };
        if !matches!(
            dialog.action,
            Action::Content {
                cat: Cat::Datapack,
                ..
            }
        ) {
            return;
        }
        let instance_name = dialog.fields[0].value();
        let mut worlds = vec!["最新存档".to_string()];
        worlds.extend(self.world_names_for(&instance_name));
        if let Some(dialog) = self.dialog.as_mut() {
            if let Some(field) = dialog.fields.get_mut(2) {
                field.options = worlds;
                field.index = 0;
            }
        }
    }

    fn confirm_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let values: Vec<String> = dialog.fields.iter().map(Field::value).collect();
        let version_of = |text: &str| -> Option<String> {
            if text.is_empty() || text == "最新" || text == "最新存档" {
                None
            } else {
                Some(text.split(" · ").next().unwrap_or(text).to_string())
            }
        };

        match dialog.action {
            Action::Content {
                cat,
                title,
                project,
                kind,
            } => {
                let Some(instance) = self
                    .instances
                    .iter()
                    .find(|instance| instance.name == values[0])
                    .cloned()
                else {
                    self.log("找不到那个实例，可能刚被删掉了");
                    return;
                };
                let version_hint = values.get(1).and_then(|value| version_of(value));
                let world = values.get(2).and_then(|value| version_of(value));
                self.install_content(cat, title, project, kind, instance, version_hint, world);
            }
            Action::Modpack { title, project } => {
                let name = values[0].trim().to_string();
                let version = values.get(1).and_then(|value| version_of(value));
                self.install_modpack(title, project, name, version);
            }
            Action::Version { row } => {
                let loader = match values[0].as_str() {
                    "Fabric" => Some(LoaderKind::Fabric),
                    "Quilt" => Some(LoaderKind::Quilt),
                    _ => None,
                };
                let name = values.get(1).cloned().unwrap_or_default();
                self.install_version(row, loader, name);
            }
            Action::World { source } => {
                let instance_name = values[0].clone();
                let name = values.get(1).cloned().unwrap_or_default();
                self.import_world(source, Some(instance_name), name);
            }
        }
    }

    fn install_modpack(
        &mut self,
        title: String,
        project: String,
        name: String,
        version: Option<String>,
    ) {
        self.log(format!("安装整合包「{title}」，会新建一个实例…"));
        self.busy = true;

        let dirs = self.dirs.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let name = Some(name).filter(|name| !name.trim().is_empty());
        tokio::spawn(async move {
            let store = InstanceStore::new(dirs.clone());
            let log_tx = tx.clone();
            match modpack::install(
                &http,
                &dirs,
                &store,
                &project,
                version.as_deref(),
                name.as_deref(),
                move |line| {
                    let _ = log_tx.send(Msg::Log(line));
                },
            )
            .await
            {
                Ok(outcome) => {
                    let _ = tx.send(Msg::Log(format!(
                        "整合包「{}」已就绪：{} 个文件 + {} 个覆盖文件",
                        outcome.instance.name, outcome.files, outcome.overrides
                    )));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
            let _ = tx.send(Msg::Instances);
            let _ = tx.send(Msg::Idle);
        });
    }

    fn install_version(&mut self, row: VersionSummary, loader: Option<LoaderKind>, name: String) {
        let name = if name.trim().is_empty() {
            row.id.clone()
        } else {
            name.trim().to_string()
        };
        let spec = loader.map(|kind| LoaderSpec::new(kind, "latest"));
        let instance = match self
            .store
            .create(&name, &row.id, spec, true, MemoryConfig::default())
        {
            Ok(instance) => instance,
            Err(err) => {
                self.log(format!("错误：{err}"));
                return;
            }
        };
        self.reload();
        self.log(format!("开始下载 {}（新实例「{}」）", row.id, instance.name));
        self.busy = true;

        let dirs = self.dirs.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let request = LaunchRequest {
                instance,
                auth: AuthSession::offline("Player"),
                java: None,
                memory: None,
                game_args: Vec::new(),
                jvm_args: Vec::new(),
                dry_run: false,
            };
            let log_tx = tx.clone();
            match launch::prepare(&dirs, &http, request, move |line| {
                let _ = log_tx.send(Msg::Log(line));
            })
            .await
            {
                Ok(plan) => {
                    let _ = tx.send(Msg::Log(format!(
                        "{} 下载完成 · {} 个依赖 · {} 个资源",
                        plan.version_id, plan.classpath_entries, plan.asset_objects
                    )));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
            let _ = tx.send(Msg::Instances);
            let _ = tx.send(Msg::Idle);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn install_content(
        &mut self,
        cat: Cat,
        title: String,
        project: String,
        kind: ContentKind,
        instance: Instance,
        version_hint: Option<String>,
        world: Option<String>,
    ) {
        if cat.needs_world()
            && world.is_none()
            && saves::newest(&self.store.game_dir(&instance)).is_none()
        {
            self.log("这个实例还没有存档：先进游戏建一个世界，或安装时选一个世界");
            return;
        }
        self.log(format!(
            "安装 {title} 到「{}」的 {}{}…",
            instance.name,
            kind.label(),
            version_hint
                .as_deref()
                .map(|version| format!(" {version}"))
                .unwrap_or_default()
        ));
        self.busy = true;

        let dirs = self.dirs.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let log_tx = tx.clone();
            match modrinth::install(
                &http,
                &dirs,
                &instance,
                InstallRequest {
                    kind,
                    project: &project,
                    version_hint: version_hint.as_deref(),
                    world: world.as_deref(),
                },
                move |line| {
                    let _ = log_tx.send(Msg::Log(line));
                },
            )
            .await
            {
                Ok(files) => {
                    let _ = tx.send(Msg::Log(format!(
                        "{} 安装完成（{} 个文件）",
                        title,
                        files.len()
                    )));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
            let _ = tx.send(Msg::Idle);
        });
    }

    fn export_save(&mut self) {
        let Some(instance) = self.target() else {
            self.log("先在「启动」页选中一个实例");
            return;
        };
        let Some(save) = self.saves.get(self.dselected).cloned() else {
            return;
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let dest = self
            .dirs
            .root
            .join("backups")
            .join(&instance.id)
            .join(format!("{}-{stamp}.zip", save.name));
        let game_dir = self.store.game_dir(&instance);
        let name = save.name.clone();
        let tx = self.tx.clone();
        self.log(format!("正在备份「{name}」…（大世界需要一点时间）"));
        tokio::spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || saves::export(&game_dir, &name, &dest)).await;
            match result {
                Ok(Ok(path)) => {
                    let _ = tx.send(Msg::Log(format!("已备份到 {}", path.display())));
                }
                Ok(Err(err)) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
        });
    }

    fn import_world(&mut self, source: String, instance_name: Option<String>, name: String) {
        let instance = instance_name
            .as_deref()
            .and_then(|name| self.instances.iter().find(|item| item.name == name).cloned())
            .or_else(|| self.target());
        let Some(instance) = instance else {
            self.log("先在「启动」页选中一个实例");
            return;
        };
        if source.trim().is_empty() {
            return;
        }
        let name = Some(name).filter(|name| !name.trim().is_empty());
        self.log(format!("下载世界：{source}"));
        self.busy = true;
        let dirs = self.dirs.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let game_dir = dirs.game_dir(&instance.id, instance.isolated);
            match saves::download(&http, &game_dir, &source, name.as_deref()).await {
                Ok(entry) => {
                    let _ = tx.send(Msg::Log(format!(
                        "世界「{}」已导入（{}）",
                        entry.name,
                        human_bytes(entry.bytes)
                    )));
                    let _ = tx.send(Msg::WorldImported(entry.name));
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
            let _ = tx.send(Msg::Idle);
        });
    }

    fn launch_selected(&mut self) {
        let Some(instance) = self.target() else {
            return;
        };
        if self.running {
            self.log("游戏已经在运行了");
            return;
        }
        if self.launching {
            self.log("正在启动中，请稍候…");
            return;
        }
        self.launching = true;
        self.busy = true;
        self.log(format!("正在启动「{}」…", instance.name));

        let dirs = self.dirs.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let player = instance
            .player
            .clone()
            .or_else(|| self.config.player.clone())
            .unwrap_or_else(|| "Player".to_string());
        let java = instance
            .java_override
            .clone()
            .or_else(|| self.config.java.clone());
        let memory = if instance.auto_memory {
            Some(self.config.effective_memory())
        } else {
            None
        };

        tokio::spawn(async move {
            let auth = auth::current(&dirs, &http)
                .await
                .unwrap_or_else(|| AuthSession::offline(&player));
            let request = LaunchRequest {
                instance,
                auth,
                java,
                memory,
                game_args: Vec::new(),
                jvm_args: Vec::new(),
                dry_run: false,
            };
            let log_tx = tx.clone();
            let plan = match launch::prepare(&dirs, &http, request, move |line| {
                let _ = log_tx.send(Msg::Log(line));
            })
            .await
            {
                Ok(plan) => plan,
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                    let _ = tx.send(Msg::Idle);
                    return;
                }
            };

            let _ = tx.send(Msg::Log(format!(
                "已就绪 · {} · Java {} · {} 个依赖",
                plan.version_id, plan.java.major, plan.classpath_entries
            )));

            match launch::spawn(&plan) {
                Ok(mut child) => {
                    let _ = tx.send(Msg::Started(child.id().unwrap_or(0)));
                    let _ = tx.send(Msg::Log(format!(
                        "游戏进程已启动（PID {}）",
                        child.id().unwrap_or(0)
                    )));
                    if let Some(out) = child.stdout.take() {
                        let tx = tx.clone();
                        tokio::spawn(async move { pipe(out, tx).await });
                    }
                    if let Some(err) = child.stderr.take() {
                        let tx = tx.clone();
                        tokio::spawn(async move { pipe(err, tx).await });
                    }
                    match child.wait().await {
                        Ok(status) => {
                            let code = status
                                .code()
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "未知".to_string());
                            let _ = tx.send(Msg::Log(format!("游戏已退出（退出码 {code}）")));
                        }
                        Err(err) => {
                            let _ = tx.send(Msg::Log(format!("错误：等待进程失败 {err}")));
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.send(Msg::Log(format!("错误：{err}")));
                }
            }
            let _ = tx.send(Msg::Exited);
        });
    }

    /// 关掉正在运行的游戏（Windows 用 taskkill 连子进程一起收）。
    fn stop_game(&mut self) {
        let Some(pid) = self.game_pid else {
            self.log("现在没有在运行的游戏");
            return;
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
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        match result {
            Ok(status) if status.success() => {
                self.log(format!("已结束游戏进程 {pid}"));
                self.running = false;
                self.game_pid = None;
            }
            Ok(_) => self.log(format!("结束进程 {pid} 失败（可能已经退出）")),
            Err(err) => self.log(format!("错误：{err}")),
        }
    }

    // ---------------------------------------------------------- 设置项

    fn setting_value(&self, setting: Setting) -> String {
        let memory = self.config.effective_memory();
        match setting {
            Setting::MemoryAuto => {
                let ram = config::total_ram_mb()
                    .map(|mb| format!("{:.1} GB", mb as f64 / 1024.0))
                    .unwrap_or_else(|| "未知".to_string());
                if self.config.memory_auto {
                    format!("自动 · 物理内存 {ram} → {} 上限", memory.max)
                } else {
                    "手动".to_string()
                }
            }
            Setting::MemoryMax => memory.max,
            Setting::MemoryMin => memory.min,
            Setting::Player => self
                .config
                .player
                .clone()
                .unwrap_or_else(|| "Player".to_string()),
            Setting::Translate => {
                if self.config.translate == TranslateMode::Local {
                    format!("{} · {}", self.config.translate.label(), self.config.translate_model())
                } else {
                    self.config.translate.label().to_string()
                }
            }
            Setting::Source => self.config.source.label().to_string(),
            Setting::Animation => {
                if self.config.animation {
                    "开".to_string()
                } else {
                    "关".to_string()
                }
            }
            Setting::Java => self
                .config
                .java
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "自动".to_string()),
        }
    }

    /// 用 Enter / ←→ 调值，改完立刻写盘。
    fn adjust_setting(&mut self, delta: isize) {
        let setting = SETTINGS[self.setting];
        match setting {
            Setting::MemoryAuto => self.config.memory_auto = !self.config.memory_auto,
            Setting::Translate => {
                self.config.translate = match (self.config.translate, delta >= 0) {
                    (TranslateMode::Off, true) => TranslateMode::Online,
                    (TranslateMode::Online, true) => TranslateMode::Local,
                    (TranslateMode::Local, true) => TranslateMode::Off,
                    (TranslateMode::Off, false) => TranslateMode::Local,
                    (TranslateMode::Online, false) => TranslateMode::Off,
                    (TranslateMode::Local, false) => TranslateMode::Online,
                };
            }
            Setting::Animation => self.config.animation = !self.config.animation,
            Setting::Source => {
                use mcx_core::mirrors::SourceMode;
                self.config.source = match (self.config.source, delta >= 0) {
                    (SourceMode::Auto, true) => SourceMode::Official,
                    (SourceMode::Official, true) => SourceMode::Mirror,
                    (SourceMode::Mirror, true) => SourceMode::Auto,
                    (SourceMode::Auto, false) => SourceMode::Mirror,
                    (SourceMode::Official, false) => SourceMode::Auto,
                    (SourceMode::Mirror, false) => SourceMode::Official,
                };
                mcx_core::mirrors::set_mode(self.config.source);
            }
            Setting::MemoryMax => {
                const OPTIONS: [u32; 7] = [2048, 4096, 6144, 8192, 12288, 16384, 24576];
                let current = config::parse_memory_mb(&self.config.effective_memory().max)
                    .unwrap_or(4096);
                let index = OPTIONS
                    .iter()
                    .position(|value| *value >= current)
                    .unwrap_or(OPTIONS.len() - 1);
                let next = if delta >= 0 {
                    (index + 1).min(OPTIONS.len() - 1)
                } else {
                    index.saturating_sub(1)
                };
                self.config.memory_max_mb = Some(OPTIONS[next]);
                self.config.memory_auto = false;
                if let Some(min) = self.config.memory_min_mb {
                    if min > OPTIONS[next] {
                        self.config.memory_min_mb = Some(OPTIONS[next] / 2);
                    }
                }
            }
            Setting::MemoryMin => {
                const OPTIONS: [u32; 6] = [512, 1024, 2048, 4096, 6144, 8192];
                let max = config::parse_memory_mb(&self.config.effective_memory().max)
                    .unwrap_or(4096);
                let current = self
                    .config
                    .memory_min_mb
                    .unwrap_or_else(|| (max / 4).max(512));
                let index = OPTIONS
                    .iter()
                    .position(|value| *value >= current)
                    .unwrap_or(0);
                let next = if delta >= 0 {
                    (index + 1).min(OPTIONS.len() - 1)
                } else {
                    index.saturating_sub(1)
                };
                self.config.memory_min_mb = Some(OPTIONS[next].min(max));
                self.config.memory_auto = false;
            }
            // 玩家名 / Java 路径 / 内存是敲字改的，交给 Enter 打开输入框。
            Setting::Player | Setting::Java => return,
        }
        self.save_config();
    }

    fn save_config(&mut self) {
        match self.config.save(&self.dirs.root) {
            Ok(()) => self.log(format!("已保存设置（{}）", self.config.summary())),
            Err(err) => self.log(format!("保存设置失败：{err}")),
        }
        translate::configure(self.config.translate_endpoint(), self.config.translate_model());
        if self.config.translate == TranslateMode::Off {
            self.translations.clear();
        } else {
            self.request_translations();
        }
    }

    /// Enter / 单击设置项：能敲字的开输入框，开关类直接翻转。
    fn begin_edit_setting(&mut self) {
        match SETTINGS[self.setting] {
            Setting::MemoryMax => {
                self.input = Some((
                    InputKind::MemoryMax,
                    self.config.effective_memory().max,
                ));
            }
            Setting::MemoryMin => {
                self.input = Some((
                    InputKind::MemoryMin,
                    self.config.effective_memory().min,
                ));
            }
            Setting::Player => {
                self.input = Some((
                    InputKind::Player,
                    self.config.player.clone().unwrap_or_default(),
                ));
            }
            Setting::Java => {
                self.input = Some((
                    InputKind::Java,
                    self.config
                        .java
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default(),
                ));
            }
            _ => {
                self.adjust_setting(1);
                self.pulse = 1.0;
            }
        }
    }

    fn commit_input(&mut self) {
        let Some((kind, buffer)) = self.input.take() else {
            return;
        };
        let value = buffer.trim().to_string();
        match kind {
            InputKind::Search => {
                self.query = value;
                self.search();
            }
            InputKind::WorldUrl => {
                if value.is_empty() {
                    self.log("没有填写链接");
                } else {
                    self.open_world_dialog(value);
                }
            }
            InputKind::Player => {
                self.config.player = if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    Some(value)
                };
                self.save_config();
            }
            InputKind::Java => {
                self.config.java = if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    Some(value.into())
                };
                self.save_config();
            }
            InputKind::MemoryMax | InputKind::MemoryMin => match config::parse_memory_mb(&value) {
                Ok(mb) => {
                    let mb = mb.clamp(512, 65_536);
                    if kind == InputKind::MemoryMax {
                        self.config.memory_max_mb = Some(mb);
                        if self
                            .config
                            .memory_min_mb
                            .map(|min| min > mb)
                            .unwrap_or(false)
                        {
                            self.config.memory_min_mb = Some(mb / 2);
                        }
                    } else {
                        self.config.memory_min_mb = Some(mb);
                        let max = config::parse_memory_mb(&self.config.effective_memory().max)
                            .unwrap_or(4096);
                        if mb > max {
                            self.config.memory_max_mb = Some(mb);
                        }
                    }
                    self.config.memory_auto = false;
                    self.save_config();
                }
                Err(err) => self.log(format!("内存格式不对：{err}")),
            },
        }
    }
}

// ------------------------------------------------------------------ 事件循环

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    dirs: DataDirs,
    store: InstanceStore,
    http: reqwest::Client,
) -> color_eyre::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let config = Config::load(&dirs.root);
    mcx_core::mirrors::set_mode(config.source);
    let account = auth::saved(&dirs);
    let mut app = App {
        dirs,
        store,
        http,
        tx,
        config,
        logs: vec!["就绪 · ↑↓ 选实例 · Enter 启动 · ←→ 切换分页".to_string()],
        log_filter: 0,
        account: account.clone(),
        busy: false,
        running: false,
        launching: false,
        game_pid: None,
        started: Instant::now(),
        instances: Vec::new(),
        selected: 0,
        tab: Tab::Launch,
        cat: Cat::Version,
        query: String::new(),
        input: None,
        dialog: None,
        hits: Vec::new(),
        versions: Vec::new(),
        saves: Vec::new(),
        dselected: 0,
        translations: HashMap::new(),
        translating: false,
        translation_batches: 0,
        setting: 0,
        off_launch: 0.0,
        off_dl: 0.0,
        launch_target: 0.0,
        dl_target: 0.0,
        pulse: 0.0,
        slide: 4.0,
        quit: false,
        hits_map: Vec::new(),
        detail_counts: (0, 0),
        counts_for: None,
    };
    app.reload();
    if let Some(account) = &app.account {
        let kind = if account.is_offline() { "离线" } else { "微软正版" };
        app.log(format!("已登录：{}（{kind}）", account.name));
    }

    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Log(line) => app.logs.push(line),
                Msg::Idle => {
                    app.busy = false;
                    app.counts_for = None;
                    app.refresh_counts();
                }
                Msg::Counts(id, mods, worlds) => {
                    let selected_id = app.instances.get(app.selected).map(|i| i.id.clone());
                    if selected_id.as_deref() == Some(id.as_str()) {
                        app.detail_counts = (mods, worlds);
                    }
                }
                Msg::Saves(rows) => {
                    app.dselected = 0;
                    app.off_dl = 0.0;
                    app.saves = rows;
                }
                Msg::Hits(hits) => {
                    app.dselected = 0;
                    app.off_dl = 0.0;
                    app.hits = hits;
                    app.request_translations();
                }
                Msg::Versions(rows) => {
                    app.dselected = 0;
                    app.off_dl = 0.0;
                    app.versions = rows;
                }
                Msg::Instances => {
                    app.reload();
                }
                Msg::DialogVersions(rows) => {
                    if let Some(dialog) = app.dialog.as_mut() {
                        let slot = match &dialog.action {
                            Action::Content { .. } | Action::Modpack { .. } => Some(1),
                            _ => None,
                        };
                        if let Some(slot) = slot {
                            if let Some(field) = dialog.fields.get_mut(slot) {
                                let mut options = vec!["最新".to_string()];
                                options.extend(rows);
                                field.options = options;
                                field.index = 0;
                            }
                        }
                    }
                }
                Msg::Translated(pairs) => {
                    app.translation_batches = app.translation_batches.saturating_sub(1);
                    if app.translation_batches == 0 {
                        app.translating = false;
                    }
                    for (id, zh) in pairs {
                        app.translations.insert(id, zh);
                    }
                }
                Msg::WorldImported(name) => {
                    if app.cat == Cat::Saves {
                        app.search();
                    }
                    app.log(format!("可以在游戏里看到世界「{name}」了"));
                }
                Msg::Started(pid) => {
                    app.game_pid = Some(pid);
                    app.launching = false;
                    app.running = true;
                }
                Msg::Exited => {
                    app.busy = false;
                    app.running = false;
                    app.launching = false;
                    app.game_pid = None;
                    app.counts_for = None;
                    app.refresh_counts();
                }
            }
        }
        if app.logs.len() > 400 {
            let drop = app.logs.len() - 400;
            app.logs.drain(..drop);
        }
        let mut map = Vec::new();
        terminal.draw(|frame| {
            map = draw(frame, &mut app);
        })?;
        app.hits_map = map;

        step_animation(&mut app);
        if app.quit {
            break;
        }

        let timeout = if app.needs_animation() || app.busy {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(250)
        };
        if !event::poll(timeout)? {
            continue;
        }

        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.code == KeyCode::Char('c')
                {
                    break;
                }
                handle_key(&mut app, key.code);
            }
            Event::Mouse(mouse) => handle_mouse(&mut app, mouse),
            _ => {}
        }
    }
    Ok(())
}

/// 每帧把缓动值往目标推一点。
fn step_animation(app: &mut App) {
    if !app.config.animation {
        app.off_launch = app.launch_target;
        app.off_dl = app.dl_target;
        app.pulse = 0.0;
        app.slide = 0.0;
        return;
    }
    let ease = |value: &mut f32, target: f32, speed: f32| {
        if (*value - target).abs() < 0.4 {
            *value = target;
        } else {
            *value += (target - *value) * speed;
        }
    };
    let launch_target = app.launch_target;
    let dl_target = app.dl_target;
    ease(&mut app.off_launch, launch_target, 0.42);
    ease(&mut app.off_dl, dl_target, 0.42);
    if app.pulse > 0.0 {
        app.pulse = (app.pulse - 0.18).max(0.0);
    }
    if app.slide > 0.0 {
        app.slide = (app.slide * 0.55).max(0.0);
        if app.slide < 0.3 {
            app.slide = 0.0;
        }
    }
}

impl App {
    /// 还有没有正在进行的缓动（决定刷新频率）。
    fn needs_animation(&self) -> bool {
        (self.off_launch - self.launch_target).abs() > 0.4
            || (self.off_dl - self.dl_target).abs() > 0.4
            || self.pulse > 0.0
            || self.slide > 0.3
    }
}

/// 让选中项待在可视区里，返回新的滚动偏移（逐帧插值靠近）。
fn scroll_target(selected: usize, visible: usize, current: f32) -> f32 {
    if visible == 0 {
        return 0.0;
    }
    let selected = selected as f32;
    let current = current.round();
    if selected < current {
        selected
    } else if selected >= current + visible as f32 {
        selected - visible as f32 + 1.0
    } else {
        current
    }
}

fn handle_key(app: &mut App, code: KeyCode) {
    // 询问框独占键盘：先把决定算出来，再统一执行，避免借用冲突。
    if app.dialog.is_some() {
        let mut confirm = false;
        let mut close = false;
        let mut rebuild_worlds = false;
        {
            let dialog = app.dialog.as_mut().expect("已经判断过有对话框");
            match code {
                KeyCode::Esc => close = true,
                KeyCode::Up | KeyCode::BackTab => {
                    dialog.focus = dialog.focus.saturating_sub(1);
                    dialog.editing = false;
                }
                KeyCode::Down | KeyCode::Tab => {
                    dialog.focus = (dialog.focus + 1).min(dialog.fields.len() - 1);
                    dialog.editing = false;
                }
                KeyCode::Left | KeyCode::Right => {
                    if !dialog.editing {
                        let delta = if code == KeyCode::Left { -1 } else { 1 };
                        let field = &mut dialog.fields[dialog.focus];
                        field.cycle(delta);
                        if dialog.focus == 0 {
                            rebuild_worlds = true;
                        }
                    }
                }
                KeyCode::Backspace => {
                    if dialog.editing {
                        if let Some(field) = dialog.fields.get_mut(dialog.focus) {
                            field.options[0].pop();
                        }
                    }
                }
                KeyCode::Char(ch) => {
                    if dialog.editing {
                        if let Some(field) = dialog.fields.get_mut(dialog.focus) {
                            field.options[0].push(ch);
                        }
                    }
                }
                KeyCode::Enter => {
                    let field = &mut dialog.fields[dialog.focus];
                    if field.text && !dialog.editing {
                        dialog.editing = true;
                    } else if dialog.editing {
                        dialog.editing = false;
                    } else {
                        confirm = true;
                    }
                }
                _ => {}
            }
        }
        if close {
            app.dialog = None;
        } else if confirm {
            app.confirm_dialog();
        } else if rebuild_worlds {
            app.rebuild_dialog_worlds();
        }
        return;
    }

    // 输入框优先吃掉按键（先把状态取出来，避免同时可变借用）。
    if app.input.is_some() {
        match code {
            KeyCode::Esc => app.input = None,
            KeyCode::Enter => app.commit_input(),
            KeyCode::Backspace => {
                if let Some((_, buffer)) = app.input.as_mut() {
                    buffer.pop();
                }
            }
            KeyCode::Delete => {
                if let Some((_, buffer)) = app.input.as_mut() {
                    buffer.clear();
                }
            }
            KeyCode::Char(ch) => {
                if let Some((_, buffer)) = app.input.as_mut() {
                    buffer.push(ch);
                }
            }
            _ => {}
        }
        return;
    }

    match code {
        KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => app.quit = true,
        KeyCode::Char('s') | KeyCode::Char('S') if app.tab == Tab::Launch => app.stop_game(),
        KeyCode::Tab => app.open_tab(next_tab(app.tab, 1)),
        KeyCode::BackTab => app.open_tab(next_tab(app.tab, -1)),
        KeyCode::Right if app.tab != Tab::Settings => app.open_tab(next_tab(app.tab, 1)),
        KeyCode::Left if app.tab != Tab::Settings => app.open_tab(next_tab(app.tab, -1)),
        KeyCode::Right if app.tab == Tab::Settings => {
            app.adjust_setting(1);
            app.pulse = 1.0;
        }
        KeyCode::Left if app.tab == Tab::Settings => {
            app.adjust_setting(-1);
            app.pulse = 1.0;
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            app.reload_config();
            app.reload();
            app.log("已刷新");
            if app.tab == Tab::Download {
                app.search();
            }
            if app.tab == Tab::Settings {
                app.log(format!("设置：{}", app.config.summary()));
            }
        }
        KeyCode::Char('t') | KeyCode::Char('T') if app.tab == Tab::Download => {
            app.config.translate = match app.config.translate {
                TranslateMode::Off => TranslateMode::Online,
                TranslateMode::Online => TranslateMode::Local,
                TranslateMode::Local => TranslateMode::Off,
            };
            app.save_config();
            app.log(format!(
                "结果翻译：{}{}",
                app.config.translate.label(),
                if app.config.translate == TranslateMode::Local {
                    format!("（{}）", app.config.translate_model())
                } else {
                    String::new()
                }
            ));
        }
        KeyCode::Char('f') | KeyCode::Char('F') if app.tab == Tab::Launch => {
            app.log_filter = (app.log_filter + 1) % 3;
            app.log(match app.log_filter {
                1 => "日志过滤：只看问题",
                2 => "日志过滤：只看错误",
                _ => "日志过滤：显示全部",
            });
        }
        KeyCode::Char('/') if app.tab == Tab::Download => {
            app.input = Some((InputKind::Search, app.query.clone()));
        }
        KeyCode::Char('i') | KeyCode::Char('I') if app.tab == Tab::Download => {
            if app.cat == Cat::Saves {
                app.input = Some((InputKind::WorldUrl, String::new()));
            }
        }
        KeyCode::Char(ch @ '1'..='7') if app.tab == Tab::Download => {
            let index = (ch as u8 - b'1') as usize;
            if let Some(cat) = CATS.get(index) {
                app.set_cat(*cat);
            }
        }
        KeyCode::Up | KeyCode::Char('k') => match app.tab {
            Tab::Launch => app.move_instance(-1),
            Tab::Download => app.move_result(-1),
            Tab::Settings => {
                app.setting = app.setting.saturating_sub(1);
                app.pulse = 1.0;
            }
        },
        KeyCode::Down | KeyCode::Char('j') => match app.tab {
            Tab::Launch => app.move_instance(1),
            Tab::Download => app.move_result(1),
            Tab::Settings => {
                app.setting = (app.setting + 1).min(SETTINGS.len() - 1);
                app.pulse = 1.0;
            }
        },
        KeyCode::Char('h') | KeyCode::Char('-') if app.tab == Tab::Settings => {
            app.adjust_setting(-1);
            app.pulse = 1.0;
        }
        KeyCode::Char('l') | KeyCode::Char('+') | KeyCode::Char('=') if app.tab == Tab::Settings => {
            app.adjust_setting(1);
            app.pulse = 1.0;
        }
        KeyCode::Char(' ') if app.tab == Tab::Settings => {
            app.adjust_setting(1);
            app.pulse = 1.0;
        }
        KeyCode::Enter => match app.tab {
            Tab::Launch => app.launch_selected(),
            Tab::Download => app.install_selected(),
            Tab::Settings => app.begin_edit_setting(),
        },
        _ => {}
    }
}

fn handle_mouse(app: &mut App, mouse: crossterm::event::MouseEvent) {
    if app.dialog.is_some() {
        return; // 询问框只吃键盘
    }
    let position = Position::new(mouse.column, mouse.row);
    match mouse.kind {
        MouseEventKind::ScrollUp => match app.tab {
            Tab::Launch => app.move_instance(-1),
            Tab::Download => app.move_result(-1),
            Tab::Settings => app.setting = app.setting.saturating_sub(1),
        },
        MouseEventKind::ScrollDown => match app.tab {
            Tab::Launch => app.move_instance(1),
            Tab::Download => app.move_result(1),
            Tab::Settings => app.setting = (app.setting + 1).min(SETTINGS.len() - 1),
        },
        MouseEventKind::Down(MouseButton::Left) => {
            let Some((_, act)) = app
                .hits_map
                .iter()
                .rev()
                .find(|(rect, _)| rect.contains(position))
                .copied()
            else {
                return;
            };
            match act {
                Act::Tab(tab) => app.open_tab(tab),
                Act::Cat(cat) => app.set_cat(cat),
                Act::Instance(index) => {
                    if app.selected == index {
                        app.launch_selected();
                    } else {
                        app.selected = index;
                        app.pulse = 1.0;
                        app.refresh_counts();
                    }
                }
                Act::Result(index) => {
                    if app.dselected == index {
                        app.install_selected();
                    } else {
                        app.dselected = index;
                        app.pulse = 1.0;
                    }
                }
                Act::Setting(index) => {
                    app.setting = index;
                    app.begin_edit_setting();
                }
                Act::LaunchButton => app.launch_selected(),
                Act::PlayerName => {
                    app.input = Some((
                        InputKind::Player,
                        app.config.player.clone().unwrap_or_default(),
                    ));
                }
            }
        }
        _ => {}
    }
}

fn next_tab(tab: Tab, delta: isize) -> Tab {
    let index = TABS.iter().position(|(t, _)| *t == tab).unwrap_or(0) as isize;
    let len = TABS.len() as isize;
    let next = (index + delta).rem_euclid(len);
    TABS[next as usize].0
}

async fn pipe<R>(reader: R, tx: mpsc::UnboundedSender<Msg>)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;
    use tokio::io::BufReader;
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.contains("/DEBUG]") {
            continue;
        }
        if tx.send(Msg::Log(strip_log_prefix(&line))).is_err() {
            break;
        }
    }
}

/// `[21:44:15] [Render thread/INFO]: xxx` -> `xxx`
fn strip_log_prefix(line: &str) -> String {
    if let Some(idx) = line.find("]: ") {
        return line[idx + 3..].to_string();
    }
    line.to_string()
}

// ------------------------------------------------------------------ 绘制

fn draw(frame: &mut Frame, app: &mut App) -> Vec<(Rect, Act)> {
    let full = frame.area();
    let mut rects = Vec::new();

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(full);

    header(frame, app, outer[0], &mut rects);

    // 切页时内容从右侧滑入：动画期间把内容区右移一点。
    let slide = app.slide.round() as u16;
    let mut body = outer[1];
    if slide > 0 && body.width > slide + 4 {
        body.x += slide;
        body.width -= slide;
    }

    match app.tab {
        Tab::Launch => launch_tab(frame, app, body, &mut rects),
        Tab::Download => download_tab(frame, app, body, &mut rects),
        Tab::Settings => settings_tab(frame, app, body, &mut rects),
    }

    hints(frame, app, outer[2]);
    if app.dialog.is_some() {
        dialog_overlay(frame, app);
    }
    if app.tab == Tab::Settings && app.input.is_some() {
        setting_input_overlay(frame, app);
    }
    rects
}

fn panel(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BAR))
        .padding(Padding::horizontal(1))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
}

fn header(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BAR));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let row = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(30), Constraint::Length(34)])
        .split(inner);

    let mut spans = vec![
        Span::styled(
            " mcx ",
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  Minecraft", Style::default().fg(DIM)),
        Span::raw("   "),
    ];
    // 热区跟着实际渲染的前缀宽度走，别用猜的偏移。
    let prefix: u16 = spans
        .iter()
        .map(|span| display_width(span.content.as_ref()) as u16)
        .sum();
    let mut x = row[0].x + prefix;
    for (tab, label) in TABS {
        let width = display_width(label) as u16 + 3;
        let rect = Rect::new(x, row[0].y, width, 1);
        rects.push((rect, Act::Tab(tab)));
        x = x.saturating_add(width + 1);
        if tab == app.tab {
            spans.push(Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT_SOFT)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {label} "),
                Style::default().fg(DIM),
            ));
        }
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), row[0]);

    let status = if app.running {
        let glyph = SPINNER[(app.started.elapsed().as_millis() / 100) as usize % SPINNER.len()];
        Line::from(vec![
            Span::styled(format!("{glyph} 运行中"), Style::default().fg(OK)),
            Span::styled(
                format!("  {} 个实例  ", app.instances.len()),
                Style::default().fg(DIM),
            ),
        ])
    } else if app.busy {
        let glyph = SPINNER[(app.started.elapsed().as_millis() / 100) as usize % SPINNER.len()];
        Line::from(vec![
            Span::styled(format!("{glyph} 处理中"), Style::default().fg(WARN)),
            Span::styled(
                format!("  {} 个实例  ", app.instances.len()),
                Style::default().fg(DIM),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("● 就绪", Style::default().fg(OK)),
            Span::styled(
                format!("  {} 个实例  ", app.instances.len()),
                Style::default().fg(DIM),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(status).alignment(Alignment::Right), row[1]);
}

// ---------------------------------------------------------------- 启动页

fn launch_tab(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(area);

    instance_panel(frame, app, body[0], rects);

    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(9)])
        .split(body[1]);
    log_panel(frame, app, right[0]);
    detail_panel(frame, app, right[1], rects);
}

fn instance_panel(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let block = panel(&format!("实例 / 版本 · {}", app.instances.len()));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.instances.is_empty() {
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled("  还没有实例", Style::default().fg(TEXT))),
            Line::from(""),
            Line::from(Span::styled(
                "  去「下载」页：1 游戏版本 / 2 整合包",
                Style::default().fg(DIM),
            )),
            Line::from(Span::styled(
                "  ↑↓ 选择 · ←→ 换页 · Enter 开始",
                Style::default().fg(ACCENT),
            )),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let row_height = 2u16;
    let visible = (inner.height / row_height).max(1) as usize;
    app.launch_target = scroll_target(app.selected, visible, app.off_launch);
    let offset = app.off_launch.round() as u16;

    let mut items = Vec::with_capacity(app.instances.len());
    for (index, instance) in app.instances.iter().enumerate() {
        let selected = index == app.selected;
        let bar = if selected { "▌" } else { " " };
        let bar_style = if selected {
            Style::default().fg(ACCENT)
        } else {
            Style::default().fg(BAR)
        };
        let name_style = if selected {
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        let (loader_label, loader_color) = match instance.loader_kind() {
            LoaderKind::Vanilla => ("原版".to_string(), DIM),
            LoaderKind::Fabric => ("Fabric".to_string(), OK),
            LoaderKind::Quilt => ("Quilt".to_string(), ACCENT_SOFT),
            LoaderKind::Forge => ("Forge".to_string(), WARN),
            LoaderKind::NeoForge => ("NeoForge".to_string(), WARN),
        };
        let running = app.running && selected;
        items.push(ListItem::new(vec![
            Line::from(vec![
                Span::styled(format!(" {bar} "), bar_style),
                Span::styled(instance.name.clone(), name_style),
                if running {
                    Span::styled("  ▶ 运行中", Style::default().fg(OK))
                } else {
                    Span::raw("")
                },
            ]),
            Line::from(vec![
                Span::styled("   ", Style::default()),
                Span::styled(
                    format!("{} · {loader_label}", instance.mc_version),
                    Style::default().fg(loader_color),
                ),
                Span::styled(
                    format!(
                        "  ·  {} · {}",
                        if instance.isolated { "独立" } else { "共享" },
                        if instance.auto_memory {
                            app.config.effective_memory().max
                        } else {
                            instance.memory.max.clone()
                        }
                    ),
                    Style::default().fg(DIM),
                ),
            ]),
        ]));
    }

    let list = List::new(items).highlight_style(
        Style::default()
            .bg(hl_bg(app.pulse))
            .add_modifier(Modifier::BOLD),
    );
    let mut state = ListState::default()
        .with_offset(offset.min(app.instances.len().saturating_sub(1) as u16) as usize);
    state.select(Some(app.selected.min(app.instances.len() - 1)));
    frame.render_stateful_widget(list, inner, &mut state);

    // 点击区域以 List 实际采用的 offset 为准（它可能为了选中项自动滚动）。
    let first = state.offset();
    let rows = (inner.height / row_height) as usize;
    for row in 0..rows {
        let index = first + row;
        if index >= app.instances.len() {
            break;
        }
        let y = inner.y + row as u16 * row_height;
        if y + row_height > inner.y + inner.height {
            break;
        }
        rects.push((
            Rect::new(inner.x, y, inner.width, row_height),
            Act::Instance(index),
        ));
    }
    let _ = visible;
}

fn log_panel(frame: &mut Frame, app: &mut App, area: Rect) {
    let filter = match app.log_filter {
        1 => " · 仅问题",
        2 => " · 仅错误",
        _ => "",
    };
    let title = if app.running {
        format!("实时日志 · 运行中{filter}")
    } else {
        format!("实时日志{filter}")
    };
    let block = panel(&title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let severity = |line: &String| -> u8 {
        if line.contains("错误") || line.contains("失败") {
            2
        } else if line.contains("警告") || line.contains("退出") || line.contains("超时") {
            1
        } else {
            0
        }
    };
    let shown: Vec<&String> = app
        .logs
        .iter()
        .filter(|line| severity(line) >= app.log_filter)
        .collect();

    // 正在下载时，把最后一条 `[#### ] 62%` 变成真正的进度条。
    let progress = if app.busy || app.launching {
        app.logs.iter().rev().take(16).find_map(|line| parse_percent(line))
    } else {
        None
    };
    let (body, gauge_area) = match progress {
        Some(_) => {
            let parts =
                Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
            (parts[0], Some(parts[1]))
        }
        None => (inner, None),
    };

    let visible = body.height as usize;
    let start = shown.len().saturating_sub(visible);
    let lines: Vec<Line> = shown[start..]
        .iter()
        .map(|line| {
            let style = match severity(line) {
                2 => Style::default().fg(ERR),
                1 => Style::default().fg(WARN),
                _ if line.contains("完成")
                    || line.contains("已就绪")
                    || line.contains("已启动")
                    || line.contains("已导入") =>
                {
                    Style::default().fg(OK)
                }
                _ if line.contains('%') && line.contains('[') => Style::default().fg(ACCENT),
                _ => Style::default().fg(DIM),
            };
            Line::from(vec![
                Span::styled("› ", Style::default().fg(BAR)),
                Span::styled(
                    truncate_width(line, body.width.saturating_sub(2) as usize),
                    style,
                ),
            ])
        })
        .collect();

    frame.render_widget(Paragraph::new(lines), body);
    if let (Some(area), Some(pct)) = (gauge_area, progress) {
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(ACCENT).bg(BAR))
                .ratio((pct / 100.0).clamp(0.0, 1.0) as f64)
                .label(format!("{pct:.0}%")),
            area,
        );
    }
}

/// 从 `[####      ] 62% 29/46` 里取出 62。
fn parse_percent(line: &str) -> Option<f32> {
    let end = line.rfind('%')?;
    let start = line[..end].rfind(|c: char| !(c.is_ascii_digit() || c == '.'))? + 1;
    line[start..end].parse().ok()
}

fn detail_panel(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let block = panel("详情");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(instance) = app.instances.get(app.selected).cloned() else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  选中一个实例查看详情",
                Style::default().fg(DIM),
            ))),
            inner,
        );
        return;
    };

    let (mod_count, world_count) = app.detail_counts;
    let memory = if instance.auto_memory {
        app.config.effective_memory()
    } else {
        instance.memory.clone()
    };

    let field = |label: &'static str, value: String| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("{label:<5}"), Style::default().fg(DIM)),
            Span::styled(value, Style::default().fg(TEXT)),
        ])
    };

    let mut lines = vec![
        field("版本", instance.label()),
        field(
            "玩家",
            app.account
                .as_ref()
                .filter(|account| !account.is_offline())
                .map(|account| format!("{}（微软）", account.name))
                .or_else(|| {
                    instance
                        .player
                        .clone()
                        .or_else(|| app.config.player.clone())
                })
                .unwrap_or_else(|| "Player".to_string()),
        ),
        field("内存", format!("{} – {}", memory.min, memory.max)),
        field("内容", format!("{mod_count} 个模组 · {world_count} 个世界")),
        Line::from(Span::styled(
            "  点玩家名可直接改",
            Style::default().fg(BAR),
        )),
        Line::from(""),
    ];

    // 玩家名那一行可直接点开编辑，主页面就能改名字。
    if inner.height > 1 {
        rects.push((
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
            Act::PlayerName,
        ));
    }

    // 启动按钮：一块实心色块，鼠标可点。
    let button_area = Rect::new(inner.x, inner.y + lines.len() as u16, 18.min(inner.width), 1);
    if button_area.y < inner.y + inner.height {
        rects.push((button_area, Act::LaunchButton));
        lines.push(Line::from(vec![
            Span::styled(
                "  启动游戏  ",
                Style::default()
                    .fg(Color::Black)
                    .bg(if app.running { DIM } else { OK })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if app.running { "  运行中…  " } else { "  Enter  " },
                Style::default().fg(DIM),
            ),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------- 下载页

fn download_tab(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(22), Constraint::Min(20)])
        .split(area);

    categories_panel(frame, app, body[0], rects);

    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(5)])
        .split(body[1]);
    results_panel(frame, app, right[0], rects);
    events_strip(frame, app, right[1]);
}

fn categories_panel(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let block = panel("下载");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut items = Vec::new();
    for (index, cat) in CATS.iter().enumerate() {
        let active = *cat == app.cat;
        let y = inner.y + index as u16 * 2;
        if y < inner.y + inner.height {
            rects.push((
                Rect::new(inner.x, y, inner.width, 1),
                Act::Cat(*cat),
            ));
        }
        items.push(ListItem::new(vec![
            Line::from(vec![
                Span::styled(
                    format!(" {}", cat.icon()),
                    Style::default().fg(if active { ACCENT } else { DIM }),
                ),
                Span::styled(
                    format!(" {} ", cat.label()),
                    if active {
                        Style::default().fg(TEXT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(DIM)
                    },
                ),
                Span::styled(
                    format!(" {}", index + 1),
                    Style::default().fg(if active { ACCENT_SOFT } else { BAR }),
                ),
            ]),
            Line::from(""),
        ]));
    }
    frame.render_widget(List::new(items), inner);
}

fn results_panel(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let target = app
        .instances
        .get(app.selected)
        .map(|instance| format!(" · 目标 {}", instance.name))
        .unwrap_or_else(|| " · 未选实例".to_string());
    let translate = if app.config.translate == TranslateMode::Off {
        String::new()
    } else if app.translating {
        " · 翻译中…".to_string()
    } else {
        " · 翻译开".to_string()
    };
    let title = format!("{}{}{}", app.cat.label(), target, translate);
    let block = panel(&title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);

    let search_line = if let Some((kind, buffer)) = &app.input {
        let label = match kind {
            InputKind::Search => "搜索：",
            InputKind::WorldUrl => "世界链接：",
            _ => "输入：",
        };
        Line::from(vec![
            Span::styled(format!("  {label}"), Style::default().fg(DIM)),
            Span::styled(buffer.clone(), Style::default().fg(TEXT)),
            Span::styled("▌", Style::default().fg(ACCENT)),
            Span::styled("  Enter 确认 · Esc 取消", Style::default().fg(BAR)),
        ])
    } else if app.cat == Cat::Saves {
        Line::from(vec![
            Span::styled("  ", Style::default()),
            Span::styled("I", Style::default().fg(ACCENT)),
            Span::styled(" 粘贴世界 zip 链接下载 · ", Style::default().fg(DIM)),
            Span::styled("Enter", Style::default().fg(ACCENT)),
            Span::styled(" 备份为 zip · ", Style::default().fg(DIM)),
            Span::styled("/", Style::default().fg(ACCENT)),
            Span::styled(" 过滤", Style::default().fg(DIM)),
        ])
    } else if app.query.is_empty() {
        Line::from(vec![
            Span::styled("  按 ", Style::default().fg(DIM)),
            Span::styled("/", Style::default().fg(ACCENT)),
            Span::styled(" 搜关键词，留空看热门 · ", Style::default().fg(DIM)),
            Span::styled("T", Style::default().fg(ACCENT)),
            Span::styled(" 翻译", Style::default().fg(DIM)),
        ])
    } else {
        Line::from(vec![
            Span::styled("  搜索：", Style::default().fg(DIM)),
            Span::styled(app.query.clone(), Style::default().fg(TEXT)),
            Span::styled("    / 修改", Style::default().fg(DIM)),
        ])
    };
    frame.render_widget(Paragraph::new(search_line), rows[0]);

    match app.cat {
        Cat::Version => version_rows(frame, app, rows[1], rects),
        Cat::Saves => save_rows(frame, app, rows[1], rects),
        _ => project_rows(frame, app, rows[1], rects),
    }
}

fn version_rows(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    if app.versions.is_empty() {
        empty_hint(frame, area, "暂无版本，按 R 重新获取");
        return;
    }
    let installed: Vec<&str> = app
        .instances
        .iter()
        .map(|instance| instance.mc_version.as_str())
        .collect();
    let visible = area.height.max(1) as usize;
    app.dl_target = scroll_target(app.dselected, visible, app.off_dl);
    let offset = app.off_dl.round() as u16;

    let mut items = Vec::new();
    for (index, row) in app.versions.iter().enumerate() {
        let (mark, mark_style) = pick_marker(index == app.dselected);
        let kind = match row.kind.as_str() {
            "release" => Span::styled("正式版", Style::default().fg(OK)),
            "snapshot" => Span::styled("快照  ", Style::default().fg(WARN)),
            _ => Span::styled("远古  ", Style::default().fg(DIM)),
        };
        let released = row.release_time.get(..10).unwrap_or("");
        let mut spans = vec![
            Span::styled(mark, mark_style),
            Span::styled(
                pad(&row.id, 14),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            kind,
            Span::styled(format!("  {released}"), Style::default().fg(DIM)),
        ];
        if installed.contains(&row.id.as_str()) {
            spans.push(Span::styled("  已安装", Style::default().fg(ACCENT)));
        }
        items.push(ListItem::new(Line::from(spans)));
    }

    let mut state = ListState::default()
        .with_offset(offset.min(app.versions.len().saturating_sub(1) as u16) as usize);
    state.select(Some(app.dselected.min(app.versions.len() - 1)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(hl_bg(app.pulse))),
        area,
        &mut state,
    );

    let rows = area.height as usize;
    for row in 0..rows {
        let index = state.offset() + row;
        if index >= app.versions.len() {
            break;
        }
        rects.push((
            Rect::new(area.x, area.y + row as u16, area.width, 1),
            Act::Result(index),
        ));
    }
}

fn project_rows(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    if app.hits.is_empty() {
        empty_hint(frame, area, "没有结果 · 换个关键词，或按 R 重试");
        return;
    }
    let visible = (area.height / 2).max(1) as usize;
    app.dl_target = scroll_target(app.dselected, visible, app.off_dl);
    let offset = app.off_dl.round() as u16;

    let mut items = Vec::new();
    for (index, hit) in app.hits.iter().enumerate() {
        let description = app
            .translations
            .get(&hit.project_id)
            .cloned()
            .unwrap_or_else(|| hit.description.clone());
        let (mark, mark_style) = pick_marker(index == app.dselected);
        items.push(ListItem::new(vec![
            Line::from(vec![
                Span::styled(mark, mark_style),
                Span::styled(
                    truncate_width(&hit.title, 28),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {:>9}", human_u64(hit.downloads)),
                    Style::default().fg(ACCENT_SOFT),
                ),
                Span::styled(
                    format!("  {}", truncate_width(&hit.slug, 22)),
                    Style::default().fg(DIM),
                ),
            ]),
            Line::from(Span::styled(
                format!("    {}", truncate_width(&description, area.width.saturating_sub(7) as usize)),
                Style::default().fg(DIM),
            )),
        ]));
    }

    let mut state = ListState::default()
        .with_offset(offset.min(app.hits.len().saturating_sub(1) as u16) as usize);
    state.select(Some(app.dselected.min(app.hits.len() - 1)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(hl_bg(app.pulse))),
        area,
        &mut state,
    );

    let rows = (area.height / 2) as usize;
    for row in 0..rows {
        let index = state.offset() + row;
        if index >= app.hits.len() {
            break;
        }
        let y = area.y + row as u16 * 2;
        if y + 2 > area.y + area.height {
            break;
        }
        rects.push((Rect::new(area.x, y, area.width, 2), Act::Result(index)));
    }
}

fn save_rows(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let filter = app.query.trim().to_lowercase();
    let listed: Vec<SaveEntry> = app
        .saves
        .iter()
        .filter(|save| filter.is_empty() || save.name.to_lowercase().contains(&filter))
        .cloned()
        .collect();

    if listed.is_empty() {
        empty_hint(
            frame,
            area,
            if app.saves.is_empty() {
                "这个实例还没有存档 · 按 I 粘贴世界 zip 链接下载"
            } else {
                "没有匹配的存档 · 按 / 改过滤词"
            },
        );
        return;
    }

    let visible = area.height.max(1) as usize;
    app.dl_target = scroll_target(app.dselected, visible, app.off_dl);
    let offset = app.off_dl.round() as u16;

    let mut items = Vec::new();
    for (index, save) in listed.iter().enumerate() {
        let (mark, mark_style) = pick_marker(index == app.dselected);
        items.push(ListItem::new(Line::from(vec![
            Span::styled(mark, mark_style),
            Span::styled(
                pad(&save.name, 26),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:>9}", human_bytes(save.bytes)),
                Style::default().fg(ACCENT_SOFT),
            ),
            Span::styled(
                format!("  {}", human_since(save.modified)),
                Style::default().fg(DIM),
            ),
        ])));
    }

    let mut state = ListState::default()
        .with_offset(offset.min(listed.len().saturating_sub(1) as u16) as usize);
    state.select(Some(app.dselected.min(listed.len() - 1)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(hl_bg(app.pulse))),
        area,
        &mut state,
    );

    for row in 0..area.height as usize {
        let index = state.offset() + row;
        if index >= listed.len() {
            break;
        }
        rects.push((
            Rect::new(area.x, area.y + row as u16, area.width, 1),
            Act::Result(index),
        ));
    }
}

fn empty_hint(frame: &mut Frame, area: Rect, text: &str) {
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("  {text}"),
            Style::default().fg(DIM),
        ))),
        area,
    );
}

fn events_strip(frame: &mut Frame, app: &mut App, area: Rect) {
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(BAR))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let visible = inner.height as usize;
    let start = app.logs.len().saturating_sub(visible);
    let lines: Vec<Line> = app.logs[start..]
        .iter()
        .map(|line| {
            Line::from(Span::styled(
                truncate_width(line, inner.width as usize),
                Style::default().fg(DIM),
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------- 设置页

fn settings_tab(frame: &mut Frame, app: &mut App, area: Rect, rects: &mut Vec<(Rect, Act)>) {
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(area);

    let block = panel("全局设置 · 改完立即生效");
    let inner = block.inner(body[0]);
    frame.render_widget(block, body[0]);

    let visited = (inner.height / 2).max(1) as usize;
    let offset = app.setting.saturating_sub(visited - 1);

    let mut items = Vec::new();
    for (index, setting) in SETTINGS.iter().enumerate() {
        let active = index == app.setting;
        let marker = if active { "▌" } else { " " };
        items.push(ListItem::new(vec![
            Line::from(vec![
                Span::styled(
                    format!(" {marker} "),
                    Style::default().fg(if active { ACCENT } else { BAR }),
                ),
                Span::styled(
                    pad(setting.label(), 9),
                    if active {
                        Style::default().fg(TEXT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(TEXT)
                    },
                ),
                Span::styled(
                    format!("  {}", app.setting_value(*setting)),
                    Style::default().fg(if active { ACCENT_SOFT } else { DIM }),
                ),
            ]),
            Line::from(Span::styled(
                format!("     {}", setting.hint()),
                Style::default().fg(BAR),
            )),
        ]));
    }

    let mut state = ListState::default().with_offset(offset);
    state.select(Some(app.setting.min(SETTINGS.len() - 1)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::default().bg(hl_bg(app.pulse))),
        inner,
        &mut state,
    );

    for row in 0..visited {
        let index = state.offset() + row;
        if index >= SETTINGS.len() {
            break;
        }
        let y = inner.y + row as u16 * 2;
        if y + 2 > inner.y + inner.height {
            break;
        }
        rects.push((
            Rect::new(inner.x, y, inner.width, 2.min(inner.y + inner.height - y)),
            Act::Setting(index),
        ));
    }

    // 右侧：命令行等价写法，说明“界面上能改的，CLI 都能改”。
    let block = panel("命令行等价");
    let inner = block.inner(body[1]);
    frame.render_widget(block, body[1]);

    let memory = app.config.effective_memory();
    let id = app
        .instances
        .get(app.selected)
        .map(|instance| instance.name.clone())
        .unwrap_or_else(|| "<实例>".to_string());
    let lines = vec![
        Line::from(Span::styled(
            "下面这些命令改的是同一份配置：",
            Style::default().fg(DIM),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "mcx config set --auto-memory on",
            Style::default().fg(ACCENT),
        )),
        Line::from(Span::styled(
            format!(
                "mcx config set --memory {} --min-memory {}",
                memory.max, memory.min
            ),
            Style::default().fg(ACCENT),
        )),
        Line::from(Span::styled(
            format!(
                "mcx config set --translate {} --animation {}",
                app.config.translate.as_str(),
                if app.config.animation { "on" } else { "off" }
            ),
            Style::default().fg(ACCENT),
        )),
        Line::from(Span::styled(
            "mcx config set --player Steve",
            Style::default().fg(ACCENT),
        )),
        Line::from(Span::styled(
            format!("mcx config set --source {}", app.config.source.as_str()),
            Style::default().fg(ACCENT),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "只改当前实例（覆盖全局）：",
            Style::default().fg(DIM),
        )),
        Line::from(Span::styled(
            format!("mcx instance set {} --memory 6G --min-memory 2G", id),
            Style::default().fg(ACCENT),
        )),
        Line::from(""),
        Line::from(Span::styled(
            format!("配置文件  {}", Config::path(&app.dirs.root).display()),
            Style::default().fg(BAR),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

// ---------------------------------------------------------------- 底栏

fn setting_input_overlay(frame: &mut Frame, app: &App) {
    let Some((kind, buffer)) = &app.input else {
        return;
    };
    let (label, current) = match kind {
        InputKind::MemoryMax => (
            "内存上限",
            format!("当前 {}（输入 8G / 8192）", app.config.effective_memory().max),
        ),
        InputKind::MemoryMin => (
            "内存下限",
            format!("当前 {}（输入 2G / 2048）", app.config.effective_memory().min),
        ),
        InputKind::Player => ("玩家名", "离线登录用的名字，留空表示 Player".to_string()),
        InputKind::Java => ("Java 路径", "留空表示自动挑选".to_string()),
        _ => ("输入", String::new()),
    };
    let area = frame.area();
    let width = area.width.saturating_sub(10).clamp(30, 56);
    let height = 7.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(ACCENT))
        .padding(Padding::new(2, 2, 1, 0))
        .title(Span::styled(
            format!(" 修改{label} "),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let cursor = buffer.chars().count();
    let lines = vec![
        Line::from(Span::styled(current, Style::default().fg(DIM))),
        Line::from(vec![
            Span::styled(buffer.clone(), Style::default().fg(TEXT)),
            Span::styled("▌", Style::default().fg(ACCENT)),
            Span::styled(
                format!("  ({cursor} 字符)"),
                Style::default().fg(BAR),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Enter", Style::default().fg(ACCENT)),
            Span::styled(" 保存并生效  ", Style::default().fg(DIM)),
            Span::styled("Esc", Style::default().fg(ACCENT)),
            Span::styled(" 取消", Style::default().fg(DIM)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn dialog_overlay(frame: &mut Frame, app: &App) {
    let Some(dialog) = app.dialog.as_ref() else {
        return;
    };
    let area = frame.area();
    let width = area.width.saturating_sub(8).clamp(36, 68);
    let height = (dialog.fields.len() as u16 + 7).min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect::new(x, y, width, height);
    frame.render_widget(Clear, rect);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(ACCENT))
        .padding(Padding::new(2, 2, 1, 0))
        .title(Span::styled(
            format!(" {} ", dialog.title),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let mut lines = Vec::new();
    for (index, field) in dialog.fields.iter().enumerate() {
        let active = index == dialog.focus;
        let marker = if active { "▌" } else { " " };
        let value = field.value();
        let value_span = if field.text {
            if active && dialog.editing {
                Span::styled(
                    format!("{value}▌"),
                    Style::default().fg(TEXT).bg(ROW_BG),
                )
            } else {
                Span::styled(
                    value,
                    Style::default().fg(if active { TEXT } else { DIM }),
                )
            }
        } else {
            Span::styled(
                format!("‹ {value} ›"),
                Style::default().fg(if active { ACCENT } else { DIM }),
            )
        };
        lines.push(Line::from(vec![
            Span::styled(marker, Style::default().fg(if active { ACCENT } else { BAR })),
            Span::styled(
                pad(field.label, 8),
                Style::default().fg(if active { TEXT } else { DIM }),
            ),
            value_span,
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("↑↓", Style::default().fg(ACCENT)),
        Span::styled(" 选项  ", Style::default().fg(DIM)),
        Span::styled("←→", Style::default().fg(ACCENT)),
        Span::styled(" 切换  ", Style::default().fg(DIM)),
        Span::styled("Enter", Style::default().fg(ACCENT)),
        Span::styled(" 确定  ", Style::default().fg(DIM)),
        Span::styled("Esc", Style::default().fg(ACCENT)),
        Span::styled(" 取消", Style::default().fg(DIM)),
    ]));

    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        inner,
    );
}

fn hints(frame: &mut Frame, app: &App, area: Rect) {
    let key = |k: &'static str| Span::styled(k, Style::default().fg(ACCENT));
    let sep = || Span::styled("   ", Style::default().fg(BAR));
    let mut spans = vec![Span::raw(" ")];
    if app.tab == Tab::Settings {
        spans.extend([key("Tab"), Span::raw(" 分页"), sep()]);
    } else {
        spans.extend([key("←→"), Span::raw(" 分页"), sep()]);
    }
    match app.tab {
        Tab::Launch => {
            spans.extend([
                key("↑↓"),
                Span::raw(" 选择"),
                sep(),
                key("Enter"),
                Span::raw(" 启动"),
                sep(),
                key("S"),
                Span::raw(" 停止"),
                sep(),
                key("F"),
                Span::raw(" 过滤日志"),
                sep(),
            ]);
        }
        Tab::Download => {
            spans.extend([
                key("↑↓"),
                Span::raw(" 选择"),
                sep(),
                key("Enter"),
                Span::raw(" 安装"),
                sep(),
                key("/"),
                Span::raw(" 搜索"),
                sep(),
                key("1-7"),
                Span::raw(" 分类"),
                sep(),
                key("T"),
                Span::raw(" 翻译"),
                sep(),
            ]);
        }
        Tab::Settings => {
            spans.extend([
                key("↑↓"),
                Span::raw(" 选择"),
                sep(),
                key("←→"),
                Span::raw(" 调值"),
                sep(),
                key("Enter"),
                Span::raw(" 编辑/切换"),
                sep(),
            ]);
        }
    }
    spans.extend([key("R"), Span::raw(" 刷新"), sep(), key("Q"), Span::raw(" 退出")]);

    let used: usize = spans.iter().map(|span| display_width(&span.content)).sum();
    let room = (area.width as usize).saturating_sub(used + 14);
    if room >= 12 {
        spans.push(Span::styled("   数据目录 ", Style::default().fg(BAR)));
        spans.push(Span::styled(
            ellipsis_left(&app.dirs.root.display().to_string(), room),
            Style::default().fg(BAR),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

// ---------------------------------------------------------------- 小工具

/// 选中瞬间亮一档，制造“按下”的层次感。
fn hl_bg(pulse: f32) -> Color {
    if pulse > 0.55 {
        GLOW
    } else {
        ROW_BG
    }
}

fn pick_marker(selected: bool) -> (&'static str, Style) {    if selected {
        ("[X] ", Style::default().fg(OK).add_modifier(Modifier::BOLD))
    } else {
        ("[ ] ", Style::default().fg(DIM))
    }
}

fn display_width(value: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(value)
}

fn truncate_width(value: &str, max: usize) -> String {
    if display_width(value) <= max {
        return value.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in value.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max.saturating_sub(1) {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.push('…');
    out
}

fn ellipsis_left(value: &str, max: usize) -> String {
    if display_width(value) <= max {
        return value.to_string();
    }
    let mut out: Vec<char> = Vec::new();
    let mut used = 0usize;
    for ch in value.chars().rev() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > max.saturating_sub(1) {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.reverse();
    format!("…{}", out.into_iter().collect::<String>())
}

fn pad(value: &str, width: usize) -> String {
    let mut text = truncate_width(value, width);
    let used = display_width(&text);
    if used < width {
        text.push_str(&" ".repeat(width - used));
    }
    text
}

fn human_since(time: Option<std::time::SystemTime>) -> String {
    let Some(time) = time else {
        return "-".to_string();
    };
    let Ok(elapsed) = std::time::SystemTime::now().duration_since(time) else {
        return "刚刚".to_string();
    };
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs} 秒前")
    } else if secs < 3_600 {
        format!("{} 分钟前", secs / 60)
    } else if secs < 86_400 {
        format!("{} 小时前", secs / 3_600)
    } else {
        format!("{} 天前", secs / 86_400)
    }
}

fn human_u64(value: u64) -> String {
    if value >= 100_000_000 {
        format!("{:.1}亿", value as f64 / 100_000_000.0)
    } else if value >= 10_000 {
        let wan = value / 10_000;
        if wan >= 100 {
            format!("{wan}万")
        } else {
            format!("{:.1}万", value as f64 / 10_000.0)
        }
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcx_core::instance::{LoaderSpec, MemoryConfig};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render(app: &mut App, name: &str) {
        let backend = TestBackend::new(104, 28);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| {
            draw(frame, app);
        })
        .unwrap();

        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        let _ = std::fs::write(std::env::temp_dir().join(name), &out);
    }

    fn app_with_instances(tag: &str) -> App {
        let root = std::env::temp_dir().join(format!("mcx-render-check-{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        let dirs = DataDirs::new(&root);
        dirs.ensure().unwrap();
        let store = InstanceStore::new(dirs.clone());
        store
            .create(
                "生存",
                "1.21.8",
                Some(LoaderSpec::new(LoaderKind::Fabric, "latest")),
                true,
                MemoryConfig::default(),
            )
            .unwrap();
        store
            .create("原版测试", "1.21.8", None, true, MemoryConfig::default())
            .unwrap();

        let (tx, _rx) = mpsc::unbounded_channel();
        App {
            dirs,
            store,
            http: reqwest::Client::new(),
            tx,
            config: Config::default(),
            log_filter: 0,
            account: None,
            logs: vec![
                "就绪 · ↑↓ 选实例 · Enter 启动".to_string(),
                "正在解析版本 1.21.8".to_string(),
                "游戏已退出（退出码 0）".to_string(),
            ],
            busy: false,
            running: false,
            launching: false,
            game_pid: None,
            started: Instant::now(),
            instances: Vec::new(),
            selected: 0,
            tab: Tab::Launch,
            cat: Cat::Version,
            query: String::new(),
            input: None,
            dialog: None,
            hits: Vec::new(),
            versions: Vec::new(),
            saves: Vec::new(),
            dselected: 0,
            translations: HashMap::new(),
            translating: false,
            translation_batches: 0,
            setting: 0,
            off_launch: 0.0,
            off_dl: 0.0,
            launch_target: 0.0,
            dl_target: 0.0,
            pulse: 0.0,
            slide: 0.0,
            quit: false,
            hits_map: Vec::new(),
            detail_counts: (0, 0),
            counts_for: None,
        }
    }

    #[test]
    fn render_launch_tab() {
        let mut app = app_with_instances("launch");
        app.reload();
        render(&mut app, "mcx-render-launch.txt");
    }

    #[test]
    fn render_download_tab() {
        let mut app = app_with_instances("download");
        app.reload();
        app.tab = Tab::Download;
        app.cat = Cat::Mod;
        app.hits = vec![
            Project {
                project_id: "AANobbMI".into(),
                slug: "sodium".into(),
                title: "Sodium".into(),
                description: "现代渲染优化模组，显著提升帧率并修复图形问题".into(),
                downloads: 52_300_000,
                categories: vec!["optimization".into()],
                ..Default::default()
            },
            Project {
                project_id: "P7dR8mSH".into(),
                slug: "fabric-api".into(),
                title: "Fabric API".into(),
                description: "Fabric 模组必需的接口库".into(),
                downloads: 88_100_000,
                categories: vec!["library".into()],
                ..Default::default()
            },
        ];
        render(&mut app, "mcx-render-download.txt");
    }

    #[test]
    fn render_install_dialog() {
        let mut app = app_with_instances("dialog");
        app.reload();
        app.tab = Tab::Download;
        app.cat = Cat::Modpack;
        app.dialog = Some(Dialog {
            title: "安装整合包 · Fabulously Optimized".to_string(),
            fields: vec![
                Field::text("实例名", "Fabulously Optimized".to_string()),
                Field::choice(
                    "版本",
                    vec![
                        "最新".to_string(),
                        "10.4.0 · 1.21.8".to_string(),
                        "10.3.1 · 1.21.8".to_string(),
                    ],
                    1,
                ),
            ],
            focus: 0,
            editing: false,
            action: Action::World {
                source: "https://example.com/world.zip".to_string(),
            },
        });
        render(&mut app, "mcx-render-dialog.txt");
    }

    #[test]
    fn render_settings_tab() {
        let mut app = app_with_instances("settings");
        app.reload();
        app.tab = Tab::Settings;
        render(&mut app, "mcx-render-settings.txt");
    }

    #[test]
    fn render_settings_edit() {
        let mut app = app_with_instances("settings-edit");
        app.reload();
        app.tab = Tab::Settings;
        app.setting = SETTINGS
            .iter()
            .position(|item| *item == Setting::MemoryMax)
            .unwrap_or(1);
        app.begin_edit_setting();
        assert!(app.input.is_some(), "内存上限应该弹出输入框");
        render(&mut app, "mcx-render-settings-edit.txt");
    }
}

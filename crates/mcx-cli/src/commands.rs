use crate::cli::{
    Command, ConfigCommand, DownloadCommand, InstanceCommand, VersionCommand, WorldCommand,
};
use crate::tui;
use color_eyre::eyre::{eyre, Context};
use mcx_core::auth::{self, AuthSession};
use mcx_core::config::{self, Config, TranslateMode};
use crate::web;
use mcx_core::instance::{Instance, InstanceStore, LoaderKind, LoaderSpec, MemoryConfig};
use mcx_core::launch::{self, LaunchRequest};
use mcx_core::mirrors;
use mcx_core::mojang;
use mcx_core::modpack;
use mcx_core::modrinth::{self, ContentKind, InstallRequest};
use mcx_core::paths::DataDirs;
use mcx_core::saves::{self, human_bytes};
use mcx_core::translate;
use mcx_core::version;
use std::path::PathBuf;

pub async fn run(
    command: Command,
    dirs: DataDirs,
    store: InstanceStore,
    http: reqwest::Client,
) -> color_eyre::Result<()> {
    // 先按配置定好下载源和本地翻译目标，后面所有请求都走这套。
    let startup = Config::load(&dirs.root);
    mirrors::set_mode(startup.source);
    mcx_core::translate::configure(startup.translate_endpoint(), startup.translate_model());
    match command {
        Command::Version { command } => match command {
            VersionCommand::List {
                limit,
                filter,
                all,
            } => {
                let manifest = mojang::fetch_manifest(&http).await?;
                println!(
                    "最新正式版 {}　最新快照 {}",
                    manifest.latest.release, manifest.latest.snapshot
                );
                println!();
                println!("{:<16} {:<10} {}", "版本", "类型", "发布时间");
                let mut printed = 0usize;
                for entry in &manifest.versions {
                    if let Some(filter) = &filter {
                        if !entry.id.contains(filter.as_str()) {
                            continue;
                        }
                    }
                    let released = entry.release_time.get(..10).unwrap_or("");
                    let kind = match entry.kind.as_str() {
                        "release" => "正式版",
                        "snapshot" => "快照",
                        "old_beta" => "远古 Beta",
                        "old_alpha" => "远古 Alpha",
                        other => other,
                    };
                    println!("{:<16} {:<10} {}", entry.id, kind, released);
                    printed += 1;
                    if !all && printed >= limit {
                        break;
                    }
                }
                if printed == 0 {
                    println!("没有匹配的版本");
                }
            }
            VersionCommand::Info { id } => {
                let json = version::load_json(&dirs, &http, &id).await?;
                println!("版本号　　{}", json.id);
                println!(
                    "主类　　　{}",
                    json.main_class.as_deref().unwrap_or("（继承自父版本）")
                );
                println!(
                    "继承自　　{}",
                    json.inherits_from.as_deref().unwrap_or("（无）")
                );
                println!(
                    "Java 要求　{}",
                    json.java_major()
                        .map(|m| format!("Java {m}"))
                        .unwrap_or_else(|| "未声明".into())
                );
                println!(
                    "资源索引　{}",
                    json.asset_index
                        .as_ref()
                        .map(|a| a.id.clone())
                        .or_else(|| json.assets.clone())
                        .unwrap_or_else(|| "（无）".into())
                );
                println!("依赖数量　{}", json.libraries.len());
                println!("缓存位置　{}", dirs.version_json(&id).display());
            }
        },

        Command::Instance { command } => match command {
            InstanceCommand::Create {
                name,
                mc,
                loader,
                build,
                shared,
                memory,
                min_memory,
            } => {
                let kind = LoaderKind::parse(&loader)?;
                let spec = (kind != LoaderKind::Vanilla).then(|| LoaderSpec::new(kind, build));
                let instance = store.create(
                    &name,
                    &mc,
                    spec,
                    !shared,
                    MemoryConfig {
                        min: min_memory,
                        max: memory,
                    },
                )?;
                println!("已创建实例「{}」（ID：{}）", instance.name, instance.id);
                println!("  版本　　{}", instance.label());
                println!("  游戏目录 {}", store.game_dir(&instance).display());
            }
            InstanceCommand::List => {
                let instances = store.list()?;
                if instances.is_empty() {
                    println!("还没有实例。新建一个：");
                    println!("  mcx instance create 生存 --mc 1.21.8");
                    return Ok(());
                }
                println!(
                    "{} {} {} {} {}",
                    pad_display("名称", 18),
                    pad_display("版本", 12),
                    pad_display("加载器", 10),
                    pad_display("目录", 8),
                    "游戏路径"
                );
                for instance in instances {
                    println!(
                        "{} {} {} {} {}",
                        pad_display(&truncate_display(&instance.name, 18), 18),
                        pad_display(&instance.mc_version, 12),
                        pad_display(instance.loader_kind().as_str(), 10),
                        pad_display(if instance.isolated { "独立" } else { "共享" }, 8),
                        store.game_dir(&instance).display()
                    );
                }
            }
            InstanceCommand::Show { name } => {
                let instance = store.find(&name)?;
                println!("{}", serde_json::to_string_pretty(&instance)?);
                println!("游戏目录 {}", store.game_dir(&instance).display());
            }
            InstanceCommand::Set {
                name,
                memory,
                min_memory,
                java,
                jvm_arg,
                game_arg,
                player,
                clear_args,
                isolated,
            } => {
                let mut instance = store.find(&name)?;

                if let Some(max) = memory {
                    instance.memory.max = max;
                    instance.auto_memory = false;
                }
                if let Some(min) = min_memory {
                    instance.memory.min = min;
                    instance.auto_memory = false;
                }
                if let Some(java) = java {
                    instance.java_override = if java.eq_ignore_ascii_case("auto") {
                        None
                    } else {
                        Some(PathBuf::from(java))
                    };
                }
                if clear_args {
                    instance.jvm_args.clear();
                    instance.game_args.clear();
                }
                if let Some(player) = player {
                    instance.player = if player.eq_ignore_ascii_case("auto") || player.trim().is_empty() {
                        None
                    } else {
                        Some(player)
                    };
                }
                instance.jvm_args.extend(jvm_arg);
                instance.game_args.extend(game_arg);
                if let Some(isolated) = isolated {
                    if isolated != instance.isolated {
                        let old = store.game_dir(&instance);
                        instance.isolated = isolated;
                        let new = dirs.game_dir(&instance.id, isolated);
                        std::fs::create_dir_all(&new)?;
                        println!("游戏目录：{}", old.display());
                        println!("      →　{}", new.display());
                        println!("  （旧目录里的存档和模组不会自动搬过去，需要的话手动复制）");
                    }
                }

                store.save(&instance)?;
                println!("已更新「{}」", instance.name);
                println!(
                    "  版本　　{}",
                    instance.label()
                );
                println!(
                    "  内存　　{} – {}",
                    instance.memory.min, instance.memory.max
                );
                println!(
                    "  Java　　{}",
                    instance
                        .java_override
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "自动（按版本要求挑）".to_string())
                );
                println!(
                    "  目录　　{}",
                    if instance.isolated { "独立" } else { "共享" }
                );
                println!(
                    "  启动参数　JVM {} 条、游戏 {} 条",
                    instance.jvm_args.len(),
                    instance.game_args.len()
                );
                println!(
                    "  玩家名　　{}",
                    instance
                        .player
                        .clone()
                        .unwrap_or_else(|| "Player（默认）".to_string())
                );
            }
            InstanceCommand::Delete { name, yes } => {
                let instance = store.find(&name)?;
                if !yes {
                    print!(
                        "确认删除「{}」及其目录 {}？[y/N] ",
                        instance.name,
                        store.game_dir(&instance).display()
                    );
                    use std::io::Write;
                    std::io::stdout().flush().ok();
                    let mut answer = String::new();
                    std::io::stdin().read_line(&mut answer)?;
                    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
                        println!("已取消");
                        return Ok(());
                    }
                }
                store.delete(&instance.id)?;
                println!("已删除「{}」", instance.name);
            }
            InstanceCommand::Launch {
                name,
                player,
                java,
                memory,
                dry_run,
                json,
                offline,
            } => {
                let instance = store.find(&name)?;
                let config = Config::load(&dirs.root);
                let mut memory_config = if instance.auto_memory {
                    config.effective_memory()
                } else {
                    instance.memory.clone()
                };
                if let Some(max) = memory {
                    memory_config.max = max;
                }
                let player_name = player
                    .or_else(|| instance.player.clone())
                    .or_else(|| config.player.clone())
                    .unwrap_or_else(|| "Player".to_string());
                let java = java
                    .or_else(|| instance.java_override.clone())
                    .or_else(|| config.java.clone());
                let auth = if offline {
                    AuthSession::offline(&player_name)
                } else {
                    auth::current(&dirs, &http)
                        .await
                        .unwrap_or_else(|| AuthSession::offline(&player_name))
                };
                let request = LaunchRequest {
                    instance,
                    auth,
                    java,
                    memory: Some(memory_config),
                    game_args: Vec::new(),
                    jvm_args: Vec::new(),
                    dry_run,
                };

                let plan = launch::prepare(&dirs, &http, request, |line| println!("{line}"))
                    .await
                    .context("启动准备失败")?;

                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "版本": plan.version_id,
                            "Java": plan.java.path.display().to_string(),
                            "Java 主版本": plan.java.major,
                            "工作目录": plan.cwd.display().to_string(),
                            "依赖数量": plan.classpath_entries,
                            "native 包": plan.native_jars,
                            "资源文件": plan.asset_objects,
                            "程序": plan.program.display().to_string(),
                            "参数": plan.args,
                        }))?
                    );
                } else {
                    println!(
                        "版本 {}　Java {}　依赖 {} 个　native {} 个　资源 {} 个",
                        plan.version_id,
                        plan.java.major,
                        plan.classpath_entries,
                        plan.native_jars,
                        plan.asset_objects
                    );
                    println!("工作目录 {}", plan.cwd.display());
                    println!("{}", plan.command_line());
                }

                if dry_run {
                    println!("（演练模式：未下载、未启动）");
                    return Ok(());
                }

                let mut child = launch::spawn(&plan).context("无法启动游戏进程")?;
                println!("--- 游戏输出（PID {}）---", child.id().unwrap_or(0));

                let stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| eyre!("子进程没有标准输出"))?;
                let stderr = child
                    .stderr
                    .take()
                    .ok_or_else(|| eyre!("子进程没有标准错误"))?;

                let out_task = tokio::spawn(pump(stdout, "日志"));
                let err_task = tokio::spawn(pump(stderr, "错误"));

                let status = child.wait().await?;
                let _ = out_task.await;
                let _ = err_task.await;
                let code = status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "未知".to_string());
                println!("--- 游戏已退出（退出码 {code}）---");
            }
        },

        Command::Download { command } => match command {
            DownloadCommand::Search {
                query,
                kind,
                loader,
                mc,
                limit,
                json,
                translate: want_translate,
            } => {
                let kind = ContentKind::parse(&kind)?;
                let options = modrinth::SearchOptions {
                    query: query.clone(),
                    kind,
                    loader,
                    mc_version: mc,
                    limit,
                    sort: None,
                    category: None,
                };
                let hits = modrinth::search(&http, &options).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&hits)?);
                } else if hits.is_empty() {
                    println!("没有找到与「{query}」匹配的{}", kind.label());
                } else {
                    println!(
                        "{:<30} {:<24} {:>9}  {}",
                        "名称", "标识", "下载量", "简介"
                    );
                    for hit in &hits {
                        println!(
                            "{:<30} {:<24} {}  {}",
                            pad_display(&truncate_display(&hit.title, 30), 30),
                            pad_display(hit.key(), 24),
                            pad_left(&human_u64(hit.downloads), 8),
                            truncate_display(&hit.description, 46)
                        );
                    }
                    println!();
                    println!(
                        "安装：mcx download install <标识> --instance <实例> --type {}",
                        kind.as_str()
                    );
                    if want_translate {
                        let mode = if startup.translate == TranslateMode::Off {
                            TranslateMode::Online
                        } else {
                            startup.translate
                        };
                        println!();
                        println!("中文翻译：");
                        for hit in &hits {
                            let zh =
                                translate::translate(&http, mode, &hit.description).await;
                            println!(
                                "  {} — {}",
                                truncate_display(&hit.title, 28),
                                truncate_display(&zh, 80)
                            );
                        }
                    }
                }
            }
            DownloadCommand::Install {
                project,
                instance,
                kind,
                world,
                version,
            } => {
                let kind = ContentKind::parse(&kind)?;
                let instance = resolve_instance(&store, instance)?;
                println!(
                    "目标实例：{}（{}）",
                    instance.name,
                    instance.label()
                );
                let files = modrinth::install(
                    &http,
                    &dirs,
                    &instance,
                    InstallRequest {
                        kind,
                        project: &project,
                        version_hint: version.as_deref(),
                        world: world.as_deref(),
                    },
                    |line| println!("  {line}"),
                )
                .await?;
                for file in &files {
                    println!("已安装 {}", file.display());
                }
            }
            DownloadCommand::Versions {
                project,
                kind,
                mc,
                limit,
            } => {
                let kind = ContentKind::parse(&kind)?;
                let rows =
                    modrinth::versions(&http, &project, kind, None, mc.as_deref()).await?;
                if rows.is_empty() {
                    println!("「{project}」没有可用的{}版本", kind.label());
                } else {
                    for row in rows.iter().take(limit) {
                        let file = row
                            .primary_file()
                            .map(|file| file.filename.clone())
                            .unwrap_or_else(|| "-".to_string());
                        println!(
                            "{:<22} {:<10} {:<24} {}",
                            truncate_display(&row.version_number, 22),
                            row.loaders.join(","),
                            truncate_display(&row.game_versions.join(","), 24),
                            file
                        );
                    }
                    println!();
                    if kind == ContentKind::Modpack {
                        println!(
                            "安装：mcx download modpack {project} --version <版本号>"
                        );
                    } else {
                        println!(
                            "安装：mcx download install <标识> --type {} --version <版本号>",
                            kind.as_str()
                        );
                    }
                }
            }
            DownloadCommand::Modpack {
                project,
                name,
                version,
            } => {
                let outcome = modpack::install(
                    &http,
                    &dirs,
                    &store,
                    &project,
                    version.as_deref(),
                    name.as_deref(),
                    |line| println!("  {line}"),
                )
                .await?;
                println!();
                println!(
                    "整合包「{}」已就绪：{} 个文件 + {} 个覆盖文件",
                    outcome.instance.name, outcome.files, outcome.overrides
                );
                println!(
                    "  {} · 整合包版本 {}",
                    outcome.instance.label(),
                    outcome.version_id
                );
                println!(
                    "  启动：mcx instance launch \"{}\"",
                    outcome.instance.name
                );
            }
            DownloadCommand::Version {
                mc,
                name,
                loader,
                build,
            } => {
                let kind = LoaderKind::parse(&loader)?;
                let spec = (kind != LoaderKind::Vanilla).then(|| LoaderSpec::new(kind, build));
                let name = name.unwrap_or_else(|| mc.clone());
                let instance =
                    store.create(&name, &mc, spec, true, MemoryConfig::default())?;
                println!("已创建实例「{}」（{}）", instance.name, instance.label());

                let request = LaunchRequest {
                    instance: instance.clone(),
                    auth: AuthSession::offline("Player"),
                    java: None,
                    memory: None,
                    game_args: Vec::new(),
                    jvm_args: Vec::new(),
                    dry_run: false,
                };
                let plan = launch::prepare(&dirs, &http, request, |line| println!("  {line}"))
                    .await?;
                println!(
                    "下载完成：{} 个依赖、{} 个资源文件",
                    plan.classpath_entries, plan.asset_objects
                );
                println!("游戏目录 {}", plan.cwd.display());
            }
        },

        Command::World { command } => match command {
            WorldCommand::List { instance } => {
                let instance = resolve_instance(&store, instance)?;
                let saves_list = saves::list(&store.game_dir(&instance));
                if saves_list.is_empty() {
                    println!("「{}」还没有存档", instance.name);
                    println!("  进游戏创建一个世界，或 mcx world import <zip>");
                    return Ok(());
                }
                println!("{} {}  最后修改", pad_display("存档", 28), pad_left("大小", 10));
                for save in &saves_list {
                    println!(
                        "{} {}  {}",
                        pad_display(&truncate_display(&save.name, 28), 28),
                        pad_left(&human_bytes(save.bytes), 10),
                        human_since(save.modified)
                    );
                }
            }
            WorldCommand::Download {
                source,
                instance,
                name,
            } => {
                let instance = resolve_instance(&store, instance)?;
                let game_dir = store.game_dir(&instance);
                println!("下载世界到「{}」…", instance.name);
                let entry = saves::download(&http, &game_dir, &source, name.as_deref()).await?;
                println!(
                    "已导入存档「{}」（{}）",
                    entry.name,
                    human_bytes(entry.bytes)
                );
                println!("  {}", entry.path.display());
            }
            WorldCommand::Export {
                world,
                instance,
                out,
            } => {
                let instance = resolve_instance(&store, instance)?;
                let game_dir = store.game_dir(&instance);
                let dest = out.unwrap_or_else(|| {
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_secs())
                        .unwrap_or(0);
                    dirs.root
                        .join("backups")
                        .join(&instance.id)
                        .join(format!("{world}-{stamp}.zip"))
                });
                let path = saves::export(&game_dir, &world, &dest)?;
                println!("已导出 {}", path.display());
            }
            WorldCommand::Import { archive, instance } => {
                let instance = resolve_instance(&store, instance)?;
                let game_dir = store.game_dir(&instance);
                let entry = saves::import_zip(&game_dir, &archive)?;
                println!(
                    "已导入存档「{}」（{}）",
                    entry.name,
                    human_bytes(entry.bytes)
                );
                println!("  {}", entry.path.display());
            }
            WorldCommand::Delete {
                world,
                instance,
                yes,
            } => {
                let instance = resolve_instance(&store, instance)?;
                let game_dir = store.game_dir(&instance);
                if !yes {
                    print!("确认删除存档「{world}」？[y/N] ");
                    use std::io::Write;
                    std::io::stdout().flush().ok();
                    let mut answer = String::new();
                    std::io::stdin().read_line(&mut answer)?;
                    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
                        println!("已取消");
                        return Ok(());
                    }
                }
                saves::remove(&game_dir, &world)?;
                println!("已删除存档「{world}」");
            }
        },

        Command::Java { command } => match command {
            None | Some(crate::cli::JavaCommand::List) => {
                let runtimes = mcx_core::java::detect_all(&dirs).await;
                if runtimes.is_empty() {
                    println!("没有找到 Java 运行时");
                    println!("可以运行 mcx java install 下载一个，或用 --java 指定路径");
                    return Ok(());
                }
                println!("{:<6} {:<16} {}", "主版本", "版本号", "路径");
                for runtime in runtimes {
                    println!(
                        "{:<6} {:<16} {}",
                        runtime.major,
                        runtime.version,
                        runtime.path.display()
                    );
                }
            }
            Some(crate::cli::JavaCommand::Install { component, major }) => {
                let info = mcx_core::runtime::ensure(
                    &dirs,
                    &http,
                    major,
                    component.as_deref(),
                    |line| println!("{line}"),
                )
                .await?;
                println!("已就绪：Java {}（{}）", info.major, info.path.display());
            }
        },

        Command::Config { command } => match command {
            ConfigCommand::Show { json } => {
                let config = Config::load(&dirs.root);
                let memory = config.effective_memory();
                let total = config::total_ram_mb();
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "配置文件": Config::path(&dirs.root).display().to_string(),
                            "自动内存": config.memory_auto,
                            "内存上限": memory.max,
                            "内存下限": memory.min,
                            "物理内存MB": total,
                            "Java": config.java.as_ref().map(|p| p.display().to_string()),
                            "玩家名": config.player,
                            "翻译": config.translate.as_str(),
                            "动画": config.animation,
                            "下载源": config.source.as_str(),
                        }))?
                    );
                } else {
                    let ram = total
                        .map(|mb| format!("{:.1} GB", mb as f64 / 1024.0))
                        .unwrap_or_else(|| "未知".to_string());
                    println!("全局设置  {}", Config::path(&dirs.root).display());
                    println!(
                        "  内存　　　{}（物理内存 {}，{}）",
                        config.summary(),
                        ram,
                        if config.memory_auto { "按一半自动分配" } else { "手动指定" }
                    );
                    println!(
                        "  Java　　　{}",
                        config
                            .java
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "自动".to_string())
                    );
                    println!(
                        "  玩家名　　{}",
                        config.player.clone().unwrap_or_else(|| "Player".to_string())
                    );
                    println!("  翻译　　　{}", config.translate.label());
                    println!("  下载源　　{}", config.source.label());
                    println!(
                        "  动画　　　{}",
                        if config.animation { "开" } else { "关" }
                    );
                    println!("  修改：mcx config set --memory 8G --translate online …");
                }
            }
            ConfigCommand::Set {
                auto_memory,
                memory,
                min_memory,
                java,
                player,
                translate: translate_mode,
                translate_endpoint,
                translate_model,
                animation,
                source,
                ms_client_id,
            } => {
                let mut config = Config::load(&dirs.root);
                if let Some(raw) = auto_memory {
                    config.memory_auto = parse_bool(&raw)?;
                }
                if let Some(raw) = memory {
                    config.memory_max_mb = Some(config::parse_memory_mb(&raw)?);
                    config.memory_auto = false;
                }
                if let Some(raw) = min_memory {
                    config.memory_min_mb = Some(config::parse_memory_mb(&raw)?);
                    config.memory_auto = false;
                }
                if let Some(value) = java {
                    config.java = if value.eq_ignore_ascii_case("auto") || value.trim().is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(value))
                    };
                }
                if let Some(value) = player {
                    config.player = if value.eq_ignore_ascii_case("auto") || value.trim().is_empty() {
                        None
                    } else {
                        Some(value)
                    };
                }
                if let Some(raw) = translate_mode {
                    config.translate = TranslateMode::parse(&raw)?;
                }
                if let Some(value) = translate_endpoint {
                    config.translate_endpoint = if value.trim().is_empty() {
                        None
                    } else {
                        Some(value)
                    };
                }
                if let Some(value) = translate_model {
                    config.translate_model = if value.trim().is_empty() {
                        None
                    } else {
                        Some(value)
                    };
                }
                if let Some(raw) = animation {
                    config.animation = parse_bool(&raw)?;
                }
                if let Some(raw) = source {
                    config.source = mirrors::SourceMode::parse(&raw)?;
                }
                if let Some(value) = ms_client_id {
                    config.ms_client_id = if value.trim().is_empty() {
                        None
                    } else {
                        Some(value)
                    };
                }
                config.save(&dirs.root)?;
                mirrors::set_mode(config.source);
                mcx_core::translate::configure(
                    config.translate_endpoint(),
                    config.translate_model(),
                );
                let memory = config.effective_memory();
                println!("已保存 {}", Config::path(&dirs.root).display());
                println!("  内存　　{} – {}（{}）", memory.min, memory.max, if config.memory_auto { "自动" } else { "手动" });
                println!("  下载源　{}", config.source.label());
                println!(
                    "  翻译　　{}{}",
                    config.translate.label(),
                    if config.translate == TranslateMode::Local {
                        format!("（{} @ {}）", config.translate_model(), config.translate_endpoint())
                    } else {
                        String::new()
                    }
                );
                println!("  动画　　{}", if config.animation { "开" } else { "关" });
            }
        },

        Command::Login { client_id } => {
            let config = Config::load(&dirs.root);
            let client_id = client_id.unwrap_or_else(|| config.ms_client_id());
            let session = auth::login(&dirs, &http, &client_id, |line| println!("{line}"))
                .await
                .context("微软登录失败")?;
            println!("已登录：{}（{}）", session.name, session.uuid);
        }
        Command::Logout => {
            auth::logout(&dirs)?;
            println!("已退出微软账号，之后使用离线登录");
        }

        Command::Tui => tui::run(dirs, store, http).await?,

        Command::Gui { port, no_open } => web::run(dirs, store, http, port, no_open).await?,
    }
    Ok(())
}

fn resolve_instance(store: &InstanceStore, name: Option<String>) -> color_eyre::Result<Instance> {
    if let Some(name) = name {
        return Ok(store.find(&name)?);
    }
    let list = store.list()?;
    match list.len() {
        0 => Err(eyre!(
            "还没有实例，先运行 mcx instance create 生存 --mc 1.21.8"
        )),
        1 => Ok(list[0].clone()),
        n => {
            let names: Vec<String> = list.iter().map(|item| item.name.clone()).collect();
            Err(eyre!(
                "有 {n} 个实例，用 --instance 指定目标：{}",
                names.join(" / ")
            ))
        }
    }
}

fn parse_bool(raw: &str) -> color_eyre::Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" | "开" => Ok(true),
        "off" | "false" | "no" | "0" | "关" => Ok(false),
        other => Err(eyre!("看不懂的开关值「{other}」，试试 on / off")),
    }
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
    } else if value >= 1_000_000 {
        format!("{:.0}万", value as f64 / 10_000.0)
    } else if value >= 10_000 {
        format!("{:.1}万", value as f64 / 10_000.0)
    } else {
        value.to_string()
    }
}

fn display_width(value: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(value)
}

fn pad_display(value: &str, width: usize) -> String {
    let used = display_width(value);
    if used >= width {
        value.to_string()
    } else {
        format!("{value}{}", " ".repeat(width - used))
    }
}

fn pad_left(value: &str, width: usize) -> String {
    let used = display_width(value);
    if used >= width {
        value.to_string()
    } else {
        format!("{}{value}", " ".repeat(width - used))
    }
}

fn truncate_display(value: &str, max: usize) -> String {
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

async fn pump<R>(reader: R, label: &'static str)
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        println!("[{label}] {line}");
    }
}

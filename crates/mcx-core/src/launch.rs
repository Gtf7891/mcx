use crate::auth::AuthSession;
use crate::download::{self, Downloader, Progress, Task};
use crate::error::{Error, Result};
use crate::instance::{Instance, LoaderKind, MemoryConfig};
use crate::java::{self, JavaInfo};
use crate::mojang::{self, Artifact, AssetIndexRef, Library};
use crate::paths::DataDirs;
use crate::version::{self};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub struct LaunchRequest {
    pub instance: Instance,
    pub auth: AuthSession,
    pub java: Option<PathBuf>,
    pub memory: Option<MemoryConfig>,
    pub game_args: Vec<String>,
    pub jvm_args: Vec<String>,
    /// Resolve everything and print the command without downloading or spawning.
    pub dry_run: bool,
}

pub struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub version_id: String,
    pub classpath_entries: usize,
    pub native_jars: usize,
    pub asset_objects: usize,
    pub java: JavaInfo,
}

impl LaunchPlan {
    pub fn command_line(&self) -> String {
        let mut out = quote(&self.program.display().to_string());
        for arg in &self.args {
            out.push(' ');
            // Keep placeholders such as ${...} readable in --dry-run output.
            out.push_str(&quote(arg));
        }
        out
    }
}

fn quote(value: &str) -> String {
    if value.is_empty() || value.contains(' ') || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

pub async fn prepare<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    request: LaunchRequest,
    mut log: F,
) -> Result<LaunchPlan>
where
    F: FnMut(String),
{
    dirs.ensure()?;
    let instance = request.instance.clone();
    let game_dir = dirs.game_dir(&instance.id, instance.isolated);
    std::fs::create_dir_all(&game_dir)?;

    // 1. Loader profile (Fabric/Quilt) or plain vanilla id.
    let version_id = match &instance.loader {
        Some(spec) if spec.kind != LoaderKind::Vanilla => {
            crate::loader::install(dirs, http, &instance.mc_version, spec, &mut log).await?
        }
        _ => instance.mc_version.clone(),
    };

    // 2. Merge the inheritance chain.
    log(format!("正在解析版本 {version_id}"));
    let resolved = version::resolve(dirs, http, &version_id).await?;
    log(format!("  主类 {}", resolved.main_class));

    // 3. Pick a runtime. javaVersion.majorVersion in the version JSON is the
    //    authoritative requirement; no hand-maintained mapping table needed.
    let java = if request.dry_run {
        java::select(dirs, resolved.java_major, request.java.as_deref()).await?
    } else {
        crate::runtime::select_or_install(
            dirs,
            http,
            resolved.java_major,
            resolved.java_component.as_deref(),
            request.java.as_deref(),
            &mut log,
        )
        .await?
    };
    if let Some(required) = resolved.java_major {
        if java.major < required {
            log(format!(
                "  警告：Java {} 低于此版本要求的 Java {required}",
                java.major
            ));
        }
    }
    log(format!("  Java {}", java.label()));

    // 4. Collect libraries, natives and the client jar.
    let mut classpath_paths: Vec<PathBuf> = Vec::new();
    let mut tasks: Vec<Task> = Vec::new();
    let mut native_tasks: Vec<(Task, Vec<String>)> = Vec::new();

    let client_jar = dirs.version_jar(&resolved.vanilla_id);
    match &resolved.client {
        Some(client) if !client.url.is_empty() => {
            if !client_jar.is_file() {
                tasks.push(task_for(client, client_jar.clone()));
            }
        }
        _ => {
            if !client_jar.is_file() {
                return Err(Error::msg(format!(
                    "版本 {} 没有客户端 jar，缓存里也没有：{}",
                    resolved.vanilla_id,
                    client_jar.display()
                )));
            }
        }
    }
    // Forge / NeoForge 自己从 libraryDirectory 里找 client-srg / client-extra，
    // 再把原版 jar 塞进 classpath 会多出一个自动模块，触发包冲突。
    // 老版本 Forge（非 bootstraplauncher）仍按原版方式启动。
    let bootstrapped = matches!(
        instance.loader_kind(),
        LoaderKind::Forge | LoaderKind::NeoForge
    ) && resolved.main_class.contains("bootstraplauncher");
    if !bootstrapped {
        classpath_paths.push(client_jar);
    }

    // Log4j configuration declared by the version (argument contains ${path}).
    let logging_path = resolved.logging.as_ref().map(|logging| {
        let file_name = logging
            .file
            .path
            .clone()
            .or_else(|| logging.file.sha1.clone())
            .unwrap_or_else(|| "client.xml".to_string());
        let dest = dirs.assets.join("log_configs").join(file_name);
        (logging.clone(), dest)
    });
    if let Some((logging, dest)) = &logging_path {
        if !logging.file.url.is_empty() && !dest.is_file() {
            tasks.push(task_for(&logging.file, dest.clone()));
        }
    }

    for library in &resolved.libraries {
        if !mojang::rules_allow(library.rules.as_ref()) {
            continue;
        }
        let excludes = library
            .extract
            .as_ref()
            .map(|e| e.exclude.clone())
            .unwrap_or_default();

        if let Some(classifier) = legacy_native_classifier(library) {
            if let Some(artifact) = artifact_for_classifier(library, &classifier) {
                let relative = artifact
                    .path
                    .clone()
                    .unwrap_or_else(|| mojang::maven_path(&format!("{}:{}", library.name, classifier)));
                let dest = dirs.libraries.join(relative);
                let task = task_for(&artifact, dest);
                native_tasks.push((task.clone(), excludes.clone()));
                tasks.push(task);
            }
            continue;
        }

        let Some((artifact, relative)) = library_artifact(library) else {
            continue;
        };
        let dest = dirs.libraries.join(relative);
        let task = task_for(&artifact, dest.clone());

        if is_native_entry(library) {
            native_tasks.push((task.clone(), excludes));
            tasks.push(task);
        } else {
            classpath_paths.push(dest);
            tasks.push(task);
        }
    }

    // 5. Download everything except assets in one pool.
    if !request.dry_run && !tasks.is_empty() {
        log(format!("正在下载 {} 个文件", tasks.len()));
        let downloader = Downloader::new(http.clone(), 8);
        let mut last_pct = -10.0f32;
        downloader
            .run(tasks, |progress: &Progress| {
                let pct = progress.percent();
                if progress.done_files >= progress.total_files || pct - last_pct >= 5.0 {
                    last_pct = pct;
                    log(format!("  {}", progress));
                }
            })
            .await?;
    }

    // 5.5 原版日志配置把 stdout 写成 XML（官方启动器会解析），终端里没法看。
    //     换一份同样内容、但用文本 pattern 的配置，`logs/latest.log` 不受影响。
    let console_log = logging_path
        .as_ref()
        .and_then(|(_, dest)| console_log_config(dest, dirs));

    // 6. Extract natives.
    let natives_dir = dirs.natives.join(&version_id);
    // 26.x 起原生库改成子目录布局（json 直接写 ${natives_directory}/lwjgl 之类），
    // 老版本仍是平铺。两种都铺一份，多花的只是几 MB。
    let split_layout = uses_split_natives(&resolved.jvm_args);
    const NATIVE_SUBDIRS: [&str; 4] = ["java", "lwjgl", "jna", "netty"];
    if !request.dry_run {
        std::fs::create_dir_all(&natives_dir)?;
        for (task, excludes) in &native_tasks {
            if !task.dest.is_file() {
                continue;
            }
            extract_jar(&task.dest, &natives_dir, excludes)?;
            if split_layout {
                for sub in NATIVE_SUBDIRS {
                    let dir = natives_dir.join(sub);
                    std::fs::create_dir_all(&dir)?;
                    extract_jar(&task.dest, &dir, excludes)?;
                }
            }
        }
    }

    // 7. Assets.
    let asset_objects = match &resolved.asset_index {
        Some(index) => ensure_assets(dirs, http, index, request.dry_run, &mut log).await?,
        None => 0,
    };

    // 8. Arguments.
    let classpath = classpath_paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(mojang::classpath_separator());
    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("natives_directory", natives_dir.display().to_string());
    vars.insert("launcher_name", crate::LAUNCHER_NAME.to_string());
    vars.insert("launcher_version", crate::LAUNCHER_VERSION.to_string());
    vars.insert("classpath", classpath);
    vars.insert("classpath_separator", mojang::classpath_separator().to_string());
    vars.insert("library_directory", dirs.libraries.display().to_string());
    vars.insert("version_name", resolved.id.clone());
    vars.insert("version_type", resolved.kind.clone());
    vars.insert("game_directory", game_dir.display().to_string());
    vars.insert("assets_root", dirs.assets.display().to_string());
    vars.insert(
        "assets_index_name",
        resolved
            .asset_index
            .as_ref()
            .map(|a| a.id.clone())
            .unwrap_or_else(|| resolved.id.clone()),
    );
    vars.insert("auth_player_name", request.auth.name.clone());
    vars.insert("auth_uuid", request.auth.uuid.replace('-', ""));
    vars.insert("auth_access_token", request.auth.access_token.clone());
    vars.insert(
        "auth_session",
        format!("token:{}", request.auth.access_token),
    );
    vars.insert("user_type", request.auth.user_type.clone());
    vars.insert("user_properties", request.auth.user_properties.clone());
    vars.insert(
        "clientid",
        request.auth.client_id.clone().unwrap_or_default(),
    );
    vars.insert("auth_xuid", request.auth.xuid.clone().unwrap_or_default());
    vars.insert("resolution_width", "854".to_string());
    vars.insert("resolution_height", "480".to_string());

    let memory = request.memory.clone().unwrap_or_else(|| instance.memory.clone());
    let mut args: Vec<String> = Vec::with_capacity(resolved.jvm_args.len() + 32);
    args.push(format!("-Xms{}", memory.min));
    args.push(format!("-Xmx{}", memory.max));

    if resolved.jvm_args.is_empty() {
        args.push("-Djava.library.path=${natives_directory}".to_string());
        args.push("-cp".to_string());
        args.push("${classpath}".to_string());
    } else {
        for argument in &resolved.jvm_args {
            version::push_argument(argument, &vars, &mut args);
        }
    }
    for extra in instance.jvm_args.iter().chain(request.jvm_args.iter()) {
        args.push(extra.clone());
    }

    if let Some((logging, dest)) = &logging_path {
        let target = console_log.as_ref().unwrap_or(dest);
        vars.insert("path", target.display().to_string());
        args.push(version::substitute(&logging.argument, &vars));
    }

    args.push(resolved.main_class.clone());

    if resolved.game_args.is_empty() {
        if let Some(legacy) = &resolved.minecraft_arguments {
            for token in legacy.split_whitespace() {
                args.push(version::substitute(token, &vars));
            }
        }
    } else {
        for argument in &resolved.game_args {
            version::push_argument(argument, &vars, &mut args);
        }
    }
    for extra in instance.game_args.iter().chain(request.game_args.iter()) {
        args.push(extra.clone());
    }

    Ok(LaunchPlan {
        program: java.path.clone(),
        args,
        cwd: game_dir,
        version_id,
        classpath_entries: classpath_paths.len(),
        native_jars: native_tasks.len(),
        asset_objects,
        java,
    })
}

pub fn spawn(plan: &LaunchPlan) -> Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(&plan.program);
    command
        .args(&plan.args)
        .current_dir(&plan.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command.spawn()?)
}

fn task_for(artifact: &Artifact, dest: PathBuf) -> Task {
    Task::new(&artifact.url, dest)
        .with_sha1(artifact.sha1.clone())
        .with_size(artifact.size)
}

/// 把原版日志配置里的 `LegacyXMLLayout` 换成一行一条的文本 pattern。
fn console_log_config(src: &Path, dirs: &DataDirs) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(src).ok()?;
    if !raw.contains("LegacyXMLLayout") && !raw.contains("<XMLLayout") {
        return None;
    }
    let pattern = r#"[%d{HH:mm:ss}] [%t/%level] %msg{nolookups}%n"#;
    let patched = raw
        .replace(
            "<LegacyXMLLayout />",
            &format!("<PatternLayout pattern=\"{pattern}\" />"),
        )
        .replace(
            "<LegacyXMLLayout/>",
            &format!("<PatternLayout pattern=\"{pattern}\"/>"),
        )
        .replace(
            "<XMLLayout />",
            &format!("<PatternLayout pattern=\"{pattern}\" />"),
        )
        .replace(
            "<XMLLayout/>",
            &format!("<PatternLayout pattern=\"{pattern}\"/>"),
        );
    if patched == raw {
        return None;
    }
    let out = dirs.assets.join("log_configs").join("mcx-console.xml");
    std::fs::write(&out, patched).ok()?;
    Some(out)
}

fn legacy_native_classifier(library: &Library) -> Option<String> {
    let natives = library.natives.as_ref()?;
    natives
        .get(mojang::os_name())
        .map(|classifier| classifier.replace("${arch}", mojang::arch_bits()))
}

fn artifact_for_classifier(library: &Library, classifier: &str) -> Option<Artifact> {
    library
        .downloads
        .as_ref()
        .and_then(|d| d.classifiers.as_ref())
        .and_then(|c| c.get(classifier))
        .cloned()
}

/// Modern versions ship natives as their own library entries, e.g.
/// `org.lwjgl:lwjgl:3.3.3:natives-windows`.
fn is_native_entry(library: &Library) -> bool {
    let parts: Vec<&str> = library.name.split(':').collect();
    matches!(parts.get(3), Some(classifier) if classifier.starts_with("natives"))
}

fn library_artifact(library: &Library) -> Option<(Artifact, String)> {
    if let Some(downloads) = library.downloads.as_ref() {
        if let Some(artifact) = downloads.artifact.as_ref() {
            let relative = artifact
                .path
                .clone()
                .unwrap_or_else(|| mojang::maven_path(&library.name));
            return Some((artifact.clone(), relative));
        }
    }
    if library.natives.is_some() {
        return None;
    }
    // Fabric/Quilt profiles only carry a maven base url + coordinate.
    let base = library
        .url
        .clone()
        .unwrap_or_else(|| mojang::LIBRARIES_URL.to_string());
    let relative = mojang::maven_path(&library.name);
    let artifact = Artifact {
        url: format!("{}/{}", base.trim_end_matches('/'), relative),
        sha1: None,
        size: None,
        path: Some(relative.clone()),
    };
    Some((artifact, relative))
}

/// 26.x 的 jvm 参数把原生库拆进 ${natives_directory}/lwjgl 这类子目录。
fn uses_split_natives(args: &[mojang::Argument]) -> bool {
    args.iter().any(|argument| match argument {
        mojang::Argument::Plain(value) => value.contains("${natives_directory}/"),
        mojang::Argument::Conditional { value, .. } => {
            value.iter().any(|item| item.contains("${natives_directory}/"))
        }
    })
}

fn extract_jar(jar: &Path, dest: &Path, exclude: &[String]) -> Result<()> {
    let file = std::fs::File::open(jar)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = match entry.name() {
            Ok(name) => name.to_string(),
            Err(_) => continue,
        };
        if raw_name.contains("..") {
            continue; // zip-slip guard
        }
        if raw_name.starts_with("META-INF/") {
            continue;
        }
        if exclude
            .iter()
            .any(|pattern| raw_name.starts_with(pattern.trim_end_matches('/')))
        {
            continue;
        }
        if entry.is_dir() {
            continue;
        }
        let out_path = dest.join(raw_name.replace('\\', "/"));
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct AssetIndex {
    #[serde(default)]
    objects: HashMap<String, AssetObject>,
}

#[derive(Deserialize)]
struct AssetObject {
    hash: String,
    #[serde(default)]
    size: u64,
}

async fn ensure_assets<F>(
    dirs: &DataDirs,
    http: &reqwest::Client,
    index: &AssetIndexRef,
    dry_run: bool,
    log: &mut F,
) -> Result<usize>
where
    F: FnMut(String),
{
    let index_path = dirs.assets_indexes().join(format!("{}.json", index.id));
    if !index_path.is_file() {
        log(format!("正在获取资源索引 {}", index.id));
        let downloader = Downloader::new(http.clone(), 2);
        downloader
            .run(
                vec![Task::new(&index.url, &index_path).with_sha1(Some(index.sha1.clone()))],
                |_| {},
            )
            .await?;
    }

    let raw = tokio::fs::read_to_string(&index_path).await?;
    let parsed: AssetIndex = serde_json::from_str(&raw)?;
    let total = parsed.objects.len();

    let mut tasks = Vec::new();
    for object in parsed.objects.values() {
        if object.hash.len() < 2 {
            continue;
        }
        let dest = download::object_path(&dirs.asset_objects(), &object.hash);
        if dest.is_file() {
            continue;
        }
        let url = format!(
            "{}/{}/{}",
            mojang::RESOURCES_URL,
            &object.hash[..2],
            object.hash
        );
        tasks.push(
            Task::new(url, dest)
                .with_sha1(Some(object.hash.clone()))
                .with_size(Some(object.size)),
        );
    }

    if dry_run {
        return Ok(total);
    }
    if !tasks.is_empty() {
        log(format!("正在下载 {} 个资源文件（索引共 {} 个）", tasks.len(), total));
        let downloader = Downloader::new(http.clone(), 16);
        downloader.run(tasks, |_| {}).await?;
    }
    Ok(total)
}

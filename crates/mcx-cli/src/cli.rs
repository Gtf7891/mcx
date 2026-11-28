use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "mcx",
    version,
    about = "Minecraft 启动器：实例管理、加载器安装、离线启动、命令行 + 全屏界面",
    long_about = None,
    disable_help_subcommand = true
)]
pub struct Cli {
    /// 数据目录（默认 %APPDATA%\mcx，可用环境变量 MCX_HOME 覆盖）
    #[arg(long, global = true, env = "MCX_HOME", hide_env = true, value_name = "目录")]
    pub home: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// 查看 Minecraft 版本
    Version {
        #[command(subcommand)]
        command: VersionCommand,
    },
    /// 创建、查看、启动实例
    Instance {
        #[command(subcommand)]
        command: InstanceCommand,
    },
    /// 列出本机 Java 运行时
    Java {
        #[command(subcommand)]
        command: Option<JavaCommand>,
    },
    /// 下载游戏版本、模组、资源包、光影、数据包、整合包
    Download {
        #[command(subcommand)]
        command: DownloadCommand,
    },
    /// 管理实例里的存档（列出、下载、导出、导入、删除）
    World {
        #[command(subcommand)]
        command: WorldCommand,
    },
    /// 查看和修改全局设置（内存、Java、玩家名、翻译、动画）
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// 打开全屏终端界面
    Tui,
    /// 用微软账号登录（正版）
    Login {
        /// 自定义 Azure 客户端 ID（一般不用填）
        #[arg(long)]
        client_id: Option<String>,
    },
    /// 退出微软账号，回到离线模式
    Logout,
    /// 打开图形界面（本地网页窗口，和命令行共用配置）
    Gui {
        /// 端口，占用时自动往后找
        #[arg(long, default_value_t = 8686, hide_default_value = true)]
        port: u16,
        /// 只启动服务，不自动开浏览器
        #[arg(long)]
        no_open: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum VersionCommand {    /// 列出可用版本
    List {
        /// 显示条数（默认 20）
        #[arg(long, default_value_t = 20, hide_default_value = true)]
        limit: usize,
        /// 关键词过滤，例如 1.21
        #[arg(long)]
        filter: Option<String>,
        /// 不限制条数
        #[arg(long)]
        all: bool,
    },
    /// 查看单个版本详情
    Info {
        /// 版本号，例如 1.21.8
        id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum DownloadCommand {
    /// 在 Modrinth 上搜索模组 / 数据包 / 资源包 / 光影 / 整合包
    Search {
        /// 关键词；留空则按下载量排序
        #[arg(default_value = "")]
        query: String,
        /// 内容类型：mod / datapack / resourcepack / shader / modpack
        #[arg(long = "type", default_value = "mod", hide_default_value = true)]
        kind: String,
        /// 按加载器过滤（仅模组），例如 fabric
        #[arg(long)]
        loader: Option<String>,
        /// 按 Minecraft 版本过滤，例如 1.21.8
        #[arg(long = "mc")]
        mc: Option<String>,
        /// 显示条数（默认 15）
        #[arg(long, default_value_t = 15, hide_default_value = true)]
        limit: usize,
        /// 以 JSON 输出
        #[arg(long)]
        json: bool,
        /// 附带中文翻译（联网；界面里也能用 T 键切换）
        #[arg(long)]
        translate: bool,
    },
    /// 下载并安装到实例的游戏目录（自动带上必装依赖）
    Install {
        /// Modrinth 项目 slug 或 ID，例如 sodium
        project: String,
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
        /// 内容类型：mod / resourcepack / shader / datapack
        #[arg(long = "type", default_value = "mod", hide_default_value = true)]
        kind: String,
        /// 数据包装进哪个世界（默认用最新的存档）
        #[arg(long)]
        world: Option<String>,
        /// 指定版本号（默认最新）
        #[arg(long)]
        version: Option<String>,
    },
    /// 安装整合包：新建实例并铺开 mods / 配置 / 覆盖文件
    Modpack {
        /// Modrinth 项目 slug 或 ID，例如 fabulously-optimized
        project: String,
        /// 新实例的名字（默认用整合包自带的名字）
        #[arg(long)]
        name: Option<String>,
        /// 指定整合包版本号（默认最新）
        #[arg(long = "version")]
        version: Option<String>,
    },
    /// 列出某个项目的可用版本（装之前先看看）
    Versions {
        /// Modrinth 项目 slug 或 ID
        project: String,
        /// 内容类型：mod / datapack / resourcepack / shader / modpack
        #[arg(long = "type", default_value = "mod", hide_default_value = true)]
        kind: String,
        /// 只看某个 Minecraft 版本
        #[arg(long = "mc")]
        mc: Option<String>,
        /// 显示条数（默认 15）
        #[arg(long, default_value_t = 15, hide_default_value = true)]
        limit: usize,
    },
    /// 下载一个 Minecraft 版本：建实例并拉齐 jar / 依赖 / 资源
    Version {
        /// 版本号，例如 1.21.8
        mc: String,
        /// 实例名称（默认用版本号）
        #[arg(long)]
        name: Option<String>,
        /// 加载器：vanilla / fabric / quilt
        #[arg(long, default_value = "vanilla", hide_default_value = true)]
        loader: String,
        /// 加载器版本（默认最新）
        #[arg(long, default_value = "latest", hide_default_value = true)]
        build: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum WorldCommand {
    /// 列出实例里的存档
    List {
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
    },
    /// 从网址或本地 zip 下载一个世界并导入
    Download {
        /// zip 网址（http/https）或本地 zip 路径
        source: String,
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
        /// 导入后的世界名（默认用压缩包里的名字）
        #[arg(long)]
        name: Option<String>,
    },
    /// 把存档打包成 zip
    Export {
        /// 存档名
        world: String,
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
        /// 输出路径（默认放进 <数据目录>/backups）
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 从 zip 导入存档
    Import {
        /// zip 路径
        archive: PathBuf,
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
    },
    /// 删除存档
    Delete {
        /// 存档名
        world: String,
        /// 实例名称或 ID（只有一个实例时可省略）
        #[arg(long)]
        instance: Option<String>,
        /// 跳过确认
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    /// 查看全局设置
    Show {
        /// 以 JSON 输出
        #[arg(long)]
        json: bool,
    },
    /// 修改全局设置（改完立刻写盘，界面里同步生效）
    Set {
        /// 自动内存：on / off
        #[arg(long)]
        auto_memory: Option<String>,
        /// 全局内存上限，例如 8G / 6144M
        #[arg(long)]
        memory: Option<String>,
        /// 全局内存下限
        #[arg(long)]
        min_memory: Option<String>,
        /// 全局 Java 路径，auto 表示自动查找
        #[arg(long)]
        java: Option<String>,
        /// 全局玩家名（离线登录）
        #[arg(long)]
        player: Option<String>,
        /// 搜索结果翻译：off / online / local（本机 Ollama）
        #[arg(long)]
        translate: Option<String>,
        /// 本地翻译接口，例如 http://127.0.0.1:11434
        #[arg(long)]
        translate_endpoint: Option<String>,
        /// 本地翻译模型，例如 qwen2.5:0.5b
        #[arg(long)]
        translate_model: Option<String>,
        /// 列表动画：on / off
        #[arg(long)]
        animation: Option<String>,
        /// 下载源：auto（官方优先，失败切镜像）/ official / mirror
        #[arg(long)]
        source: Option<String>,
        /// 微软登录客户端 ID（一般不用改）
        #[arg(long)]
        ms_client_id: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum JavaCommand {
    /// 列出探测到的 Java
    List,
    /// 下载 Mojang 托管的 Java 运行时
    Install {
        /// 组件名，例如 java-runtime-delta；留空按大版本自动选
        component: Option<String>,
        /// 需要的大版本，例如 21
        #[arg(long, default_value_t = 21)]
        major: u32,
    },
}

#[derive(Subcommand, Debug)]
pub enum InstanceCommand {
    /// 新建实例
    Create {
        /// 实例名称
        name: String,
        /// Minecraft 版本，例如 1.21.8
        #[arg(long = "mc", value_name = "版本")]
        mc: String,
        /// 加载器：vanilla / fabric / quilt / forge / neoforge（默认 vanilla）
        #[arg(long, default_value = "vanilla", hide_default_value = true)]
        loader: String,
        /// 加载器版本（默认最新）
        #[arg(long, default_value = "latest", hide_default_value = true)]
        build: String,
        /// 与其他实例共用游戏目录（默认各自独立）
        #[arg(long)]
        shared: bool,
        /// 最大内存，例如 4G（默认 4G）
        #[arg(long, default_value = "4G", hide_default_value = true)]
        memory: String,
        /// 初始内存，例如 1G（默认 1G）
        #[arg(long, default_value = "1G", hide_default_value = true)]
        min_memory: String,
    },
    /// 列出全部实例
    List,
    /// 查看实例详情
    Show { name: String },
    /// 删除实例及其游戏目录
    Delete {
        name: String,
        /// 跳过确认
        #[arg(long)]
        yes: bool,
    },
    /// 修改实例设置（内存、Java、隔离方式、启动参数）
    Set {
        /// 实例名称或 ID
        name: String,
        /// 最大内存，例如 6G
        #[arg(long)]
        memory: Option<String>,
        /// 初始内存，例如 2G
        #[arg(long = "min-memory")]
        min_memory: Option<String>,
        /// 指定 Java 路径（传 auto 清除）
        #[arg(long)]
        java: Option<String>,
        /// 追加一条 JVM 参数，可重复
        #[arg(long = "jvm-arg", allow_hyphen_values = true)]
        jvm_arg: Vec<String>,
        /// 追加一条游戏参数，可重复
        #[arg(long = "game-arg", allow_hyphen_values = true)]
        game_arg: Vec<String>,
        /// 离线模式玩家名（传 auto 清除）
        #[arg(long)]
        player: Option<String>,
        /// 清空已保存的 JVM / 游戏参数
        #[arg(long)]
        clear_args: bool,
        /// 是否使用独立目录，例如 false
        #[arg(long)]
        isolated: Option<bool>,
    },
    /// 生成启动命令并开始游戏
    Launch {
        /// 实例名称或 ID
        name: String,
        /// 离线玩家名
        #[arg(long)]
        player: Option<String>,
        /// 指定 Java 路径
        #[arg(long)]
        java: Option<PathBuf>,
        /// 覆盖最大内存
        #[arg(long)]
        memory: Option<String>,
        /// 只打印命令，不下载不启动
        #[arg(long)]
        dry_run: bool,
        /// 以 JSON 输出启动计划
        #[arg(long)]
        json: bool,
        /// 强制离线模式（即使已登录微软账号）
        #[arg(long)]
        offline: bool,
    },
}

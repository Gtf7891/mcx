# mcx

用 Rust 写的 Minecraft Java 启动器：`clap` 管命令行，`ratatui` 管全屏终端界面，`mcx gui` 起一个本地网页窗口，三者共用同一套核心和同一份 `config.json`。

当前状态：**原版 1.21.8 离线启动已实机验证**（进入主菜单，`Setting user: Tester`、LWJGL 3.3.3、OpenAL 正常），Fabric 加载器安装与继承链已跑通；TUI 与图形界面里点「开始游戏」也已实测能拉起游戏、实时收日志、结束进程。Forge / NeoForge 通过官方 installer 安装，**Forge 1.20.1 已实机启动到游戏窗口**，NeoForge 1.21.1 安装与启动参数解析通过。

```
mcx/
├─ crates/mcx-core      # 启动核心：版本解析、下载校验、natives、参数拼装、实例、Java 探测、Modrinth
└─ crates/mcx-cli        # mcx 可执行文件：clap 子命令 + ratatui TUI + 本地 HTTP/网页 GUI
```

## 快速开始

```bash
cargo build --release
# 数据目录默认是 %APPDATA%\mcx，可用 --home 或 MCX_HOME 覆盖

mcx java                                        # 列出探测到的 Java 运行时
mcx java install --major 21                     # 没有 Java 时下载 Mojang 托管运行时
mcx login                                       # 微软正版登录（不登录就用离线账号）
mcx version list --filter 1.21                  # 查版本
mcx download version 1.21.8 --name 生存 --loader fabric   # 建实例 + 下齐文件
mcx download version 1.20.1 --name Forge生存 --loader forge --build 47.2.0
mcx download search sodium --mc 1.21.8 --loader fabric    # Modrinth 搜索
mcx download install sodium --instance 生存     # 装进 mods/（依赖自动带上）
mcx instance set 生存 --memory 8G --jvm-arg -XX:+UseG1GC # 改设置
mcx instance launch 生存 --player Steve          # 离线账号启动
mcx                                             # 不带子命令 = 进 TUI
mcx gui                                         # 图形界面（浏览器窗口，端口 8686）
```

`--dry-run` 只解析并打印命令行，不下载、不启动，用来排查 classpath 和参数问题最快：

```bash
mcx instance launch "生存" --dry-run --json
```

## 界面

不带子命令（或 `mcx tui`）进入全屏界面。顶部三个分页（`←→` 切换，设置页用 `Tab`），选中行用背景高亮 + 左侧色条 + 加粗来“放大”。

启动页：左边是实例 / 版本列表（每项两行小卡片），右上角是启动后的实时日志（跟着游戏 stdout 滚动），右下是详情和启动按钮。

```
╭──────────────────────────────────────────────────────────────────────────────────────────────────╮
│  mcx   Minecraft    启动    下载    设置                                        ● 就绪  2 个实例 │
╰──────────────────────────────────────────────────────────────────────────────────────────────────╯
╭ 实例 / 版本 · 2 ───────────────────────╮╭ 实时日志 · 运行中 ─────────────────────────────────╮
│  ▌ 原版测试                            ││ › 正在解析版本 1.21.8                              │
│    1.21.8 · 原版  · 独立 · 8G          ││ › 已就绪 · 1.21.8 · Java 21 · 67 个依赖            │
│    生存                                ││ › 游戏进程已启动（PID 1234）                        │
│    1.21.8 · Fabric · 独立 · 8G         ││ › [Render thread/INFO]: Loaded 4273 recipes        │
│                                        │╰────────────────────────────────────────────────────╯
│                                        │╭ 详情 ──────────────────────────────────────────────╮
│                                        ││ 版本   1.21.8 fabric                               │
│                                        ││ 玩家   Steve                                       │
│                                        ││ 内存   2G – 8G                                     │
│                                        ││ 内容   12 个模组 · 2 个世界                        │
│                                        ││                                                    │
│                                        ││   启动游戏   Enter                                 │
╰────────────────────────────────────────╯╰────────────────────────────────────────────────────╯
 ←→ 分页   ↑↓ 选择   Enter 启动   S 结束游戏   R 刷新   Q 退出   数据目录 %APPDATA%\mcx
```

下载页（`1-7` 选分类，`/` 搜索，Enter 安装，`T` 切换翻译）：

```
╭ 下载 ──────────────╮╭ 模组 · 目标 生存 · 翻译开 ───────────────────────────────────────────╮
│  ◆ 游戏版本   1    ││  按 / 搜关键词，留空看热门 · T 翻译                                  │
│  ▣ 整合包     2    ││                                                                    │
│  ◇ 模组       3    ││[X] Sodium            5230万  sodium                                │
│  ◈ 数据包     4    ││    现代渲染优化模组，显著提升帧率并修复图形问题                      │
│  ▤ 资源包     5    ││[ ] Fabric API        8810万  fabric-api                            │
│  ✧ 光影       6    ││    Fabric 模组必需的接口库                                          │
│  ▦ 存档 / 世界 7   ││                                                                    │
╰────────────────────╯╰────────────────────────────────────────────────────────────────────╯
  就绪 · ↑↓ 选实例 · Enter 启动
 ←→ 分页   ↑↓ 选择   Enter 安装   / 搜索   1-7 分类   T 翻译   R 刷新   Q 退出
```

- **游戏版本**：Enter 先弹窗选加载器（原版 / Fabric / Quilt / Forge / NeoForge）和实例名，再拉齐 jar / 依赖 / 资源。
- **整合包**：装 `.mrpack` —— 读 `modrinth.index.json`，自动建实例、按 `files[]` 下载（带 SHA-1、断点续传）、解开 `overrides/`；四种加载器都支持，Forge / NeoForge 会调用官方 installer。
- **模组 / 资源包 / 光影**：Enter 弹窗选「目标实例」和「版本」（默认最新，列表从 Modrinth 拉取）。
- **数据包**：弹窗选目标实例、版本和「目标世界」（默认最新存档），装进 `saves/<世界>/datapacks/`。
- **存档 / 世界**：列出本地存档，Enter 备份为 zip；按 `I` 粘贴世界 zip 链接，弹窗选实例和世界名后下载导入（Modrinth 不托管世界，所以这里不摆假商店）。
- **翻译**：默认关闭；`T` 在「关闭 / 在线 / 本地模型」间循环。在线走 Google 公开接口，本地走本机 Ollama：先 `ollama serve`、确保模型已 pull（默认 `qwen2.5:0.5b`），再 `mcx config set --translate local --translate-endpoint http://127.0.0.1:11434 --translate-model qwen2.5:0.5b`。没开、没网、模型没启动都原样显示。翻译分 3 路并发，翻好的条目逐条替换，不会把界面卡住。若 `ollama list` 是空的，先检查 `OLLAMA_MODELS` 是否指向真正放过模型的目录（默认 `%USERPROFILE%\.ollama\models`）。
- **日志**：启动页按 `F` 在「全部 / 仅问题 / 仅错误」间切换；下载时日志框底部会显示一条实时进度条。

所有下载动作都会先弹一个询问框，把“装到哪 / 装哪个版本”说清楚：

```
        ╔ 安装 · Sodium ════════════════════════╗
        ║  ▌目标实例   ‹ 生存 ›                  ║
        ║   版本       ‹ 0.7.3+mc1.21.8 ›        ║
        ║                                        ║
        ║  ↑↓ 选项  ←→ 切换  Enter 确定  Esc 取消 ║
        ╚════════════════════════════════════════╝
```

游戏版本这类“新建实例”的安装会多出「加载器」（原版 / Fabric / Quilt）和「实例名」；数据包会多出「目标世界」。

## 图形界面

```bash
mcx gui                 # 起本地服务，并弹出一个无地址栏的独立窗口
mcx gui --port 9000     # 端口被占用会自动往后顺延
mcx gui --no-open       # 只起服务，自己开 http://127.0.0.1:8686
```

不引原生窗口库，`web.rs` 里用 tokio 起一个只监听 `127.0.0.1` 的小 HTTP 服务，页面（`crates/mcx-cli/web/`）被 `include_str!` 编进二进制，所以还是单文件发布。`mcx gui` 会用 Edge 的 app 模式弹出独立窗口（没有地址栏 / 标签页，关掉窗口服务自动退出），找不到 Edge 才退回系统默认浏览器。这样 GUI / TUI / CLI 走的是同一套 `launch::prepare`、`modrinth::install`、`saves::*`，在界面里改的设置和 `mcx config set` 改的是同一份文件。

- **启动页**：左侧实例卡片（选中高亮），双击直接启动；右侧上半是实例详情、「玩家名」输入框（回车保存，主页面就能改）和「开始游戏 / 结束游戏」，下半是实时日志（0.7 秒拉一次增量，彩色分类，自动滚底）。「实例设置」可以单独改内存上下限、自动内存、Java 路径、玩家名和目录隔离，和 `mcx instance set` 写的是同一份 `instance.json`。
- **下载页**：左侧按「Minecraft / 社区资源 / 本地」分组的 7 个分类，顶部大搜索框，下面排序（综合 / 下载量 / 最近更新）、版本、标签筛选；结果卡片带图标、作者、标签、下载量、更新时间和来源。点条目从右边滑出抽屉：先选版本，再选「装到哪个实例」，数据包多一个「装进哪个世界」；整合包则是填新实例名。
- **游戏版本**：点条目弹窗选加载器（原版 / Fabric / Quilt / Forge / NeoForge）和实例名，建实例并拉齐 jar / 依赖 / 资源，正式版排前面、快照在后。
- **账号**：在命令行执行 `mcx login` 完成微软登录后，TUI / 图形界面启动时自动使用正版账号；`mcx logout` 回到离线模式。
- **设置页**：滑块调内存上限 / 初始堆（跟物理内存算上限），开关自动分配、列表动画，结果翻译可选「关闭 / 在线 / 本地模型」并填本地接口和模型名，输入框改玩家名和 Java 路径，分段按钮切下载源 —— 改完即时 POST 保存，页面不刷新。
- **长任务互斥**：下载 / 安装同一时间只跑一个，顶栏显示黄色转圈和任务名，日志里是 `[####      ] 40%` 的进度条。

安全性：只绑 `127.0.0.1`，请求头 `Host` 不是本机就丢弃（挡 DNS rebinding），没有跨域写接口，也没有把任何密钥放到页面里。

## 下载源与容错

一条下载管线，所有东西（版本 json、libraries、assets、加载器、Modrinth 文件）都走它：

- **多源**：Mojang / Fabric / Quilt / Forge / NeoForge 的地址会同时生成一份 BMCLAPI 镜像地址（`libraries.minecraft.net`、Forge / NeoForge maven → `bmclapi2.bangbang93.com/maven`、assets → `/assets`、piston-meta / piston-data → 同路径、fabric meta → `/fabric-meta`）。下载失败自动换下一个源，每个源最多 3 次。
- **断点续传**：下到一半的 `.part` 文件用 `Range` 继续，慢盘 / 大文件不用从头再来；45 秒没有任何数据就判定卡死，保留进度换源重试。临时文件名保留完整原名（`java.exe.part`），避免 `java.exe` / `java.dll` 同时下载时互相覆盖。
- **失败隔离**：单个文件彻底失败不会中断整批，最后统一列出失败清单。整合包安装时遇到这种文件，仍然会把其余文件和 `overrides/` 装完。
- **源策略**：`--source auto`（默认，国内 BMCLAPI 镜像优先、失败回官方）/ `official`（只用官方）/ `mirror`（只用镜像），界面上在「设置 → 下载源」里切换。
- **下载进度**：日志里是实时的字节级进度条 `[############        ] 62% 29/46`（每 5% 一行）；单文件失败会重试 4 次，`.part` 断点续传，坏的单个文件不会拖垮整批。

设置页所有项都能就地改，改完立即写 `config.json`，右侧同时给出等价 CLI —— 界面上没有任何“只能在这里改”的东西。内存上下限、玩家名、Java 路径按 `Enter`（或单击）弹出输入框，直接敲 `8G` / `8192` / `Steve` / `java.exe` 路径；启动页详情里点「玩家」那一行也能直接改名字；开关类按 `Enter` 直接翻转；`Esc` 取消编辑。

```
╭ 全局设置 · 改完立即生效 ─────────────────────╮╭ 命令行等价 ────────────────────────────────╮
│  ▌ 内存分配   自动 · 物理内存 31.6 GB → 15G  ││ 下面这些命令改的是同一份配置：               │
│      按物理内存自动分配（一半，2–16G）        ││ mcx config set --auto-memory on              │
│    内存上限   8G          Enter 改           ││ mcx config set --memory 8G --min-memory 2G   │
│      所有跟随全局的实例共用的上限              ││ mcx config set --translate online            │
│    内存下限   2G                             ││ mcx instance set 生存 --memory 6G            │
│    玩家名     Steve                         ││                                              │
│    结果翻译   在线翻译                        ││ 配置文件  %APPDATA%\mcx\config.json          │
╰─────────────────────────────────────────────╯╰──────────────────────────────────────────────╯
 Tab 分页   ↑↓ 选择   Enter 编辑/切换   ←→ 开关   R 刷新   Q 退出
```

交互与手感：

- **流畅滚动**：列表维护一个浮点滚动偏移，每帧向目标插值（约 30fps），跨页时内容从右侧滑入；`config set --animation off` 可退回直接跳转（弱终端 / SSH）。
- **选中“放大”**：终端没法缩放字符，所以用视觉分量做层级 —— 左侧 `▌` 色条、加粗、亮背景、切换瞬间闪一档，再配合上下留白。
- **鼠标**：点击分页、分类、列表项、启动按钮；滚轮上下选择；双击（或点已选中项）执行安装 / 启动。
- 右上角转圈表示正在搜索 / 下载 / 启动；日志按内容上色（错误红、退出黄、完成绿）；中文列宽按终端显示宽度（CJK 占两列）对齐；路径从左侧省略保留尾部。

## 命令

| 命令 | 说明 |
| --- | --- |
| `mcx version list [--limit N] [--filter 1.21] [--all]` | Mojang 版本清单 |
| `mcx version info <id>` | 单个版本的 mainClass / Java 要求 / 资源索引 |
| `mcx instance create <name> --mc <ver> [--loader vanilla\|fabric\|quilt\|forge\|neoforge] [--build latest] [--shared]` | 建实例，默认隔离目录 |
| `mcx instance list` / `show` / `delete` | 实例管理 |
| `mcx instance launch <name> [--player] [--java] [--memory] [--offline] [--dry-run] [--json]` | 构建命令行并启动（有微软账号时自动用正版，`--offline` 强制离线） |
| `mcx instance set <name> [--memory 6G] [--min-memory 2G] [--java 路径] [--player Steve] [--jvm-arg ...] [--game-arg ...] [--isolated false] [--clear-args]` | 改实例设置 |
| `mcx download search <关键词> [--type mod\|datapack\|resourcepack\|shader\|modpack] [--loader fabric] [--mc 1.21.8] [--limit 15] [--translate] [--json]` | Modrinth 搜索（`--translate` 附带中文） |
| `mcx download versions <slug> [--type ...] [--mc 1.21.8] [--limit 15]` | 列出项目版本（装之前先看看） |
| `mcx download install <slug> [--instance 名字] [--type ...] [--world 世界] [--version ...]` | 装进实例的 mods / resourcepacks / shaderpacks / 存档的 datapacks，必装依赖一起带上 |
| `mcx download modpack <slug> [--version 10.4.0] [--name 实例名]` | 安装 `.mrpack` 整合包：建实例、下文件、解 overrides |
| `mcx download version <版本> [--name 实例名] [--loader fabric]` | 建实例并拉齐 jar、依赖、资源 |
| `mcx world list [--instance]` | 列出存档（大小 / 最后修改） |
| `mcx world download <zip 链接或路径> [--instance] [--name]` | 下载并导入世界 |
| `mcx world export <世界> [--out x.zip]` / `import <zip>` / `delete <世界> [--yes]` | 导出 / 导入 / 删除存档 |
| `mcx config show [--json]` / `set [--auto-memory on] [--memory 8G] [--min-memory 2G] [--java 路径] [--player Steve] [--translate off\|online\|local] [--translate-endpoint http://127.0.0.1:11434] [--translate-model qwen2.5:0.5b] [--animation off] [--source auto\|official\|mirror] [--ms-client-id ...]` | 全局设置（和界面设置页同一份 config.json） |
| `mcx java` / `mcx java list` | 探测本机 Java |
| `mcx java install [组件] [--major 21]` | 下载 Mojang 托管运行时到 `<数据目录>/java` |
| `mcx login [--client-id ...]` / `mcx logout` | 微软正版登录（device code）/ 退出 |
| `mcx tui` | 全屏终端界面：`←→` 分页，`1-7` 选下载分类，`T` 翻译，`F` 过滤日志，设置页 Enter 就地编辑，`S` 结束游戏 |
| `mcx gui [--port 8686] [--no-open]` | 图形界面：本地网页窗口，和 CLI / TUI 共用配置与核心 |

## 数据布局

```
%APPDATA%\mcx\
  instances\<id>\instance.json        # 实例规格
  instances\<id>\game\                # 隔离实例的游戏目录（mods/ saves/ ...）
  minecraft\                          # --shared 实例共用的游戏目录
  versions\<id>\<id>.json|.jar        # 版本 JSON 与客户端 jar（加载器用 inheritsFrom）
  libraries\                          # Maven 布局
  assets\indexes|objects|log_configs
  natives\<version>\
  java\                               # Mojang 托管运行时（mcx java install / 启动时自动补）
  auth.json                           # 当前账号（refresh token 在系统钥匙串）
```

**隔离的本质就是 `game_dir` 的一条分支**（`DataDirs::game_dir`）。下载目录、启动目录、将来 Modrinth 内容落盘目录都从它推导，不存在第二处“是否隔离”的判断。

## 设计决策（与原方案不同的地方，及原因）

**1. 核心没有依赖 `minecraft-java-rs-core`，而是自己实现的。**
核查结果：那个 crate 停在 0.4.1、累计下载 761、docs.rs 文档覆盖 35.63%、README 自己推荐用 git 依赖（未发正式版）。把「下载 + 校验 + 加载器 + Java」全压上去，API 一动整个项目跟着改。
现在 `mcx-core` 是自洽实现（15 个文件、约 2.9k 行），好处是：API 完全可控、可单测、无 git 依赖、离线可审计。
如果以后要换回社区核心，接口收敛在 `launch::prepare()` 一个入口（输入 `LaunchRequest`，输出 `LaunchPlan`），换实现只动一层。

**2. Java 版本不维护映射表。**
Mojang 的 version JSON 自带 `javaVersion.majorVersion`（1.21.8 是 21），直接读。`mcx java` 探测本机所有运行时后，选「≥ 要求的最小值」，不匹配就报错而不是让游戏启动后神秘崩溃。

**3. 一条下载管线。**
版本 jar、libraries、natives、assets、asset index 全部走同一个 `Downloader`（并发 + SHA-1 校验 + `.part` 原子落盘 + 已存在则跳过）。Modrinth 的模组 / 资源包 / 光影也只是往这条管线里塞一个 `Task`，没有第二套下载代码。

**3.5 Modrinth 直接用 HTTP API，没有引入客户端库。**
搜索、版本列表、文件下载三个接口，`modrinth.rs` 里约 200 行就够，还能自己控制 facets 和依赖展开。装模组时会顺着 `dependencies` 里 `required` 的项递归装（最多 12 个），和 PCL 装了模组顺手补依赖是一个意思。

**4. `panic = "abort"` 没开。**
启动器需要 `Drop` 清理子进程和临时文件，abort 会在 panic 时跳过析构，留下孤儿游戏进程。

**5. 加载器用 profile 继承，不复制客户端。**
Fabric/Quilt 走官方 meta 的 `profile/json`，落盘成带 `inheritsFrom` 的版本文件，所以 vanilla 的 jar / assets / libraries 全实例共享。
Forge/NeoForge 官方只给 installer（还要跑一堆处理器），所以直接调用 installer 并把 libraries / versions 写进同一个数据目录，再走同一套继承解析。安装前会先用多源下载器把 installer 依赖铺好，国内连不上 `maven.neoforged.net` 时也能装完。

**6. “游戏已在运行”分成两个状态。**
之前界面用一个 `busy` 标志同时表示「后台在搜/在下」和「游戏在跑」，任何下载结束前按 Enter 都会误判成已在运行 —— 这是「TUI 里根本启动不了」的根因。现在 `launching`（正在准备）和 `running`（`Msg::Started(pid)` 之后才置位）分开，`S` / 「结束游戏」会 `taskkill /T /F` 整棵进程树。

**7. 控制台日志用文本 layout。**
原版 1.21.8 的 `log4j2.xml` 默认是 `LegacyXMLLayout`，接过来就是满屏 `<Event …>`。启动时在 `<assets>/log_configs/mcx-console.xml` 写一份 `PatternLayout` 配置并放进 `-Dlog4j.configurationFile`，游戏自己的 `logs/latest.log` 不受影响。

**8. Java 不再只依赖本机安装。**
版本 json 里的 `javaVersion.component` 直接决定下载哪个 Mojang 运行时（例如 `java-runtime-delta`）；本机找不到合适版本时自动补到 `<数据目录>/java`，也可以 `mcx java install --major 21` 手动装。

**9. 微软登录不落明文 refresh token。**
device code 流程换到的 refresh token 存进系统钥匙串（Windows Credential Manager），`auth.json` 里只有短期 access token 和档案信息；启动时过期会自动续。

## 已验证 / 未完成

已验证：
- 原版 1.21.8 离线启动到主菜单（隔离实例目录，Java 21 自动匹配，4273 个资产 + 60 条 classpath + 25 个 native jar）
- TUI / 图形界面点「开始游戏」实测拉起真实游戏窗口（PID 存活、1.5 GB 内存、日志一路滚到 `Sound engine started`），「结束游戏」把进程树杀掉后状态立即回到「就绪」
- Fabric 0.20.1 profile 安装、继承链合并、ASM 版本被 child 覆盖（9.6 → 9.10.1）
- Modrinth 搜索 + 安装实测：Sodium `0.7.3+mc1.21.8` 装进 `mods/`；Fresh Animations `v1.11.2` 资源包装进 `resourcepacks/`（742 KB，SHA-1 校验通过）
- 数据包：VeinMiner 装进 `saves/测试世界/datapacks/`（640 KB，SHA-1 通过）
- 世界：`world download <zip>` 导入（中文世界名）、`export` 备份、`import` 还原、`delete` 全部实测
- `.mrpack` 整合包：Fabulously Optimized 10.4.0 全流程实测 —— 46 个文件 + 62 个 overrides，自动建 1.21.8 Fabric 实例，`launch --dry-run` 解析到 fabric-loader 0.19.3 / 67 条 classpath / 4273 个资产；下载失败会重试、续传并列出失败文件
- `instance set` 改内存 / JVM 参数后再 dry-run，命令行里出现 `-Xmx8G -Xms2G -XX:+UseG1GC`
- 全局设置：`config set --memory 8G --player Steve --translate local --translate-model qwen2.5:0.5b` 后 `config show` / `--json` 一致，界面设置页同一份 `config.json`；翻译服务没启动时自动回原文
- 翻译：在线（Google）与本地（Ollama `/api/generate`）两条路径；本地端点 / 模型名可在 TUI、GUI、CLI 三处改，进程内缓存，失败不影响搜索
- Java 探测：本机 9 个运行时（8 / 17 / 21 / 22 / 25），去重排序正确
- Forge 1.20.1（47.2.0）：官方 installer 安装、libraries 预下载、继承链解析、实机启动到游戏窗口（Render thread 正常加载资源）；NeoForge 1.21.1（21.1.268）安装与 `launch --dry-run` 通过（83 条 classpath）
- 修了两个 Forge 启动问题：安装器中途失败也会写版本 json，改为 `.mcx-installed` 标记才算装完；Forge / NeoForge 不再把原版 client jar 放进 classpath，避免 JPMS 包冲突
- 托管 Java：`mcx java install --major 21` 下载 402 个文件后能正常 `java -version`，启动页也会在缺 Java 时自动补
- 下载临时文件按完整文件名隔离（`java.exe.part`），修复了同名文件互相覆盖导致运行时缺 `java.exe` 的问题
- 单测 36 个：slug、离线 UUID、Maven 路径、Java 版本解析、SHA-1、.part 命名、规则求值、facets 拼装、排序参数、存档导入导出、mrpack 依赖解析（含 Forge）、自动内存、三个分页的渲染快照（含设置输入框和安装弹窗）、GUI 的 URL 解码与请求头解析
- 图形界面：`/api/state`、`/api/logs`、Modrinth 搜索（排序 / 版本 / 标签筛选）/ 版本 / 安装、版本下载、设置读写、实例级设置（内存 / Java / 玩家名 / 隔离目录）、本地翻译、世界备份导入都经浏览器实测；启动 → 日志 → 结束整条链路同 TUI

未完成（按优先级）：
1. **NeoForge 进游戏实机验证**：安装和启动参数已经通了，但第一次启动要等 installer 拆 2 万多个类，还没等到窗口出现
2. **登录入口进界面**：微软登录目前只有 `mcx login`；TUI / GUI 会读取登录状态，但还没有「登录 / 退出」按钮
3. **更多内容源**：CurseForge（要 API key）、中文站的整合包 / 世界列表；现在世界靠 zip 链接，数据包 / 整合包走 Modrinth
4. TUI：日志过滤已有，还缺关键词搜索；整合包安装前还不能在 TUI 里选版本
5. 图形界面：整合包安装前没有「选版本预览」，目前默认最新

## 开发

```bash
cargo check --workspace
cargo test --workspace
cargo run -p mcx-cli -- --help
```

crates.io 直连会超时，`%USERPROFILE%\.cargo\config.toml` 已配 USTC 镜像。

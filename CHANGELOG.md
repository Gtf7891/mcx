# 更新记录

## 1.2.0

### 新增

- Forge / NeoForge 安装：调用官方 installer，预下载依赖，支持 `.mrpack` 里的 Forge / NeoForge 整合包。
- 托管 Java：`mcx java install --major 21`，本机缺 Java 时启动会自动下载 Mojang 运行时。
- 微软正版登录：`mcx login` / `mcx logout`，device code 流程，refresh token 存系统钥匙串。
- TUI：`F` 过滤日志（全部 / 仅问题 / 仅错误），下载时显示图形化进度条。
- GUI：实例级设置（内存、自动内存、Java、玩家名、隔离目录）。
- 下载源新增 Forge / NeoForge maven 和 piston-data 的 BMCLAPI 镜像。

### 修复

- `java.exe` / `java.dll` 共用 `java.part` 导致托管 Java 缺文件。
- Forge 安装中断后版本 json 已存在，被误判为安装完成。
- Forge / NeoForge 把原版客户端 jar 放进 classpath，触发 JPMS 包冲突。
- 断点续传遇到 416 时不会重置 `.part`。
- 大文件 SHA-1 校验整文件读入内存。
- installer 日志写进启动器当前目录。

### 验证

- 原版 1.21.8、Fabric 1.21.8、26.3（Java 25）启动。
- Forge 1.20.1 实机启动到游戏窗口。
- NeoForge 1.21.1 安装与启动参数解析。
- Modrinth 搜索、安装、`.mrpack` 整合包、世界导入导出、翻译、GUI 设置。
- 36 个单元测试通过。

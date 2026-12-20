# etlp

[![CI Rust](https://github.com/PiliPili-Team/etlp/actions/workflows/ci-rust.yml/badge.svg)](https://github.com/PiliPili-Team/etlp/actions/workflows/ci-rust.yml)
[![CI App](https://github.com/PiliPili-Team/etlp/actions/workflows/ci-app.yml/badge.svg)](https://github.com/PiliPili-Team/etlp/actions/workflows/ci-app.yml)
[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)
[![Linux](https://img.shields.io/badge/Linux-FCC624?logo=linux&logoColor=black)](https://github.com/PiliPili-Team/etlp/releases)
[![macOS](https://img.shields.io/badge/macOS-000000?logo=apple&logoColor=white)](https://github.com/PiliPili-Team/etlp/releases)
[![Windows](https://img.shields.io/badge/Windows-0078D4?logo=data:image/svg%2Bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9Ii0yIC0yIDI4IDI4IiBmaWxsPSJ3aGl0ZSI%2BPHBhdGggZD0iTTAgMy40NDkgOS43NSAyLjF2OS40NTFIMG0xMC45NDktOS42MDJMMjQgMHYxMS40SDEwLjk0OU0wIDEyLjZoOS43NXY5LjQ1MUwwIDIwLjY5OU0xMC45NDkgMTIuNkgyNFYyNGwtMTIuOS0xLjgwMSIvPjwvc3ZnPg==&logoColor=white)](https://github.com/PiliPili-Team/etlp/releases)

**etlp** 是一个面向 Emby / Jellyfin 的本地播放器桥接工具（Rust + Tauri）。配合浏览器油猴脚本，在网页点击播放时自动唤起本地播放器直接播放，并处理整季播放列表构建、外挂字幕与章节加载、播放进度回写，以及可选的 **Bangumi** / **Trakt.tv** 观影记录同步。

内置原生桌面图形界面（GUI），播放器路径、多版本与字幕规则、同步授权、网络代理与实时日志均可在界面内可视化配置，无需手动编辑配置文件；安装后配置好播放器路径与配套油猴脚本即可使用，观影记录同步按需启用。同时提供纯命令行（CLI）模式供无界面环境使用。

---

## 功能概览

- **多播放器支持**：支持 **mpv**、IINA、PotPlayer、VLC、MPC-HC、DandanPlay，其中 **mpv** 具备完整的 IPC 交互能力。
- **异步起播与整季播放列表**：点击播放后优先拉起当前集，后台拉取整季列表并异步注入播放器；支持多版本同源匹配与回退。
- **外挂字幕与章节**：通过 mpv IPC 加载当前集全部外挂字幕（保留服务端标题与语言），支持按关键词顺序选轨、跨集跟随手动字幕切换，以及自动注入 Emby 章节。
- **进度回写与断线重连**：可配置完播阈值，支持实时心跳回写；软件关闭或更新重启后可重新连接仍在运行的 mpv IPC 管道继续同步。
- **Bangumi / Trakt 同步**：针对多季拆条目、跨世界观、停播日期偏移、分季编号错位等常见媒体库问题内置多级回退机制。
- **可视化桌面端与低后台占用**：内置原生桌面 GUI，常用选项、规则标签与实时日志均可直接可视化管理；主窗口按需创建，关闭隐藏 60 秒后自动销毁 WebView，后台仅保留常驻 Rust 本地服务（约 7 MB 内存）。

---

## 工作机制与细节说明

### 播放与 mpv 集成

- **起播与列表拉取解耦**：使用 mpv 时，请求到达后先启动当前集，后台并发拉取整季剧集，待初始条目就绪后再经 IPC 注入前后播放列表，避免列表拉取阻塞起播或插入前序集引发的跳集竞态。
- **重启后重连 IPC 管道**：活跃播放会话信息会持久化到本地文件；若中途关闭 etlp 或执行应用内更新重启，重新启动时会检测并重连仍在运行的 mpv IPC 管道，继续执行进度回写与完播同步。
- **心跳与完播控制**：
  - 完播判定阈值默认 `90%`（可在 `1–100%` 间配置）；移除了低于 20 秒不上报的限制，拖回片头 0% 可清空播放进度。
  - 实时心跳按播放中（10s）、暂停中（30s）、连续暂停超过 10 分钟静默三档节流；上报位置上限截断至总时长的 `85%`，避免播放途中触发媒体服务器自身的提前完播标记，最终完播由结束事件接管。
- **防串集与兼容**：按条目身份信息而非单纯的播放列表下标追踪当前剧集，在 mpv 内调整播放顺序、删集或插播外部视频不会误标；启动时禁用 mpv `watch_later`，续播进度统一由服务端管理；适配 mpv 0.38+ IPC 格式及 Windows 全屏窗口行为。

### 多版本播放列表拼接

同一剧集包含多个版本（如不同压制组、字幕组或分辨率）时，etlp 会尽量锁定与当前播放集一致的版本并保持播放列表完整：

1. 自动探测服务端是否支持 `AlternateMediaSources` 折叠返回并按站点缓存（不支持时写入 600 秒负缓存以减少重复请求）。
2. 版本筛选按以下顺序逐级回退：**当前源 ID / 路径精确匹配 → 跨路径剧集命名模板正则（支持 `SxxExx`、`Exx`、`EPxx`、中文`第xx话/集/期`）→ Raw 原档衍生匹配 → 版本指纹正则匹配 → 偏好关键词列表兜底**（配置中提供了常用的默认匹配规则，也可按需自定义）。
3. 针对远程 `.strm` 与严格校验服务端：优先使用外部非 HLS 直链（避免落回浏览器 HLS 转码导致内封 ASS 字幕丢失）；为播放列表中其余每集分配独立 `PlaySessionId`（避免严格服务端返回 `403`）；支持 302 重定向预解析与缓存。

### 外挂字幕与章节

- **全量挂载**：切集触发 `file-loaded` 时通过 mpv IPC `sub-add` 挂载当前集全部外挂字幕，并保留 Emby 返回的字幕标题与语言标签。
- **多级关键词选轨**：当多条字幕命中同一优先级关键词时，会继续比较后续命中的次级关键词以确定顺序。
- **跨集跟随**：监听 mpv `sid` 变化，播放中手动切换外挂字幕、切至内封字幕或关闭字幕后，切入下一集会自动按匹配规则延续上集的选择。
- **章节注入**：自动拉取并注入 Emby 片头/片尾及常规章节，提供 `fallback`（无内嵌章节时注入）、`override`（覆盖）与 `off` 三种模式。

### Bangumi 同步

针对刮削元数据误差、多季拆条目与日期偏移，同步按以下链路逐级回退：

- **条目定位**：优先使用用户手动配置的 `subject_map`（支持整季、区间与集号偏移，兼容剧集/单集双级 ID），不直接依赖媒体服务器刮削器填入的 Bangumi ID；通过流派过滤（缺失时调用 TMDB 补全，已内置公开只读 Key，亦可填入个人 Key 覆盖）避免非动画条目误匹配。
- **三级搜索与双源日期**：融合媒体服标题与 TMDB 东亚（`JP / CN / TW / HK`）别名，过滤无评分的未播企划同时放行已开播新番，依次按 **`±2 天` → `±15 天`（高相似度要求）→ 无日期限制纯文本 v0 搜索** 尝试；支持配置优先使用 Emby 或 TMDB 播出日期并在未命中时自动切换另一方重试；电影条目跳过单集播出日校验。
- **多季与跨世界观图谱回退**：沿 `前传 / 续集`（末端包含 `不同演绎`）关系遍历系列条目；仍未命中时按序扩展 `不同世界观` 与 `相同世界观` 查找，并按开播日期超前 30 天的因果条件剪枝未播条目。
- **单集消歧与补标**：同日多集依次按精确 `sort`、季内集号、本地同日序号（排除总集篇/SP）与批次防冲突规则定位；内置 `±1` 集跨周漂移保护以应对停播顺延导致的日期错位；连播退出时按剧集预聚合，使用 `PATCH`（每批最多 100 集）批量补标，确认存在待标集后才更新收藏状态（默认私密收藏，不覆盖手动标记的“抛弃”）；当前集未达完播阈值时仍会补标此前已看完的剧集，支持全集看完后自动设为“看过”、单次运行去重与节流，Token 失效时自动提醒重新生成。

### Trakt 同步

- 默认使用 Device Code 设备码授权（同时保留 `/trakt_auth` 回调路由），Token 过期自动续期。
- 同步时优先按单集 Provider ID（TMDB / IMDB / TVDB）提交以避开分季编号差异；若 Trakt 缺少单集外部 ID 返回 `404` 或 `not_found`，自动回退至 `剧集 ID + 季/集号` 重试一次；未达完播阈值时通过 `scrobble/stop` 保存续播进度。

### 桌面端体验

- **开箱即用的可视化管理**：播放器选择、多版本偏好与字幕优先级（标签式增删）、Bangumi / Trakt 授权与映射、代理网络、配置备份恢复及实时脱敏日志均集成在桌面界面内，无需手动编写 TOML 配置。
- **60 秒空闲销毁 WebView**：关闭窗口隐藏到托盘满 60 秒后自动销毁前端 WebView 释放内存与 GPU 占用，后台仅保留常驻 Rust 服务（约 7 MB）；60 秒内重开可立即显示，静默开机启动不创建 WebView。
- **外观、热生效与更新**：内置 12 套深色配色与多语言界面；代理、TLS 校验、下载限速与日志脱敏开关修改后即时生效；支持 `Stable` / `Nightly` 双通道应用内更新。

---

## 快速开始

### 1. 下载并启动 etlp

前往 [Releases](https://github.com/PiliPili-Team/etlp/releases) 下载对应平台版本：

- **Windows 便携版**：下载 `.zip` 解压至非系统盘目录，运行 `Genshin.exe`
- **Windows 安装版**：运行 `.msi` 或 `.exe` 安装程序
- **macOS**：打开 `.dmg` 将应用拖入 `Applications`
- **Linux / 无头环境**：下载 CLI 压缩包解压运行 `etlp`

程序启动后默认监听 `http://127.0.0.1:58000`。

<details>
<summary>首次运行提示（未签名构建）与 Windows 便携版权限说明</summary>

发布包未使用商业代码签名证书，首次启动可能出现系统安全提示：

- **macOS 提示“已损坏，无法打开”**：移除下载隔离属性后重新打开：
  ```bash
  sudo xattr -dr com.apple.quarantine /Applications/Genshin.app
  ```
- **Windows SmartScreen / 防火墙**：SmartScreen 选择「更多信息 → 仍要运行」；防火墙选择「允许访问」。
- **Windows 便携版目录权限**：便携版默认将 `config/` 与 `data/` 写入程序同级目录。若放置在 `C:\Program Files\` 等受保护路径，首次启动会检测权限并提示 UAC 提权；取消提权后会自动回退到 `%APPDATA%\etlp` 与 `%LOCALAPPDATA%\etlp`。建议解压至非系统盘或用户目录中运行。

</details>

### 2. 配置本地播放器路径

打开 etlp 客户端，进入 **「播放器」** 页面：

1. 选择播放器类型（默认 `mpv`）。
2. 选择或填写本机播放器可执行文件路径（例如 `D:\mpv\mpv.exe` 或 `/opt/homebrew/bin/mpv`）。

其余常用参数均已包含默认配置，完成后即可进入下一步。

### 3. 安装浏览器油猴脚本

网页端通过油猴脚本拦截播放动作并转发给本地 etlp 服务：

1. **安装扩展**：在浏览器安装 [Tampermonkey](https://www.tampermonkey.net/) 或 [Violentmonkey](https://violentmonkey.github.io/)。
   > 新版 Chrome / Edge 需在扩展管理页打开 **「开发人员模式」**，并在扩展详情中启用 **「允许用户脚本」**。
2. **安装脚本**：打开 [Greasy Fork · etlp](https://greasyfork.org/zh-CN/scripts/584775-etlp) 点击安装。
   - 默认连接 `http://127.0.0.1:58000`（如修改了本地端口，请在脚本中同步调整）。
   - 兼容标准 Emby / Jellyfin、非 `/emby` 路径及无 `ApiClient` 的第三方 SPA 前端。
3. **开始播放**：刷新 Emby / Jellyfin 网页，点击播放按钮即可唤起本地播放器。

### 4. 配置观影同步（可选）

#### Bangumi

1. 访问 [Bangumi Access Token 页面](https://next.bgm.tv/demo/access-token) 生成个人访问令牌。
2. 在客户端 **「Bangumi」** 页面填入 `Access Token`，并在 **「生效域名 (`enable_host`)」** 中填写站点域名关键词（填 `.` 表示对所有站点生效）。
3. TMDB 元数据兜底已内置公开只读 Key，通常无需额外配置。

#### Trakt.tv

Trakt 同步默认使用 **Device Code 设备码授权**（不依赖回调地址），在客户端 **「Trakt」** 页面填入 OAuth 应用的 `Client ID` 与 `Client Secret` 即可，凭据可通过以下任一方式获取：

- **复用兼容公共凭据**：由于设备码授权不校验应用注册的 `Redirect uri`，可直接填入其他开源或公共项目的 Trakt 应用 `Client ID` 与 `Client Secret`。
- **自行创建应用**：登录 [Trakt OAuth Applications](https://trakt.tv/oauth/applications) 新建应用，表单必填的 `Redirect uri` 填入 `http://localhost:58000/trakt_auth`（如修改了监听端口请对应调整），保存后复制应用 ID 与密钥填入客户端。

填写完成后，点击 Trakt 页面右上角的 **「刷新授权」**（CLI 运行 `./etlp trakt-auth`），在自动打开的 Trakt 网页中确认即可完成登录。

---

## 播放器与平台支持

| 播放器 | 支持平台 | 播放列表 | 进度回写 | 说明 |
| --- | --- | :---: | :---: | --- |
| **mpv** | Windows / macOS / Linux | ✅ 异步注入 | ✅ 实时心跳 + IPC 重连 | 支持全量外挂字幕、切集跟随字幕、Emby 章节等全部特性 |
| **IINA** | macOS | ✅ | ✅ 实时心跳 | 基于 mpv 内核 |
| **PotPlayer** | Windows | ✅ | 退出回写 | 支持标题美化 |
| **VLC** | Windows / macOS / Linux | ✅ | 退出回写 | 跨平台支持 |
| **MPC-HC / DandanPlay** | Windows | 单集 | 退出回写 | 本地播放 / 弹弹play 支持 |

> [!TIP]
> Emby 为主要适配目标；Jellyfin 基础播放与进度回写可用，部分服务端特性仍处于实验性支持阶段。

---

## 界面预览

桌面端采用无边框暗色界面，支持 12 套深色配色与多语言切换（点击缩略图查看大图）：

<table>
  <tr>
    <td align="center" width="33%"><a href="assets/images/01.png"><img src="assets/images/01.png" width="260" alt="概览"/></a><br/><sub><b>概览</b> · 本地服务状态</sub></td>
    <td align="center" width="33%"><a href="assets/images/02.png"><img src="assets/images/02.png" width="260" alt="播放器"/></a><br/><sub><b>播放器</b> · 类型、路径与启动参数</sub></td>
    <td align="center" width="33%"><a href="assets/images/03.png"><img src="assets/images/03.png" width="260" alt="版本偏好"/></a><br/><sub><b>版本偏好</b> · 多版本与字幕匹配</sub></td>
  </tr>
  <tr>
    <td align="center" width="33%"><a href="assets/images/04.png"><img src="assets/images/04.png" width="260" alt="Bangumi"/></a><br/><sub><b>Bangumi</b> · 追番同步与映射</sub></td>
    <td align="center" width="33%"><a href="assets/images/05.png"><img src="assets/images/05.png" width="260" alt="Trakt"/></a><br/><sub><b>Trakt</b> · OAuth 授权与同步</sub></td>
    <td align="center" width="33%"><a href="assets/images/06.png"><img src="assets/images/06.png" width="260" alt="日志"/></a><br/><sub><b>日志</b> · 实时日志与脱敏</sub></td>
  </tr>
  <tr>
    <td align="center" width="33%"><a href="assets/images/07.png"><img src="assets/images/07.png" width="260" alt="网络"/></a><br/><sub><b>网络</b> · 代理与重定向探测</sub></td>
    <td align="center" width="33%"><a href="assets/images/08.png"><img src="assets/images/08.png" width="260" alt="配置"/></a><br/><sub><b>配置</b> · 备份、恢复与重置</sub></td>
    <td align="center" width="33%"><a href="assets/images/09.png"><img src="assets/images/09.png" width="260" alt="系统"/></a><br/><sub><b>系统</b> · 主题、语言与更新</sub></td>
  </tr>
</table>

---

## CLI 与进阶文档

无界面模式可直接运行 `etlp` 二进制，读取当前目录下的 `config.toml`：

```bash
# 启动本地 HTTP 服务（默认 http://127.0.0.1:58000）
./etlp

# 使用 Device Code 完成 Trakt 授权
./etlp trakt-auth

# 手动标记 Bangumi 指定剧集为已看
./etlp bgm-mark-played <subject_id> <episode_sort>
```

完整配置参考、路径映射（`[[path_map]]`）、Bangumi `subject_map` 规则语法与排障文档请查看 **[Wiki](https://github.com/PiliPili-Team/etlp/wiki)**。

---

<details>
<summary>开发与构建说明</summary>

### 环境要求

- **Rust**：`1.89+`（见 `rust-toolchain.toml`）
- **桌面端构建**：需安装 Node.js 及 Tauri v2 对应平台依赖

### 常用命令

```bash
git clone https://github.com/PiliPili-Team/etlp
cd etlp

# 构建发布版 CLI（输出位于 target/release/etlp）
cargo build --release

# 格式化检查、Clippy 与测试
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --frozen -- -D warnings
cargo test --workspace --frozen
```

### Workspace 结构

| Crate | 职责 |
| --- | --- |
| `etlp-core` | 核心领域模型（`PlaybackData`、`Server`、`PlayerKind`）与 Trait 契约 |
| `etlp-config` | TOML 配置加载、热重载、版本/字幕关键词匹配引擎 |
| `etlp-logging` | `tracing` 日志系统、敏感信息脱敏、按大小轮转输出 |
| `etlp-metrics` | 轻量耗时采样与播放链路指标统计（`PlayMetrics`） |
| `etlp-net` | `reqwest`/`rustls` HTTP 客户端、302 重定向缓存、进度回写 |
| `etlp-media-server` | Emby/Jellyfin API 客户端、多版本播放列表装配、外挂字幕锚点与直链解析 |
| `etlp-player` | mpv JSON IPC、断线重连、字幕/章节注入、各播放器启动器 |
| `etlp-download` | 并发下载管理、文件锁、断点续传与动态限速 |
| `etlp-sync` | Trakt OAuth/容错同步、Bangumi 多级图谱同步与 TMDB 兜底客户端 |
| `etlp-server` | `axum` 本地 HTTP 服务、`AppState`、活跃会话持久化与路由处理 |
| `etlp` | CLI 入口（`clap`） |
| `etlp-gui` | Tauri v2 桌面客户端（独立 crate） |

</details>

---

## 致谢

本项目灵感与浏览器通信协议源自 [@kjtsune](https://github.com/kjtsune) 的 [embyToLocalPlayer](https://github.com/kjtsune/embyToLocalPlayer)，特此致谢。

## 开源协议

[GNU General Public License v3.0](LICENSE)

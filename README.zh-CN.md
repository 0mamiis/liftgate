<p align="center">
  <img src="packaging/icons/app_icon.svg" width="76" alt="Liftgate icon">
</p>

<h1 align="center">Liftgate</h1>

<p align="center">
  <strong>Lift</strong>&nbsp;+&nbsp;<strong>gate</strong>way · <em>把任意模型托举进每一个智能体。</em>
</p>

<p align="center">
  <a href="https://github.com/acking-you/liftgate/releases/latest"><img alt="CLI release" src="https://img.shields.io/github/v/release/acking-you/liftgate?color=355ACF&label=CLI"></a>
  <a href="https://github.com/acking-you/liftgate/actions/workflows/syntax-check.yml"><img alt="CI" src="https://github.com/acking-you/liftgate/actions/workflows/syntax-check.yml/badge.svg"></a>
  <a href="https://www.rust-lang.org"><img alt="rust 1.100.0" src="https://img.shields.io/badge/rust-1.100.0-355ACF.svg"></a>
  <a href="#许可证"><img alt="license" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-355ACF.svg"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>中文</strong>
</p>

> [!WARNING]
> Liftgate 尚未发布 1.0：参数、接口和默认值都可能不经通知而变化。欢迎反馈缺陷和意见。

Liftgate 是运行在本机、懂 Harness 的智能体网关，位于编码智能体与其背后的模型之间。Codex CLI、Codex App、Claude Code、Claude Desktop、OpenCode、Oh My Pi（`omp`）或你自己的 SDK 代码无需任何改动：它们照常以 OpenAI Responses 或 Anthropic Messages 访问 Liftgate，Liftgate 则把每一轮对话交给你选择的 Provider——通过官方 `agy acp` 协议接入的 Google Antigravity、OpenAI / Anthropic / Gemini 官方平台 API、本地 `codex app-server` / `grok` 智能体，或任何兼容端点——同时按该 Provider 的特性重塑 Harness 上下文，并把实际发往上游的内容完整呈现给你。

在终端使用 **`lg`** / **`liftgate`**（CLI、全屏实时 TUI 与内嵌 Web 监控面板）即可一键完成安装、网关守护与零污染拉起智能体。

## 实际效果

以下片段都是真实录制，并非示意动画：在一个小型演示仓库中用 `lg` 启动各个 Harness，交给它一个任务，经本机网关路由到 Grok 4.7（`-P grok-acp`）。加速播放的片段（主要是等待模型的时间）会在画面右上角标出倍速，其余部分均按实际速度播放。

### 终端里的 `lg`

<p align="center">
  <img src="assets/readme/demo/lg-menu.gif" width="100%" alt="运行 lg 打开快捷控制中心；lg m -i 筛选并选择默认模型，lg provider 列出各 Provider 及其就绪状态，lg st 显示网关健康状态、会话池与 Token 统计。">
</p>

<details>
<summary>更多片段：Codex CLI、Claude Code、OpenCode 与 Oh My Pi 会话，以及 <code>lg top</code></summary>

一条命令即可让 Harness 经网关启动。网关凭据、Provider 路由与实时模型目录只作用于本次启动的会话，退出后全局配置保持原样。

<table>
  <tr>
    <td width="50%"><img src="assets/readme/demo/lg-cx.gif" width="100%" alt="lg cx -P grok-acp 启动 Codex CLI：Codex 制定计划，用 functools.lru_cache 修改 fib.py 并运行。"><br><sub><b>Codex CLI</b> · <code>lg cx -P grok-acp</code></sub></td>
    <td width="50%"><img src="assets/readme/demo/lg-cc.gif" width="100%" alt="lg cc -P grok-acp 启动 Claude Code：为 fib() 编写 unittest 测试并运行。"><br><sub><b>Claude Code</b> · <code>lg cc -P grok-acp</code></sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/demo/lg-oc.gif" width="100%" alt="lg oc -P grok-acp 启动 OpenCode：为 fib.py 增加命令行参数，并以 15 运行。"><br><sub><b>OpenCode</b> · <code>lg oc -P grok-acp</code></sub></td>
    <td width="50%"><img src="assets/readme/demo/lg-omp.gif" width="100%" alt="lg omp -P grok-acp 启动 Oh My Pi：为 fib() 添加类型标注与文档字符串，并展示 git diff。"><br><sub><b>Oh My Pi</b> · <code>lg omp -P grok-acp</code></sub></td>
  </tr>
</table>

`lg top` 在终端里实时跟踪同一批流量：进行中与最近的轮次及其缓存命中率、单轮详情，以及模型目录。

<p align="center">
  <img src="assets/readme/demo/lg-top.gif" width="100%" alt="lg top 列出来自 Codex、Claude Code、OpenCode 与 Oh My Pi 的轮次，显示命中率、Token 与延迟，打开单轮详情，并切换到模型页。">
</p>

</details>

### Web 监控面板：上下文与链路追踪

监控面板位于 `http://127.0.0.1:8787/`（`lg ui`），展示每个 Harness 发送了什么、Liftgate 改了什么、最终发给 Provider 的又是什么。

**总览**：各 Harness 的轮次在执行过程中实时出现。图表展示逐轮缓存命中率与工具调用活动；最近请求可按 Harness、Provider 或会话筛选，点开任一行即可查看该轮的延迟、Token 构成与工具调用。

<p align="center">
  <img src="assets/readme/demo/web-overview.zh-CN.gif" width="100%" alt="总览页：四个 Harness 的执行中轮次、逐轮缓存命中率图与工具脉搏、Harness 筛选，以及单轮详情面板。">
</p>

<details>
<summary>更多片段：完整上下文追踪、工具调用、缓存与用量</summary>

**完整上下文**：每条捕获的轮次都按三段展示上下文的流转：Harness 原始输入、Liftgate 面向 Provider 的优化、最终发往上游的请求。时间线列出每条消息与工具往返，请求结构显示 Token 花在哪里，**lg 改写**则把 Liftgate 做的每处改动（例如精简后的系统提示词）与原文逐项对比。

<p align="center">
  <img src="assets/readme/demo/web-context.zh-CN.gif" width="100%" alt="一条 Oh My Pi 轮次的完整上下文：三段式流转显示系统提示词从 13.0 KB 精简到 772 B、工具从 11 个减到 7 个；随后依次是时间线、带差异对比的请求结构、lg 改写与模型输出。">
</p>

**工具调用**：汇集所有 Harness 的每一次工具调用，包括路由（客户端往返或由网关直接应答）、耗时以及完整的输入与输出。补丁以差异形式展示，Code Mode 脚本带语法高亮；I/O 天际线中一根柱子代表一次调用。

<p align="center">
  <img src="assets/readme/demo/web-tools.zh-CN.gif" width="100%" alt="工具调用页：各 Harness 的统计卡片、I/O 天际线、先后筛选补丁与 CodeMode 的调用流，以及展示补丁差异和 Python eval 脚本输出的详情面板。">
</p>

**缓存与用量**：低命中轮次会连同缓存未命中的原因（冷启动、部分命中、热会话丢失）与上下文构成一起保留；用量与费用可按天、模型和 Provider 查看。

<p align="center">
  <img src="assets/readme/demo/web-cache-usage.zh-CN.gif" width="100%" alt="缓存页按原因筛选低命中记录，并打开一条查看其路由与上下文构成；用量页展示每日费用、Token 与缓存命中、Token 构成，以及按 Provider 和模型的汇总。">
</p>

</details>

## 支持的客户端

<table>
  <tr>
    <td align="center" width="16%"><a href="docs/usage.zh-CN.md#codex-cli"><img src="assets/readme/openai.svg" width="36" alt=""><br><b>Codex CLI / App</b></a><br><sub>OpenAI Responses</sub></td>
    <td align="center" width="16%"><a href="docs/usage.zh-CN.md#claude-code"><img src="assets/readme/claude.svg" width="36" alt=""><br><b>Claude Code / Desktop</b></a><br><sub>Anthropic Messages</sub></td>
    <td align="center" width="16%"><a href="docs/usage.zh-CN.md#opencode"><img src="assets/readme/opencode.svg" width="36" alt=""><br><b>OpenCode</b></a><br><sub><code>lg oc</code> · Code Mode</sub></td>
    <td align="center" width="16%"><a href="docs/usage.zh-CN.md#oh-my-piomp"><img src="assets/readme/omp.svg" width="36" alt=""><br><b>Oh My Pi</b></a><br><sub><code>lg omp</code> · Code Mode</sub></td>
    <td align="center" width="18%"><a href="docs/api.md#openai-responses"><img src="assets/readme/openai.svg" width="36" alt=""><br><b>OpenAI SDK</b></a><br><sub><code>/v1/responses</code></sub></td>
    <td align="center" width="18%"><a href="docs/api.md#anthropic-messages"><img src="assets/readme/anthropic.svg" width="36" alt=""><br><b>Anthropic SDK</b></a><br><sub><code>/v1/messages</code></sub></td>
  </tr>
</table>

其它讲这两种 API 的 Harness 用同样方式接入（[API](docs/api.md)）。

## 支持的上游 Provider

| Provider | Liftgate 如何接入 | 选择方式 |
| --- | --- | --- |
| **Google Antigravity**（默认） | 官方 `agy acp`（stdio ACP），热会话池 | `lg agy login` |
| **OpenAI Platform** | `/v1/responses` | `lg cx -P openai` |
| **Anthropic Platform** | `/v1/messages`，自动对齐缓存断点 | `lg cc -P anthropic` |
| **Google Gemini API** | `streamGenerateContent` | `lg oc -P gemini` |
| **Codex App-Server** / **Grok** | 官方 `codex app-server` / `grok agent stdio` | `-P codex-app-server`、`-P grok-acp` |
| **任意兼容端点**（vLLM、LM Studio、代理） | 你的端点、你的密钥 | `lg provider add my-llm --driver openai --endpoint …` |

任意 Harness 都能跑在任意 Provider 上，按会话选择，且不改任何全局配置（[Provider 指南](docs/providers.zh-CN.md)）。

## 安装与下载

一条命令自动识别系统与 CPU 架构，从[最新 CLI Release](https://github.com/acking-you/liftgate/releases/latest) 下载预编译发行包（已内嵌 Web 监控面板）、校验 `SHA256SUMS`、原子安装 `lg` 与 `liftgate` 并写入 `PATH`：

**macOS / Linux / FreeBSD**

```bash
curl -fsSL https://raw.githubusercontent.com/acking-you/liftgate/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/acking-you/liftgate/main/scripts/install.ps1 | iex
```

支持环境变量自定义：`LIFTGATE_VERSION=v0.2.5` 指定版本标签、`LIFTGATE_BIN_DIR` 指定安装目录、`LIFTGATE_NO_MODIFY_PATH=1` 跳过修改 `PATH`。安装后随时运行 `lg upgrade` 即可原地校验升级。

<details>
<summary>其它 CLI 安装方式（<code>cargo binstall</code>、手动下载、源码编译）</summary>

```bash
# 通过 cargo-binstall 直接拉取预编译二进制
cargo binstall liftgate

# 从本地源码编译安装（Rust 1.100.0；装有 Bun 时自动编译并内嵌 Web 面板）
cargo install --path crates/liftgate --locked
```

也可直接在 [最新 CLI Release](https://github.com/acking-you/liftgate/releases/latest) 下载覆盖 17 个平台目标的预编译压缩包（Linux 静态 `musl` / `glibc`、macOS ARM64/Intel、Windows x64/ARM64/x86、FreeBSD）。

</details>

## 快速开始

安装好 **`lg`**（与 `liftgate` 完全等价）后，即可完成 `agy` 安装、登录并零污染拉起智能体：

```bash
# 1. 首次准备官方 Antigravity CLI 并登录
lg agy install                          # 若本机尚未安装 `agy`，自动下载官方包并做 SHA-512 强校验安装
lg proxy 7890                           # 可选：为 `agy` 强制指定代理（默认不设任何代理，`lg proxy off` 关闭）
lg agy login                            # 通过官方 `agy acp --login` 交互式登录 Google Antigravity

# 2. 零配置污染启动智能体（网关未运行时自动在后台拉起）
lg                                      # 在终端打开交互式快捷控制中心
lg cx                                   # 在当前目录直接启动 Codex CLI（退出后 0 副作用）
lg cx resume                            # 浏览并恢复 Codex 会话（支持 `--last`、`--all`、`fork`、`agents`）
lg cxa                                  # 跨 Win/macOS/Linux 启动 Codex App（独立隔离 Profile）
lg cc                                   # 在当前目录直接启动 Claude Code（退出后 0 副作用）
lg cc -r                                # 浏览并恢复 Claude 会话（支持 `lg cc resume`、`-c`、`fork`、`agents`）
lg cd                                   # 跨 Win/macOS/Linux 启动 Claude Desktop（退出自动无损还原）
lg oc                                   # 在当前目录直接启动 OpenCode（退出后 0 副作用）
lg oc -c                                # 继续最近一次 OpenCode 会话（支持 `-s <ID>`、`--full-code-mode`、`run`）
lg omp                                  # 在当前目录直接启动 Oh My Pi（`omp`，退出后 0 副作用）
lg omp -c                               # 继续最近一次 `omp` 会话（支持 `-r`、`--full-code-mode`、`models`）
```

接入其它 Provider（可选）——密钥保存在仅属主可读的本地保险库，从不出现在命令行参数中：

```bash
lg provider                             # 查看 Provider、就绪状态与默认项（★）
lg provider login openai                # 隐藏输入保存密钥并自动测试连通
lg cx -P openai                         # 仅本次 Codex 会话走 OpenAI，不改全局配置
lg cc -P anthropic@passthrough          # Claude Code 走 Anthropic，上下文原样透传
lg provider use anthropic               # 设为新会话默认 Provider（运行中的会话保持不变）
```

在任意目录下监控实时流量、热切换模型，或同步全局/项目级客户端配置：

```bash
lg agy                   # 查看 `agy` 版本、登录状态、强制代理与空闲自动更新策略
lg remote 10.0.0.8:8787  # 切换为连接远端 Liftgate 网关，无需本机安装 `agy`（`lg remote local` 切回本地）
lg top                   # 打开全屏实时终端仪表盘（实时请求、会话池管理、模型切换、日志）
lg m -i                  # 交互式搜索并热切换默认 Antigravity 模型
lg up --open             # 后台启动网关服务并打开内嵌 Web 监控面板
lg st                    # 查看健康状态、PID、会话池、Token 统计与进行中轮次
lg cfg -g                # 无损合并 ~/.claude、~/.codex、~/.config/opencode 与 ~/.omp 全局配置（--uninstall 卸载）
lg upgrade               # 检查 GitHub Releases（--check）并自动校验升级 `lg` + `liftgate`
lg down                  # 优雅停止后台网关服务
```

在源码仓库中继续使用 `./run-gateway.{sh,cmd}` 启动网关同样完全兼容。完整子命令说明、参数列表与 SDK 接入方式见[使用指南](docs/usage.zh-CN.md)。

## 能做什么

- **只走官方接口**：只通过 `agy acp`（CLI 为编辑器提供的 Agent Client Protocol）与 Antigravity 通信，登录、Token、配额与 TLS 都留在 `agy` 内部（[为什么是 ACP](docs/architecture.md#why-acp)）；其它 Provider 一律通过其公开 API（使用你自己的密钥）或官方 CLI 接入。
- **任意 Harness × 任意 Provider**：可按会话（`-P`）、按 SDK 地址（`/p/<id>`）或设为默认来选择 Provider；运行中的会话始终固定在它开始时的 Provider 上，遇到 `429` 也绝不暗中切换 Provider 或模型（[Provider 指南](docs/providers.zh-CN.md)）。
- **智能优化或原样透传**：默认针对目标 Provider 蒸馏臃肿的 Harness 系统提示词、把超大工具目录折叠到 0-RTT 搜索之后并修复 Code Mode 脚本；`passthrough` 模式则原样转发 Harness 上下文便于对比，每条完整上下文捕获都展示「原始输入 → 网关优化 → 最终上游载荷」三段流转。
- **内置 `agy` 一键安装、代理注入与空闲自动更新**：缺失 `agy` 时用 `lg agy install` 跨平台自动下载并做 SHA-512 校验，用 `lg agy login` 完成交互登录；默认**不设置任何代理**，需要时一条 `lg proxy <端口|URL>` 即可在 `agy` 启动时强制注入代理；网关运行期间默认在空闲时自动检测并无感热更新 `agy`（可通过 `lg agy auto-update` 随时开关）。
- **两套标准 API**：OpenAI Responses 与 Anthropic Messages，支持流式输出、工具调用、思考过程、图片与 Token 计数，可对接任意上游（[API](docs/api.md)）。
- **工具留在你的智能体里**：ACP 会话运行在隔离空目录中，文件编辑与命令执行仍由 Codex、Claude Code、OpenCode 或 Oh My Pi（`omp`）完成；联网搜索与防 SSRF 的网页抓取由网关处理（[纯推理会话](docs/architecture.md#inference-only-sessions)）。
- **会话预热复用**：按每次请求的历史匹配池中已预热的 ACP 会话，只发送本轮新增内容（[会话复用](docs/architecture.md#session-reuse)）。
- **实测校准的上下文窗口**：Codex、Claude Code、OpenCode 与 Oh My Pi 在上游 `agy acp` 强制内部压缩线（Gemini `524,288` token）前按 `500k / 425k` 稳妥触发客户端 `/compact`，纯单轮请求配合热会话复用，零后台重放副作用（[上下文策略](docs/usage.zh-CN.md#上下文窗口与单轮预算)）。
- **实时模型目录**：`/v1/models` 与 Codex 模型目录列出账号下全部可用模型，`/model` 菜单直接显示 Antigravity 模型（[接入 Codex](docs/usage.zh-CN.md#codex-cli)）。
- **拒绝静默降级与 Flash 快车道**：上游 `429` 限流立即返回，绝不暗中偷换模型；标题、摘要与 Auto Mode 分类走独立的 Flash 会话，不打扰主会话（[模型路由](docs/architecture.md#model-routing)）。
- **Web 与终端双监控面板**：既可在浏览器 `http://127.0.0.1:8787/` 打开内嵌 React 面板（中英文双语，按模型、按 Provider、按天统计用量与美元费用，并可管理 Provider 与优化模式），也可直接在终端运行 `lg top` 全屏实时查看对话流、驱逐空闲会话、热切换模型与 Provider、追踪日志（[监控面板](docs/usage.zh-CN.md#监控面板)）。

## 工作原理

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/how-it-works-dark.zh-CN.svg">
  <img src="assets/readme/how-it-works-light.zh-CN.svg" width="100%" alt="Codex CLI、Claude Code 与 SDK 以无状态 HTTP 请求访问 Liftgate；Liftgate 负责转换、复用预热会话并流式回传，经 stdio 上的 JSON-RPC 与每会话一个的 agy acp 进程通信，只有 agy 持有访问 Google Antigravity 的凭据。">
</picture>

标准 LLM API 是无状态的：每次请求都携带完整对话。Liftgate 先把请求统一规范化，再选择 Provider（显式路由 → 会话粘性 → 默认），按该 Provider 重塑上下文；随后要么保持一个有状态的热会话（`agy acp`、`codex app-server`、`grok`）只转发新增内容，要么调用 Provider 的 HTTP API 并回放所需状态（响应历史、思考签名）。所有上游事件都被流式转换回 OpenAI 或 Anthropic 事件。详见[架构](docs/architecture.md)。

## 文档

| | |
| --- | --- |
| **使用** | [使用指南](docs/usage.zh-CN.md) · [Provider](docs/providers.zh-CN.md) · [远端部署](docs/remote.zh-CN.md) · [Codex CLI](docs/usage.zh-CN.md#codex-cli) · [Claude Code](docs/usage.zh-CN.md#claude-code) · [OpenCode](docs/usage.zh-CN.md#opencode) · [Oh My Pi](docs/usage.zh-CN.md#oh-my-piomp) · [监控面板](docs/usage.zh-CN.md#监控面板) · [参数](docs/usage.zh-CN.md#参数与环境变量) |
| **参考** | [API](docs/api.md) · [架构](docs/architecture.md) |
| **项目** | [更新日志](CHANGELOG.md) · [Rust 规范](docs/2026-11-09-RUST.md) · [AGENTS.md](AGENTS.md) |

全部文档：[文档索引](docs/README.md)（除使用指南外多为英文）。

## 参与贡献

构建、检查与测试命令、架构约束以及每次改动都要遵循的 Rust 规范见 [AGENTS.md](AGENTS.md)；用户可见的改动请记录到 [CHANGELOG.md](CHANGELOG.md)。

## 许可证

[Apache License 2.0](LICENSE-APACHE) 或 [MIT](LICENSE-MIT) 双协议，任选其一。`assets/readme/` 中的客户端图标来自 Simple Icons（CC0），商标归各自所有者（[说明](assets/readme/NOTICE.txt)）。

# ShuntRail

[![main 分支桌面构建状态](https://github.com/yiyezq162/ShuntRail/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/yiyezq162/ShuntRail/actions/workflows/build.yml?branch=main&query=branch%3Amain)
[![GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)

ShuntRail v0.1.1 是一款非官方的 12306 桌面购票工具。你可以查询余票，按日期、车次、出发时段和席别设置购票任务，在「我的任务」跟踪订单。任务可配置无票转候补，也可按需开启通知和支付宝自动付款。

桌面构建面向 **macOS 14 及以上版本**和 **Windows**。Windows 上的持久登录会话需要 WebView2 Runtime 101 或更高版本。Linux 暂不支持持久会话。单独运行网页前端无法使用桌面登录和支付功能。

## 下载安装包

登录 GitHub，打开 [yiyezq162/ShuntRail 的桌面构建记录](https://github.com/yiyezq162/ShuntRail/actions/workflows/build.yml?branch=main&query=branch%3Amain)。只选择本仓库 `main` 分支上由推送（`push`）或手动运行（`workflow_dispatch`）触发且成功的构建。**请勿安装来自 PR 或 fork 的构建产物。**

点击运行页面上的提交号，再选「Browse files」即可查看该次构建的源码。在该次运行的 **Artifacts** 中下载对应平台的压缩包，解压后安装。

- macOS 选择 `shuntrail-macos-latest`，打开 `.dmg`。
- Windows 选择 `shuntrail-windows-latest`，运行 `.msi` 或 `.exe` 之一。

## 第一次使用，先离线演练

打开「自动支付」，找到「离线全链路演练」。演练使用本机模拟订单和收银台，无需登录 12306、填写真实支付凭据或开启自动支付，不会下单或扣款。

1. 点击「一键演练自动付款（含跳过买保险）」，观察模拟订单如何经过确认页、收银台和支付结果回查。
2. 点击「演练风控弹窗人工接管」，查看模拟短信验证出现时的接管提示。演练中无需输入真实验证码。

演练只覆盖本地模拟页面。真实网站的页面变化、登录状态和风控验证都可能中断流程。

## 真实购票与付款

**启动购票任务可能提交真实订单或候补申请。关闭自动支付仍可下单。** 通过「登录 12306」完成登录，在「查票」选好行程，启动前核对乘车人、日期、区间、席别和候补设置。

- **自动支付默认关闭，「锁单自动触发」默认开启。** 保存支付宝凭据并启用本机自动支付后，锁单可能直接扣款。请先核对付款方式顺序、单笔上限和任务累计上限，修改后保存。
- 若希望逐单决定，关闭「锁单自动触发」并保存。在「我的任务」点击「自动支付此订单」也会发起真实付款。
- 遇到验证或信息不符时，可点击「立即人工接管」，在支付窗口自行核对处理。接管不会撤销已提交的付款。若结果不明，先核对 [12306 订单](https://www.12306.cn/) 和支付宝账单，避免重复提交。

## 数据与凭据

任务、订单记录等保存在本机应用数据目录的 `shuntrail.db` 中，诊断日志位于 `logs/`。桌面 WebView 可保留登录状态。请勿公开数据库、Cookie 或未经脱敏的日志和截图。

保存的支付宝账号、六位支付密码和通知渠道密钥由 macOS 钥匙串或 Windows 凭据管理器保管。自动付款时应用会读取支付密码并填入收银台。仅在可信设备上保存，不再使用时在「自动支付」中清除凭据。启用外部通知后，消息会发送至所配置的服务。

## 从源码运行

按 [Tauri 2 环境准备指南](https://v2.tauri.app/start/prerequisites/) 安装对应平台的系统依赖，并准备 Git、Rust stable、Node.js 22 和 pnpm 10.34.10。进入仓库根目录后执行后续命令，Tauri CLI 版本与 [桌面构建工作流](.github/workflows/build.yml) 一致。

```sh
git clone https://github.com/yiyezq162/ShuntRail.git
cd ShuntRail
rustup component add clippy
pnpm --dir ui install --frozen-lockfile
pnpm dlx @tauri-apps/cli@2.13.0 dev
```

桌面开发命令会自动启动 Vite，请留出本机端口 `1420`。仅开发界面可单独运行 `pnpm --dir ui dev`。

### 检查与测试

```sh
pnpm --dir ui typecheck
pnpm --dir ui test:cashier
pnpm --dir ui test:booking
pnpm --dir ui build
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

[收银台 DOM 测试](src-tauri/tests/cashier-dom.test.cjs) 和订单界面测试通过 Node.js 与 jsdom 加载本地页面样本。Rust 工作区测试会重新生成 `ui/src/bindings.ts`，CI 随后执行工作树漂移检查，生成结果与仓库不一致时构建失败。

### 测试证据边界

- `cargo test --locked --workspace`、`test:cashier` 和 `test:booking` 是本地 fixture 与静态回归，结果只说明离线样本通过。
- 桌面 WebView 导航、cookie 交接和收银台窗口需要在 macOS 或 Windows 桌面环境单独验收。
- 真实 12306 登录、候补、通知网络、支付宝收银台和 Windows 实机仍标记为 UNKNOWN，离线 fixture 不替代这些验证。

### 构建桌面安装包

```sh
pnpm dlx @tauri-apps/cli@2.13.0 build -- --locked
```

构建会自动编译前端。安装包位于 `target/release/bundle/`，macOS 查看 `dmg/`，Windows 查看 `msi/` 和 `nsis/`。

## 代码导览

[React 界面](ui/src/) 通过 Tauri 命令调用 [Rust 桌面层](src-tauri/src/)，后者负责 WebView、系统凭据和[支付流程](src-tauri/src/pay/)。

[任务引擎](crates/core-engine/) 负责调度、状态持久化和订单回查，通过 [12306 客户端](crates/core-12306/) 查询和提交订单。[数据模型](crates/core-model/)、[节点探测](crates/core-cdn/)和[通知发送](crates/core-notify/)各自独立维护。

## 许可证

ShuntRail 仅采用 GNU 通用公共许可证第 3 版（`GPL-3.0-only`），详见 [LICENSE](LICENSE)。

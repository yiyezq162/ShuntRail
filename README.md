# ShuntRail

[![main 分支构建状态](https://github.com/yiyezq162/ShuntRail/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/yiyezq162/ShuntRail/actions/workflows/build.yml?query=branch%3Amain)
[![GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue)](LICENSE)

ShuntRail 是一款**非官方的 12306 桌面购票工具**。它把查票、抢票任务、候补、订单跟踪和可选的支付宝自动付款放在一个桌面应用里，适合希望在本机集中管理购票任务的人。

> ShuntRail 不属于中国铁路或支付宝。启动购票任务可能提交真实订单或候补申请。请在每次启动前核对日期、区间、乘车人和席别。

## 能做什么

- 查询 12306 余票，按车次、日期、出发时段和席别筛选
- 创建指定车次或不限车次的购票任务
- 无票时按设置转为候补，并在「我的任务」查看状态
- 记录订单、锁单和支付结果，遇到异常时保留人工核对入口
- 可选开启支付宝自动付款，并设置付款方式顺序和金额上限
- 使用本地演练熟悉支付流程，不登录、不下单、不扣款

## 界面预览

### 查票与创建任务

![查票页面](docs/screenshots/overview.png)

选择出发站、到达站和日期后点击「查询余票」。找到合适的车次后勾选它，就可以创建购票任务。任务启动前，应用会再次显示关键条件供你确认。

### 自动支付设置

![自动支付页面](docs/screenshots/autopay.png)

自动支付默认关闭。你可以先完成离线演练，再决定是否保存支付宝凭据、启用自动支付和设置金额上限。

## 下载与安装

前往 [Releases](https://github.com/yiyezq162/ShuntRail/releases) 下载最新版本。

- **macOS** 下载 `.dmg`，打开后将 ShuntRail 拖入「应用程序」
- **Windows** 下载 `.msi` 或 `.exe`，按安装向导完成安装
- macOS 需要 14 或更高版本
- Windows 需要 WebView2 Runtime 101 或更高版本，系统通常已经自带
- Linux 暂不支持桌面登录和持久会话

安装包只从本项目的 GitHub Release 下载。不要安装来自 Pull Request、Fork 或陌生网盘的构建产物。

## 第一次使用

### 1. 先做离线演练

打开「自动支付」，找到「离线全链路演练」。点击「一键演练自动付款（含跳过买保险）」，观察完整流程。演练使用本机模拟页面，不会访问真实 12306，不会扣款。

也可以点击「演练风控弹窗人工接管」，了解需要短信或验证码时如何接管支付窗口。

### 2. 登录 12306

点击右上角「登录 12306」，在打开的窗口中完成登录。登录成功后窗口会自动关闭，应用会同步账号和乘车人信息。

### 3. 查票并创建任务

1. 在「查票」选择出发站、到达站和出行日期
2. 点击「查询余票」
3. 选择车次、席别和乘车人
4. 设置是否允许候补、出发时段和任务上限
5. 点击启动前再次检查，确认后启动任务

### 4. 跟踪订单

在「我的任务」查看任务状态、锁单结果和订单回查结果。状态不明确时，先打开 12306 订单确认，再决定是否重试或人工处理，避免重复提交。

## 自动支付怎么用

自动支付是可选功能，默认关闭。

1. 打开「自动支付」
2. 按页面步骤完成支付宝设备信任预热
3. 将支付宝账号和 **6 位数字支付密码** 存入系统钥匙串或 Windows 凭据管理器
4. 选择付款方式顺序，设置单笔上限和任务累计上限
5. 点击「保存支付策略」
6. 最后再打开「启用本机自动支付」

当前收银台支持余额宝、余额、花呗、储蓄卡和信用卡五种预设付款方式。遇到短信、验证码、金额不一致或页面变化时，应用会停止自动操作并提示人工接管。

如果希望每笔订单都手动确认，请保持「锁单自动触发」关闭，在「我的任务」中按订单点击「自动支付此订单」。

## 数据和安全

- 任务、订单和设置保存在本机应用数据目录的 `shuntrail.db`
- 诊断日志位于应用数据目录的 `logs/`
- 支付密码和通知密钥存储在 macOS 钥匙串或 Windows 凭据管理器中
- 不要公开数据库、Cookie、支付凭据或未经脱敏的日志和截图
- 不再使用自动支付时，请在「自动支付」页面清除凭据并关闭开关

## 从源码运行

需要 Git、Rust stable、Node.js 22、pnpm 10.34.10，以及 [Tauri 2 的系统依赖](https://v2.tauri.app/start/prerequisites/)。

```sh
git clone https://github.com/yiyezq162/ShuntRail.git
cd ShuntRail
rustup component add clippy
pnpm --dir ui install --frozen-lockfile
pnpm dlx @tauri-apps/cli@2.13.0 dev
```

仅运行前端预览可以使用：

```sh
pnpm --dir ui dev
```

## 检查、测试和构建

```sh
pnpm --dir ui typecheck
pnpm --dir ui test:cashier
pnpm --dir ui test:booking
pnpm --dir ui build
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
pnpm dlx @tauri-apps/cli@2.13.0 build -- --locked
```

前端测试和 Rust 测试主要使用本地 fixture。真实 12306 登录、候补、通知网络、支付宝收银台、桌面 WebView 和 Windows 实机行为需要单独验收，离线测试结果不代表这些真实环境已经验证。

## 项目结构

- `ui/` React 界面和前端测试
- `src-tauri/` Tauri 桌面层、WebView、凭据和支付窗口
- `crates/core-engine/` 任务调度、状态持久化和订单回查
- `crates/core-12306/` 12306 请求与响应解析
- `crates/core-model/` 共享数据模型
- `crates/core-cdn/` 节点探测与连接池
- `crates/core-notify/` 通知发送

## 许可证

ShuntRail 采用 GNU 通用公共许可证第 3 版（`GPL-3.0-only`），详见 [LICENSE](LICENSE)。

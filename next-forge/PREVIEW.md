# NEXT Forge 0.9.0-preview.7

[轻量起步](轻量起步.md) · [简体中文操作说明](自主工作使用说明.md) · [Test summary](preview/verification-summary.json) · [Core build notes](README.md#重建和验证)

**Windows x64 source preview.** This repository includes the Forge application, the observer, the patch for the pinned upstream Codex build, the shared prompt inputs and the managed verification tools. Build the engine separately. No prebuilt engine, user account, local tool registry or conversation data is needed to run the Rust tests.

Run `forge mission light` for a guided copy task. The shortcut keeps independent review, a ten-turn cap, and up to two corrections. A turn can contain many model requests. The three-minute observation is free of model calls. The ten-minute threshold uses active work, excluding queueing and reconnect waits. A new member must audit before being assigned a regular job. The scheduler uses the authorized budget and can pause for the owner when it cannot assign an independent auditor.

## Windows 快速验证

保留仓库目录结构，使用 Windows x64、稳定版 Rust MSVC、Visual Studio C++ 生成工具、Windows SDK、Python 3.11 或更高版本。为避免 Windows 深路径问题，优先使用较短的检出和测试目录。以下 PowerShell 命令在仓库根目录运行。首次准备依赖可能联网，测试使用离线缓存。

~~~powershell
cargo fetch --locked --manifest-path .\next-forge\Cargo.toml
python -B .\next-native-isolated\qa\run_tests.py forge
python -B .\next-native-isolated\qa\run_tests.py recover
~~~

检查受管输出目录的 `forge.log`、状态和同号清理收据。若出现活动运行或清理待办，保留登记，等进程退出后再运行 `recover`。本包的 `next-native-isolated/qa` 提供 Forge 用到的受管入口，仓库原有的 Native 源码在 `next-native/`。

## 组装本机独立预览版

1. 按[核心重建说明](README.md#重建和验证)准备匹配的 Windows x64 辅助程序、V8 文件和上游源码。在 `next-forge/upstream` 检出 `50c90d2e9294930c2a5ee77eb106498f1e2a096e`，对干净检出应用一次 `git -C next-forge/upstream apply ../codex-forge.patch`。运行 `pwsh -NoProfile -File .\next-forge\build-core.ps1`。核心及配套文件位于 `next-forge/dist/engine`。保留上游许可、声明和[改动说明](preview/engine/MODIFICATIONS.md)。
2. 从仓库根目录执行下方命令，将平台程序与安装器放入同一套全新的独立目录。保留隔离标记，避免接入旧版数据。配置文件包含本机工具路径和摘要，每台机器分别生成。工具升级后另用新目录。
3. 仅对可信工程启用复验。复验会执行 Rust 构建和测试代码。使用干净的 Forge 工程导出目录，保留[使用说明](自主工作使用说明.md)要求的编译输入和受管脚本。不要对外来代码或多人共写的工具目录启用此方案。

~~~powershell
cargo build --locked --release --manifest-path .\next-forge\Cargo.toml --bin forge --bin next-forge
$bin = (Resolve-Path .\next-forge\dist).Path
Copy-Item -LiteralPath '.\next-forge\target\release\forge.exe','.\next-forge\target\release\next-forge.exe','.\next-forge\preview\forge-light-preview.flag' -Destination $bin
Copy-Item -LiteralPath '.\next-forge\preview\engine\MODIFICATIONS.md' -Destination "$bin\engine"
New-Item -ItemType Directory -Path "$bin\verification" -Force | Out-Null
Copy-Item -LiteralPath '.\next-forge\qa\verification\install.py' -Destination "$bin\verification"
$python = (Get-Command python -CommandType Application | Select-Object -First 1).Source
& $python -I -S -B "$bin\verification\install.py" $bin
$env:PROMPT_HELPER_DATA_ROOT = (Resolve-Path .\companion-rust\profiles).Path
~~~

若设置了 `CARGO_TARGET_DIR`，请从对应 release 目录复制程序。提示词库目录也可以指向本机 PromptHelper 的 data 目录。原版 Goal 作为内置后备保留。

## 轻量起步与验收

配套核心和两个程序准备好后，在安装目录运行 `.\forge.exe mission light`，也可在工作台的项目副本表单中选「自主委托 → 轻量起步 · 1 人」。使用新目录并保留 `forge-light-preview.flag`，默认数据位置是 `%LOCALAPPDATA%\NextForge-Light-preview7`。显式设置的 `NEXT_FORGE_HOME` 优先，切换前核对，避免与旧版共用。

只核对安装入口时，从仓库根目录运行下面的受管检查。该命令使用隔离目录，创建暂缓委托，不启动模型。保留构建指引中的 `next-forge/dist/engine`。

~~~powershell
python -B .\next-forge\qa\light_entry.py $bin
python -B .\next-native-isolated\qa\run_tests.py recover
~~~

本机受管回归通过 465 项，跳过 1 项需显示适配器的测试。安装入口验证了取消、拒绝缺少授权的请求、读取独立数据目录及新委托参数，实际使用 0 个模型回合。工作台以表单和请求构造测试覆盖，未进行真实桌面点击验收。

[实测与限制](轻量起步.md)来自此前同一调度机制的真实模型试验，包含未交付记录。快捷入口选取了新的预算组合，未重跑付费试验。大题只观察到一次从单人开工到审计、纠偏、重排和正式交付的完整路径。常规项目不会自动运行合成试验脚本。保留用户原始工作区、模型记录和凭据在发布包之外。

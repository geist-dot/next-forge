# NEXT Forge 0.9.0-preview.6

[简体中文操作说明](自主工作使用说明.md) · [Test summary](preview/verification-summary.json) · [Core build notes](README.md#重建和验证)

**Windows x64 source preview.** This repository includes the Forge application, the observer, the patch for the pinned upstream Codex build, the shared prompt inputs and the managed verification tools. Build the engine separately. No prebuilt engine, user account, local tool registry or conversation data is needed to run the Rust tests.

For a trusted Forge source project, specify `--verification forge-offline-v1 --confirm` when creating a reviewed copy mission. Each sealed revision gets its own test run. The reviewer gets the corresponding evidence. A failing order test in the demonstration goes through inspection and repair before the second revision is checked. A successful test leaves external approval with the designated owner.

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
Copy-Item -LiteralPath '.\next-forge\target\release\forge.exe','.\next-forge\target\release\next-forge.exe','.\next-forge\preview\forge-structure-preview.flag' -Destination $bin
Copy-Item -LiteralPath '.\next-forge\preview\engine\MODIFICATIONS.md' -Destination "$bin\engine"
New-Item -ItemType Directory -Path "$bin\verification" -Force | Out-Null
Copy-Item -LiteralPath '.\next-forge\qa\verification\install.py' -Destination "$bin\verification"
$python = (Get-Command python -CommandType Application | Select-Object -First 1).Source
& $python -I -S -B "$bin\verification\install.py" $bin
$env:PROMPT_HELPER_DATA_ROOT = (Resolve-Path .\companion-rust\profiles).Path
~~~

若设置了 `CARGO_TARGET_DIR`，请从对应 release 目录复制程序。提示词库目录也可以指向本机 PromptHelper 的 data 目录。原版 Goal 作为内置后备保留。

## 验收与边界

准备好同版双程序和配套内核后，从仓库根目录运行以下受管演练。复验专项的 `NEXT_QA_RESULTS` 可选用有写权限的短路径。保留主机原始记录和凭据。

~~~powershell
$bin = (Resolve-Path .\next-forge\dist).Path
python -B .\next-forge\qa\structure_lab.py $bin
python -B .\next-forge\qa\structure_lab.py $bin --silent-first
python -B .\next-forge\qa\verification_lab.py $bin
python -B .\next-native-isolated\qa\run_tests.py recover
~~~

| 场景 | 实际结果 |
| --- | --- |
| 发布副本受管 Rust 测试 | 301 项通过，0 失败，保留 1 项需显示适配器的忽略测试 |
| 完整任务、外部主控 | 施工 1 轮，零求助，逐项批准后仅交付一次 |
| 小任务、自动退修 | 订单金额 4 与 7 被错误算成 2，首次断言失败。监察后退修 1 次，新版算出 11，施工共 2 轮，零求助 |
| 未启用复验 | 正常开工与直接改文件两种路线均覆盖 small 和 full |

上述两条独立复验流程来自本地 Windows 验收。模型回复由离线脚本提供，文件编辑、封存、测试、审查工具和批准流程实际运行。未通过真实外部主控会话或图形界面手动验收。实际在线任务的平均耗时、成本与纠偏率仍需更多数据。

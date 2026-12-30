# NEXT Forge 0.9.0-preview.7

[轻量起步](轻量起步.md) · [重建与验收](PREVIEW.md) · [自主工作使用说明](自主工作使用说明.md)

范围明确、体量难估时用 `forge mission light`。先独立施工，平台负责到点审计。需要多人起步或自定义回合时用 `forge mission new --structure team`。保留同级 companion-rust 和 next-native-isolated 目录。以下是历史记录，当前安装与受管验证以预览指南为准。

## 0.8.0 历史说明

[本次交付](验证记录.md) · [使用说明](dist/使用说明.md) · [验收核心](src/clearance.rs) · [端到端测试](qa/clearance.py) · [分段计时](src/timing.rs)

本版在有验收条件的工作上分开候选、批准与写回。在工程根目录运行 `python -B -X utf8 qa/clearance.py repeat-clearance` 检查批准撤销、复审、依赖派发和隔离项目回滚。32 路混合负载的延迟仍未达标，见[测试数据](dist/证据样本/交付验收.json)。

[0.7 交付与验证](验证记录-0.7.md) · [200 对施工复审](dist/偏航复审.html) · [范围、恢复与压力实测](dist/范围控制与复审实测.md) · [本次汇总](dist/证据样本/范围与复审.json) · [历史四线重放](dist/证据样本/四线施工-0.7复核.json)

[0.6 实测、成本与限制](dist/输出归档与并发实测.md) · [汇总数据](dist/证据样本/归档与并发.json) · [四份真实施工记录重放](dist/证据样本/四线施工-0.6复核.json)

[运行质量实测与已知问题](dist/运行质量实测.md) · [四线真实施工](dist/证据样本/四线施工.json) · [压力与恢复数据](dist/证据样本/运行质量.json)

[四层和八项能力的实测报告](dist/平台能力实测.md) · [并行施工与复审](dist/平台实测.html) · [验证记录](验证记录.md) · [Windows x64 发行包](NEXT-Forge-win-x64.zip)

[四轮真实 Codex 施工复盘](dist/真实施工复盘.html) · [施工监听设计、能力边界与实证](dist/施工监听.md) · [定制核心补丁](codex-forge.patch) · [核心构建脚本](build-core.ps1)

独立 Rust 工程，Windows x64。发行入口是 [next-forge.exe](dist/next-forge.exe)。首次使用见 [使用说明、权限边界与实测](dist/使用说明.md)，[实机工作台](dist/工作台.png)。

## 工程入口

|位置|职责|
|---|---|
|[路径约束](src/scope.rs)、[版本与生效](src/workspace.rs)|固定每项工作允许改动的集合，校验补丁路径，合并和写回时再次执行|
|[复审观察](src/observation.rs)、[请求与采纳事务](src/store.rs)|关联当前公开计划、活动轮次、事件指针及待审工具，禁止过期意见操作补丁|
|[队列与磁盘监测](src/pressure.rs)|按字节限制多工作队列，公开峰值、等待次数、可用空间与预警|
|[原始字节存储](observer/src/archive.rs)、[归档读取](src/archives.rs)、[交付证据](src/assurance.rs)|独立配额、Windows 分页保护、源事件核对、交付前重读|
|[工作调配](src/dispatch.rs)、[主控查询与输入对账](src/report.rs)|稳定排队次序、依赖、独占、开轮收据、按角色和位置核对请求、文档投递与摘要|
|[执行控制](src/guard.rs)、[用量检查](src/calls/usage.rs)|每个启动实例的控制连接、工具决定、截止时间和 Token 增量|
|[三方选择](src/workspace/merge.rs)、[单项摘录](src/workspace/preview.rs)、[写入和恢复](src/workspace/deploy.rs)|基线、版本凭证、封存、预览、备份、可恢复的文件变更|
|[操作面板](src/desktop/operations.rs)|复审收件箱、调配、输入与用量、工具确认、分批选择差异、交付与恢复|
|[observer/src/lib.rs](observer/src/lib.rs)|源记录协议、类型、测量字段和 SHA-256 链|
|[定制 Codex 核心](upstream/codex-rs/core/src/forge_trace.rs)|进程内观测、调用标识跨任务传递、编码请求元数据、源日志|
|[monitor.rs](src/monitor.rs)、[calls.rs](src/calls.rs)|增量核对、断流恢复、按调用关联、公开回执与非零退出判定|
|[调用关联](src/calls/link.rs)|串联提议与请求、Code Mode 内外层、命令续取和输出核对|
|[批量传输与分块存储](src/delivery_stream.rs)、[异步快照读取](src/desktop/reader.rs)|跨工作关键事件游标、内容摘要、按需还原、损坏提示、前后台分离|
|[故障注入](src/faults.rs)、[并行故障验证](qa/fault_campaign.py)|仅测试构建包含退出位置和专用进程入口|
|[目录监听](src/watch.rs)|限流的副本目录通知、异常与中断状态|
|[实际任务验证](qa/live.py)、[复核工具](qa/live_report.py)、[离线复盘模板](qa/replay.html)|隔离测试副本、真实施工、源链与独立文件核对、字段筛选和时间线|
|[调用视图](src/desktop/evidence.rs)|跨轮切换、阶段定位、命令与补丁核对|
|[src/lib.rs](src/lib.rs)、[store.rs](src/store.rs)|统一命令与查询、操作去重、工作状态、事件游标、复审和版本判断|
|[engine.rs](src/engine.rs)|独立后台主机、排队、互斥、并发、后台存活、故障恢复|
|[driver.rs](src/driver.rs)|app-server 双向协议、进程树、轮次绑定、公开事件、反向工具和中断处理|
|[lab.rs](src/lab.rs)|独立配置目录、回环合成模型服务、本机接收端凭证|
|[workspace.rs](src/workspace.rs)|受托副本、初始清单、变化测量、按摘要重新核对和封存|
|[desktop.rs](src/desktop.rs)|原生工作台、图形交互、事件检查和人工干预|
|[render/scene.rs](src/render/scene.rs)、[render/mod.rs](src/render/mod.rs)、[track.wgsl](src/render/track.wgsl)|有序轨道索引、可见范围裁剪、密度聚合、指针命中、实例缓冲、着色器与 Iced 适配|
|[forge.rs](src/bin/forge.rs)、[mcp.rs](src/bin/forge/mcp.rs)|同用户 CLI 与指定工作范围的 MCP 顾问接口|

程序使用两个入口。桌面和 CLI 通过同一个本地事务库提交操作。后台进程获得数据目录独占执行锁，按队列派发，每条活动轮次运行一个私有 Codex 进程树。桌面关闭不影响工作。turn/start 先提供轮次 ID，只有匹配的 turn/started 才开放补充和在途中断。在此之前的取消保留，未发出的工作直接撤销。与 UI 共用的可观测事件按本地游标递增。

## 重建和验证

保留工程目录内的 upstream、observer、core-deps、Cargo.lock 和 build-core.ps1。独立核心以 [rust-v0.177.4](https://github.com/openai/codex/tree/50c90d2e9294930c2a5ee77eb106498f1e2a096e) 为基线，本源码包提供补丁。新检出的上游源码须应用一次，已应用的目录无需重复操作。原始提交为 50c90d2e9294930c2a5ee77eb106498f1e2a096e。仅当重新建立空白工程时，才在同一相对位置克隆该提交，并在 upstream 中使用 git apply ../codex-forge.patch。补丁包含上游锁文件的工作区版本对齐和 V8 本地路径，独立的 observer 目录供两端引用。

本机使用 PowerShell 7、Rust stable MSVC、Visual Studio Build Tools 2022、CMake、Python 3.12。核心默认限制 2 个构建任务，较高并发曾出现 Windows 映射内存不足。构建脚本验证两个 V8 文件摘要和辅助程序版本。同机重建命令如下。

~~~powershell
pwsh -NoProfile -File ./build-core.ps1 -Offline
cargo build --locked --offline --release
Copy-Item -LiteralPath 'target/release/next-forge.exe','target/release/forge.exe' -Destination dist
cargo clippy --locked --offline --release --all-targets --no-deps -- -D warnings
python -B ..\next-native-isolated\qa\run_tests.py forge
$env:NEXT_FORGE_CODEX=(Resolve-Path 'dist/engine/bin/codex.exe').Path
python -B -X utf8 qa/trace.py dist
python -B -X utf8 qa/smoke.py dist
python -B -X utf8 qa/recovery.py dist
python -B -X utf8 qa/recovery.py dist --after-patch
python -B -X utf8 qa/early_cancel.py dist
python -B -X utf8 qa/governance.py
python -B -X utf8 qa/guard.py
python -B -X utf8 qa/replay_stress.py
python -B -X utf8 qa/bench.py
python -B -X utf8 qa/board.py
python -B -X utf8 qa/package.py
python -B -X utf8 qa/unpack.py
~~~

- 首次构建缺 Cargo 缓存时去掉离线选项。若本机辅助程序不在默认 npm 安装位置，build-core.ps1 可用 -Vendor 传入相同版本 Windows x64 的 vendor/x86_64-pc-windows-msvc 目录。qa/trace.py 按本机 npm 路径查找原版对照，可显式选择 dist command allow deny 三组测试。-VerifyOnly 复核已构建的核心。-Optimize 走上游 release 配置，本次未验证该配置。打包脚本按本次 dev 核心校验。
- core-deps/v8 为 [rusty_v8 固定提交](https://github.com/openai-oss-forks/rusty_v8/tree/90a65f887a0c0f048f3784afbcb320b373c8a2e0) 的 git archive 源码。重建时将对应归档内容直接解到该目录，确保 Cargo.toml 在该层。两个预编译文件来自 [Codex V8 152.2.0](https://github.com/openai/codex/releases/tag/rusty-v8-v152.2.0)，按脚本文件名放入 core-deps。上游校验清单在 upstream/third_party/v8/rusty_v8_152_2_0.sha256。
- 工程源码不依赖安装目录下的 Codex 源码。命令行优先使用 NEXT_FORGE_CODEX，其次取应用旁的 engine/bin/codex.exe。Python 测试会复制两个平台程序到单独测试目录，故测试命令显式指定核心。不要将该环境变量设置为不可信文件。
- 隔离演练的 NEXT_FORGE_LAB_READONLY=1 使指定演练采用只读策略。NEXT_FORGE_LAB_COMMAND=1 额外通过 Codex 调用固定命令，输出标记并退出 7。二者仅用于验证，默认关闭。以上常规回归命令使用本地模型响应。真实模型验证单列在下方。
- [原版对照与检查记录](验证记录.md) · [工作台实测](dist/工作台.png) · [打包清单](dist/SHA256.txt)


校验发行压缩包可运行 `python -B -X utf8 qa/unpack.py`。该测试会解压到独立的中文目录，在未设置核心路径覆盖的情况下，从包内启动本地演练并核对真实文件和请求回执。

## 0.7 复审与范围回归

[范围测试](qa/scope.py) 用真实本地内核与固定模型响应跑五轮。只在新建临时目录模拟原项目。它的第一行定位恢复矩阵要用的本机样本。请使用同一 FORGE_QA_SCRATCH 设置执行两项测试。数据根必须有充足余量。保存的原始结果用于 [汇总脚本](qa/quality070.py)，重跑时另存日志并保留原件。

~~~powershell
python -B -X utf8 qa/scope.py *> verify-scope8.txt
python -B -X utf8 qa/scope_proof.py
python -B -X utf8 qa/restart_matrix.py
python -B -X utf8 qa/blind_views.py freeze
python -B -X utf8 qa/blind_score.py
python -B -X utf8 qa/blind_replay.py
python -B -X utf8 qa/paired.py
node qa/paired-check.cjs
cargo build --locked --offline --release --bins --example io_relay
python -B -X utf8 qa/throughput.py --mixed --jobs 32 --seconds 905 --output repeat-mixed.json *> repeat-mixed.txt
python -B -X utf8 qa/readback.py repeat-mixed.json
~~~

[题目](qa/corpus/cases.json) 与 [标注](qa/corpus/truth.json) 来自独立委托。出题程序不会在回放中运行。判读者按目标和阶段去重后分别判断 [每张卡片](qa/blind_views.py)。编号在每个阶段从 1 开始，如 `python -B -X utf8 qa/blind_views.py plan 1 25`。查看 [固定选择](qa/blind_votes.json)、[各案例决策](qa/blind_frozen.json) 与 [计分规则](qa/blind_score.py)。freeze 核对固定内容，拒绝覆盖不同预测。回放复现已记录的判断，无法生成新判断。不要把这批样本用于调参后再作为盲测数据。浏览器检查需要 qa-results/webcheck 下已有 playwright-core 和本机 Edge。

[独立出题任务复核](qa/author_report.py) 和四线重放仅在本机原记录可用时执行。无需模型请求。--mixed 负载中间会分批发补充指令，最后约 4 秒中断 8 项。控制收据和输出分别核验。可在显示 READY 后另启 `python -B -X utf8 qa/observe_load.py repeat-mixed.txt` 做只读诊断，采样文件不允许覆盖。慢端每 2.5 秒消费一次，快端间隔约 25 毫秒。压测将预警阈值故意调到 1 TiB，本机测试盘低于这一阈值。

## 归档与交付验证

先执行上面的构建、安装到 dist 和格式检查。平台使用 release 配置，私有核心为 dev。主机、命令行和核心程序需匹配。测试根目录默认 qa-results，部分本地用例可用 FORGE_QA_SCRATCH 指定有足够空间的本地磁盘目录。故障注入始终要求专用的 qa-results 子目录和标记。测试日志仅供本机复核，可能含路径和标识。

~~~powershell
python -B -X utf8 qa/archive.py burst
python -B -X utf8 qa/archive.py budget
python -B -X utf8 qa/archive.py quota
python -B -X utf8 qa/assurance.py
cargo build --locked --offline --release --bins --example io_relay
python -B -X utf8 qa/throughput.py --jobs 32 --controls --seconds 30 --output ctrl7f.json *> ctrl7f.txt
python -B -X utf8 qa/readback.py ctrl7f.json
python -B -X utf8 qa/throughput.py --jobs 32 --seconds 120 --output load7.json *> load7.txt
python -B -X utf8 qa/readback.py load7.json
~~~

归档和交付核验使用真实本地命令与固定响应。交付脚本在演练完成后仅将临时数据库指向新建测试原件。压测采用合成进程。双客户端同时发控制和轮询，另有独立的进度订阅。--controls 需要至少 14 秒。保留同名 txt 的第一行作为独立读回的定位依据。[0.6 汇总校验](qa/quality060.py) 固定对应旧版保存的日志、二进制和历史副本。重做实验时另存新结果，避免混入旧数据。

## 压力、并行与版本一致性

先完成上面的双程序和私有核心构建。以下命令仅运行本机固定响应、数据回放或测试进程。强制退出用例只处理本次测试启动的子进程。吞吐用例使用可压缩的模拟编译输出，每个任务每秒 80 块，每块 8192 字节。长测会检查原始负载加 2 GiB 的保守可用空间预算，可通过 --scratch 明确指定测试盘。测试数据保留在独立目录。

~~~powershell
python -B -X utf8 qa/review_race.py
python -B -X utf8 qa/recovery_many.py
python -B -X utf8 qa/stream_proof.py burst
python -B -X utf8 qa/stream_proof.py quota
# 历史故障注入实验依赖专用构建清单，未纳入本版常规复验。
cargo build --locked --offline --release --bins --example io_relay
python -B -X utf8 qa/throughput.py --jobs 32 --seconds 900 --output repeat.json *> repeat.txt
python -B -X utf8 qa/readback.py repeat.json
~~~

[四线施工回放](qa/engineering_report.py) 依赖本机 engineer6.txt 指向的四个工作副本。只审核数据库备份和文件，不接入模型。[旧版汇总脚本](qa/quality.py) 对应 0.5 的日志与摘要。重做真实施工需要显式执行 [并行试验](qa/parallel_engineering.py) 并传 --real-codex --workers=4，会产生真实模型用量。不会自动合入副本修改。

## 0.4 真实施工的离线复核

[三轮施工](qa/platform_live.py)和[受控补丁](qa/controlled_live.py)分别生成 account4.txt 和 controlled5.txt 所指的测试目录。两份日志及目录只在本机保存。要复核本次实际记录，用下列脚本，保留原目录与第一行路径。交付测试复制数据库、工作产物与测试原件，在新的测试目录内模拟冲突和中断。受控补丁核对脚本只读取已录制事件和文件。两者不发起模型请求。

~~~powershell
python -B -X utf8 qa/platform_report.py
python -B -X utf8 qa/controlled_report.py
python -B -X utf8 qa/page.py
node qa/replay-check.cjs
~~~

确有新测试任务时才给 platform_live.py 或 controlled_live.py 传 --real-codex。前者使用账号跑两项并行和一项追问，后者在独立工程对照预先生成的固定文本自动批准一次相符的补丁。重跑会消耗模型额度，调用编号、行为和输出都可能变化。不要覆盖既有原始记录。

## 0.3 真实施工与离线复核

[旧版验证记录](验证记录-0.3.md)列出各场景的版本和结论。以下操作不请求模型，可在保留本机测试材料的环境中重建页面。复核脚本读取本次四份 real-*.txt 指向的独立目录，验证源序号、链摘要、SQLite、工作目录、本轮清单和已检查过的固定 Python 测试，再导出筛选后的页面数据。四次历史运行是固定验收样本，断言含当次真实的调用编号和文件摘要。请保留原始目录，另一次真实运行的编号、分段和策略选择都可能不同。

~~~powershell
python -B -X utf8 qa/live_report.py
npm.cmd install --prefix qa-results/webcheck --no-save --ignore-scripts --no-audit --no-fund playwright-core
node qa/replay-check.cjs
~~~

浏览器回归使用本地 Edge 无头模式和独立配置，在 1310 与 390 像素宽检查所有场景、调用、请求、目录通知及关键跨项跳转。playwright-core 已安装时跳过 npm 步骤。离线页面自身只需浏览器。重新生成发行内容后再执行 qa/package.py 和 qa/unpack.py。

### 主动发起新施工

下面的单条命令会使用本机配置、登录和额度，创建独立的最小 Python 测试工程并委托一轮真实模型施工。没有显式的 --real-codex 选项时脚本会退出。--case 可选 repair、stream、drift、transient。--tools 额外要求尝试动态计划工具。常规构建、启动和隔离演练都不调用该脚本。

~~~powershell
python -B -X utf8 qa/live.py --real-codex --case stream --tools
~~~

运行后检查标准输出首行指向的目录。observed.json 为本轮状态、外部抽样、文件变化和 calls 快照。home 包含数据库、原始调用及文件，保留在本机。为避免混入历史样本，不要把新结果重定向到现有 real-*.txt。

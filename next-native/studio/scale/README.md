# 独立副本的运行和复测

[实测与架构说明](../../实测与架构说明.md)　[汇总数据](data/summary.csv)　[原始输入计数和摘要](data/seed.log)

本机为 Windows 11 专业版 10.0.26300，Intel Core i7-13650HX，系统可见内存约 31.6 GiB。基线和试验状态都在 E 盘同一块 WD PC SN560 NVMe。使用 Rust / Cargo 1.100.1、Python 3.12.6、Cargo release 配置与锁定的依赖。没有新增第三方运行时。机器为共享桌面，未锁频、清空文件缓存或独占系统。不同机器不能直接套用本次绝对耗时。

## 使用

从 next-native-isolated 根目录启动。下面的操作新建一次性演示库，执行本地任务文件和只读查询，未发送模型请求。

```powershell
$bin = (Resolve-Path .\dist\next-studio.exe).Path
$store = Join-Path $env:TEMP ("next-demo-" + [guid]::NewGuid())
& $bin --help
& $bin init $store
& $bin task $store .\studio\samples\arrangement.json
& $bin storage $store
& $bin state $store
```

已有大库先离线复制整个目录，再对独立目录使用下列命令。HOME 为副本路径，SCOPE 是事项编号。新格式只支持新程序，保留原来的整库作为回退。

| 命令 | 作用 |
|---|---|
| `storage HOME [SCOPE]` | 报告当前快照、索引、装配涉及页、活动页包的有效和无效字节，不含旧代和独立正文对象 |
| `partition HOME` | 达到条件才转换，已经分区时无操作 |
| `checkpoint HOME` | 维护窗口重写并校验当前页包，保留旧页包和旧索引，避免破坏既有读者 |
| `parallel HOME JOBS.json` | 沿用原有 1 到 4 路派发，会实际请求模型 |
| `queue HOME JOBS.json` | 明确提交 1 至 128 项互相独立的工作，每项有独立 session、scope 和 prompt。最多同时执行 4 项，局部错误不停止其他项。会实际请求模型 |

模型调用沿用项目已有的登录授权和可用模型检查，没有额外 API 计费回退。队列不接收 trigger 或 dependsOn。它是本次进程的待办列表，未启动项尚未持久化。已发起的执行票、回执和成果由资料库保存。进程被中断时，先核对 state 中的 flight 和交付物再补未完成项，避免盲目重交整批。未知传输结果不会自动重发。工具 catalog 支持 path、bytes、after、through。read_item 和 read_file 续读须带下一位置和原 sha256。

## 离线复测

解压包内 next-native 是复测用的旧版源码和 Atlas 素材子集，next-native-isolated 是独立候选。保留两者相邻关系。全量复测在新建目录生成独立基线和候选，要求本机已有离线 Cargo 依赖、Windows Rust 构建工具和 Python。不要将已有状态目录作为实验目录。准备数 GB 的临时空间供编译、快照和重复工作使用。

```powershell
Set-Location .\next-native-isolated\studio
python ..\qa\run_tests.py native
python ..\qa\run_tests.py scale
```

这两个入口分别运行常规离线验收和规模对照，输出写入独立副本根目录的 `runs`。也可以用 `--output` 指定新的结果目录。请将有价值的原始记录留在结果目录，避免放进以 `.next-work-` 开头的临时目录。成功、失败或 Ctrl+C 均会尝试清理，硬中断由下次受管测试启动时补清。单独执行 `python ..\qa\run_tests.py recover` 可立即检查。原始 cargo test 不经过此流程。详见[自动清理与验证记录](../../测试清理与验证.md)。

若只核算已经交付的 CSV，单独执行 `python .\scale\summarize.py`。此命令会用原始数据重新生成 summary.csv 和 walk-summary.csv。未联网，也不会扫描用户会话。脚本中的 REGRESSION 提示比较交错复测的准备及整轮 P50 与 P95。提交和资源数据也应单独检查。

[历史故障回归脚本](historical.py)另需本机上次 Atlas 归档中的两份真实快照、关联正文及原始任务。可将 LAB 环境变量设到全新实验目录，再运行 `python .\scale\historical.py 上次归档的isolated目录`。脚本只在新的子目录运行。交付包仅带脱敏的数值结果，未包含这份私人归档。本机工作量统计脚本也独立于复测流程，仅需要重新统计时才手动调用。

## 口径

- [生成与计时](bench_board.rs)和[编译注入](instrument.py)只向实验目录里的测试构建添加入口，产品可执行文件没有基准模式。基线使用原始请求构造代码和原本的建票、重读、提交，候选使用实际 admit 与 commit_reply。两版均在内存提供相同的预制工具响应。时间戳导致重新生成的快照摘要会变化，同一轮两个版本共享同一组输入。
- before / after 为主试验，stable0 / stable1 为替换并预读文件后计时。guard0-paired / guard1-paired 为交错试验。原版和候选的 total 含准备及提交，cold 额外包含初始化和配置，四路还含启动、屏障与汇合。prepare 截止到模型调用前的请求准备，排除创建实时日志、远端往返及渲染。commit 包含工具处理和状态提交。重复样本通常复用已经存在的内容对象，连续轨迹和 cold 在新目录中生成新对象。
- 原始时间单位为微秒。每个 case 和 lanes 的第 0 次不计。汇总按升序取第 ceil(p × n) 个值。四路中的每行各有自己的 prepare、commit，total 是整批共享时间，汇总仅取 lane 为 0 的那行。wire 是实际序列化字节。rss 是结束时 Windows 进程工作集字节。root_bytes 是提交后的根文件大小。pack_bytes 是本批追加量。head_added 是根文件净增量，均不代表磁盘总写入量。
- [连续轨迹](data/walk-summary.csv)不在轮间恢复快照。对每个测试运行排除 rep 为 0 的整条预热轨迹。selected 是本地材料账面字节，refs 是进入请求的成果引用数量，answers 是带正文的历史答复数。轨迹中的工具回复全为纯成功提议。此表时间单位仍为微秒。
- 本次原始 CSV 保留交错复测的 block，部分调试日志仅保留测试名称和通过状态。所有输出都在本地。未将单次离线回放解释为模型实际理解、采用或长期自主完成的证明。

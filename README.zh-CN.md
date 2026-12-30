# NEXT Forge & NEXT Native（研发预览源码仓库）

[![CI](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml)
[![NEXT Native: Linux | macOS | Windows](https://img.shields.io/badge/NEXT%20Native-Linux%20%7C%20macOS%20%7C%20Windows-008052.svg)](#快速体验在-linux--macos--windows-上直接运行-next-native)
[![NEXT Forge: Windows x64](https://img.shields.io/badge/NEXT%20Forge-Windows%20x64-0078D6.svg)](#坦诚的边界与开放状态)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust Edition 2024](https://img.shields.io/badge/Rust-2024%20Edition-DEA584.svg)](https://www.rust-lang.org/)

[English](README.md) | **简体中文**

**NEXT Forge 让多个编程智能体协作时少传、少读重复的上下文。** 平台记录受管 Codex 的执行过程。主控只看有关进展，审查者按需核对证据，团队按实际审过的版本作决定。**NEXT Native** 研究如何在项目历史不断增长时保持当前工作的响应速度。

[Forge 怎样减少协作所需的上下文](next-forge/agent-collaboration.zh-CN.md) · [English guide](next-forge/agent-collaboration.md) · [架构与实证](#仓库结构与实证档案入口)

> **日常使用请先看轻量版**：如果你希望零编译负担、直接上手双端额度协作、远程网页端 Agent 桥接以及完整的 [`GOAL` / `Audit` / `Astra` 提示词资产库](https://github.com/geist-dot/prompthelper-companion/tree/main/docs/profiles)，请优先使用轻量主仓库 [`geist-dot/prompthelper-companion`](https://github.com/geist-dot/prompthelper-companion)。

---

## 团队需要共享多少信息？

施工者启动验证，工具成功返回，进程还在运行。另一条命令随后成功退出。**最初那次验证通过了吗？** Forge 能把同一进程的多次取回关联起来。审查者可以直接找到原命令的实际结果，不必翻阅整段施工对话。

| 谁需要知道 | Forge 0.8 能提供什么 |
| --- | --- |
| 同时跟进多项工作的主控 | 精简的进度索引，带工作编号和事件位置。需要时再看某次动作的明细 |
| 中途介入的审查者 | 仅针对指定工作的目标、公开计划、证据线索和待审事项。工具摘要区分仍在运行的进程与已结束的命令 |
| 正在施工的成员 | 主控可将已采纳的复审文档地址送回当前轮。依据变化时，旧意见不能直接生效 |
| 准备交付的团队 | 已配置的验收条件针对具体候选版本。运行成功、批准和写回原项目分别确认 |

平台可以持续记录，无需另一个模型逐条跟读。[两个实例](next-forge/agent-collaboration.zh-CN.md)解释了哪些材料可以省去，哪些仍需核对。后续研发版的案例与当前公开源码分开标注。现有数据不足以给出适用于各类任务的团队总 token 节省比例。

## 两项 Rust 工程

| 目录 | 版本 | 核心职责 | 关键实证结果 |
| --- | --- | --- | --- |
| [next-forge/](next-forge/README.md) | `0.8.0` | 执行记录、限定范围的复审、待审补丁控制、候选版本验收 | [200 对构造案例](next-forge/dist/范围控制与复审实测.md)中，只读终稿可识别 75/200 个偏航案例。结合最新计划、范围和待审补丁可在执行前识别 150/200 个，再加入题目提供的行为证据可识别 200/200 个。另有[恢复测试](next-forge/验证记录.md)覆盖 34 处故障点、10,000 次进程异常退出 |
| [next-native/](next-native/实测与架构说明.md) | `0.2.1-isolated` | **零第三方依赖核心库 + 分区不可变页存储引擎（`NEXTDB03`）**，切断历史工程膨胀对多路并发监视的拖累 | 100 倍背景工程（5,616 份成果）下逻辑状态读取减少 **99.40%**（56.4 MB → 340 KB）；单路准备 P50 从 997.9 ms 降至 **8.6 ms**；四路并发整批 P50 从 5,007.8 ms 降至 **87.8 ms** |

---

## 仓库结构与实证档案入口

- **`next-forge/`**：
  - [架构与重建说明](next-forge/README.md) · [0.8.0 验证记录](next-forge/验证记录.md) · [0.7.0 留档](next-forge/验证记录-0.7.md)
  - [实时施工监听实证](next-forge/dist/施工监听.md) · [200 对范围控制与复审实测](next-forge/dist/范围控制与复审实测.md) · [使用与接口文档](next-forge/dist/使用说明.md)
  - 离线交互复盘页面（克隆后可直接用浏览器打开，不联网、不消耗额度）：`next-forge/dist/偏航复审.html`、`next-forge/dist/真实施工复盘.html`、`next-forge/dist/平台实测.html`
  - 核心补丁：`next-forge/codex-forge.patch`（基于上游 `openai/codex` `rust-v0.177.4` 提交 `50c90d2e9294930c2a5ee77eb106498f1e2a096e`，本仓库不含上游完整源码树与预编译 V8/可执行文件，需按 [next-forge/README.md](next-forge/README.md) 自行克隆上游并应用补丁）
- **`next-native/`**：
  - [当前工作与历史隔离实测报告](next-native/实测与架构说明.md) · [受管测试清理与验证说明](next-native/测试清理与验证.md)
  - 零第三方依赖核心实现：`next-native/src/`；分区存储与调度实现：`next-native/studio/src/`

---

## 快速体验：在 Linux / macOS / Windows 上直接运行 `next-native`

`next-native`（零第三方依赖核心库）与 `next-studio`（`NEXTDB03` 分区不可变页存储与调度引擎）已原生支持 **Linux、macOS 与 Windows**，只需标准 Rust 工具链即可直接编译测试，无需 V8、GPU 驱动或上游 Codex 补丁：

```bash
# 零依赖核心库
cd next-native && cargo test --locked

# 分区存储与调度引擎（同时验证默认与纯离线特性）
cd studio && cargo test --locked && cargo test --locked --no-default-features
```

---

## 坦诚的边界与开放状态

1. **平台分工**：`next-native/` 已在 **Ubuntu Linux、macOS 与 Windows 三平台**通过云端 CI 验证（核心存储、分区页与离线调度均跨平台；`account.rs` 中的 Windows DPAPI 凭据加密在非 Windows 下默认安全拒绝）。完整的 `next-forge/` 桌面轨道工作台与 `codex-forge.patch` 继续维持 **Windows x64** 研发预览。
2. **已知未达标项**：`NEXT Forge 0.8.0` 在 32 路高并发混合压力下数据完整性（SHA-256 逐块核对）通过，但事件可见延迟 P95 为 **928 ms**、P99 为 **1,500 ms**，高于 250 ms / 1,000 ms 的预期目标。
3. **发布范围**　此处公开的是 Forge 0.8 基础能力。动态组队和新人入场审计属于后续研发案例。通用云作业监听与自动唤醒对话不在本版交付范围内。

欢迎对这些底层机制或提示词编排感兴趣的开发者直接拿走源码、运行本地离线演练与回归测试，并通过 Issues / PR 一起探讨更优的多智能体实时协作架构。

本项目自有源码采用 [MIT 许可证](LICENSE)；如按说明构建 `codex-forge.patch` 对应的上游 Codex 核心，请同时遵守上游 `openai/codex`（Apache-2.0）及相关第三方依赖许可证。

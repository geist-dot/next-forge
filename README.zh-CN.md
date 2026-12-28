# NEXT Forge & NEXT Native（研发预览源码仓库）

[![CI](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml)
[![NEXT Native: Linux | macOS | Windows](https://img.shields.io/badge/NEXT%20Native-Linux%20%7C%20macOS%20%7C%20Windows-008052.svg)](#快速体验在-linux--macos--windows-上直接运行-next-native)
[![NEXT Forge: Windows x64](https://img.shields.io/badge/NEXT%20Forge-Windows%20x64-0078D6.svg)](#坦诚的边界与开放状态)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust Edition 2024](https://img.shields.io/badge/Rust-2024%20Edition-DEA584.svg)](https://www.rust-lang.org/)

[English](README.md) | **简体中文**

## NEXT Forge 0.9.0-preview.6

[预览指南](next-forge/PREVIEW.md) · [验收摘要](next-forge/preview/verification-summary.json) · [源码预发布](https://github.com/geist-dot/next-forge/releases/tag/v0.9.0-preview.6)

可信的 Windows x64 Forge 工程可以在创建委托时选定独立复验。每个版本封存后单独验证，审查者直接收到对应凭据。明确的测试失败经监察、退修和新版复验后再送审。外部主控保留最终批准权。页首 CI 徽章对应默认分支，本版结果来自本机受管验收。

本仓库公开 [`geist-dot/prompthelper-companion`](https://github.com/geist-dot/prompthelper-companion) 背后的下一代原生 Rust 实验源码与一手实证数据，面向对**实时施工监听、在途审查顾问并发纠偏、以及低延迟多路存储底座**感兴趣的开发者。

> **日常使用请先看轻量版**：如果你希望零编译负担、直接上手双端额度协作、远程网页端 Agent 桥接以及完整的 [`GOAL` / `Audit` / `Astra` 提示词资产库](https://github.com/geist-dot/prompthelper-companion/tree/main/docs/profiles)，请优先使用轻量主仓库 [`geist-dot/prompthelper-companion`](https://github.com/geist-dot/prompthelper-companion)。

---

## 我们为什么要造这两个底层引擎？

在用主控 Agent 调度施工 Agent 的过程中，仅靠“事后独立审查”仍然存在滞后：施工模型可能在中途偏航、在授权目录内引入越界行为，或测试通过后又顺手改写文件。

我们的目标是用一个独立的**「审查顾问」**对话，在施工对话运行 Token 流、公布计划、申请工具与补丁的**同时**进行实时监视，在错误变更落盘前就完成介入纠偏或原子否决，并在写回原项目前经由不可绕过的候选门禁验收。

为了不让平台本身的观测与存储拖垮并行协作，我们把这一轮攻坚拆成两个独立 Rust 工程：

| 目录 | 版本 | 核心职责 | 关键实证结果 |
| --- | --- | --- | --- |
| [next-forge/](next-forge/README.md) | `0.9.0-preview.6` | [委托、监察、独立复验与成品审查](next-forge/PREVIEW.md) | 301 项通过，1 项 GPU 测试跳过。首次通过与失败退修两条流程均零求助交付。 |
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
3. **调度策略**由项目选择。当前支持小型和完整两种角色结构。演练使用脚本模拟模型回复，文件改动与测试由本机实际执行。

欢迎对这些底层机制或提示词编排感兴趣的开发者直接拿走源码、运行本地离线演练与回归测试，并通过 Issues / PR 一起探讨更优的多智能体实时协作架构。

本项目自有源码采用 [MIT 许可证](LICENSE)；如按说明构建 `codex-forge.patch` 对应的上游 Codex 核心，请同时遵守上游 `openai/codex`（Apache-2.0）及相关第三方依赖许可证。

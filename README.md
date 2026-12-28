# NEXT Forge & NEXT Native (Rust Research Preview)

[![CI](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml/badge.svg)](https://github.com/geist-dot/next-forge/actions/workflows/ci.yml)
[![NEXT Native: Linux | macOS | Windows](https://img.shields.io/badge/NEXT%20Native-Linux%20%7C%20macOS%20%7C%20Windows-008052.svg)](#quick-start-run-next-native-on-linux--macos--windows)
[![NEXT Forge: Windows x64](https://img.shields.io/badge/NEXT%20Forge-Windows%20x64-0078D6.svg)](#honest-boundaries--status)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust Edition 2024](https://img.shields.io/badge/Rust-2024%20Edition-DEA584.svg)](https://www.rust-lang.org/)

**English** | [简体中文](README.zh-CN.md)

## NEXT Forge 0.9.0-preview.6

[Preview guide](next-forge/PREVIEW.md) · [Verification summary](next-forge/preview/verification-summary.json) · [Source release](https://github.com/geist-dot/next-forge/releases/tag/v0.9.0-preview.6)

On Windows x64, trusted Forge projects can opt into an offline test for every sealed revision. The reviewer receives evidence for that revision. A failed assertion goes through inspection and repair before a fresh check. External owners retain final approval. The CI badge above covers the default branch. The preview results below come from local managed runs.

This repository publishes the next-generation native Rust research source code and empirical benchmarks behind [`geist-dot/prompthelper-companion`](https://github.com/geist-dot/prompthelper-companion), focused on **live execution monitoring, an in-flight Review Advisor for real-time drift interception, and a low-latency partitioned storage engine**.

> **Looking for the lightweight everyday edition?**  
> If you want zero-compilation setup, local multi-agent quota coordination, the remote OAuth 2.0 + PKCE MCP bridge, and the standalone [`GOAL` / `Audit` / `Astra` prompt asset library](https://github.com/geist-dot/prompthelper-companion/tree/main/docs/profiles), start with [`geist-dot/prompthelper-companion`](https://github.com/geist-dot/prompthelper-companion).

---

## Why We Built These Two Rust Engines

When a controller agent orchestrates a builder agent, *post-hoc* auditing is often too late: a coding model can silently drift from the user's intent, add out-of-scope behavior inside an allowed directory, or modify files again after tests pass.

Our goal is to run an independent **Review Advisor** conversation concurrently alongside the builder's live token stream, published plans, and patch requests—enabling real-time oversight, atomic rejection of drifting patches *before* execution, and non-bypassable candidate release clearance before anything touches the original project.

To ensure platform observation and state persistence never bottleneck parallel execution, we split this research line into two independent Rust projects:

| Directory | Version | Core Responsibility | Key Empirical Results |
| --- | --- | --- | --- |
| [next-forge/](next-forge/README.md) | `0.9.0-preview.6` | [Delegation, inspection, independent verification and review](next-forge/PREVIEW.md) | 301 passed, one GPU test skipped. Both the first-pass and repair scenarios reached delivery with zero requests for help. |
| [next-native/](next-native/实测与架构说明.md) | `0.2.1-isolated` | **Zero-dependency core crate + partitioned immutable-page storage (`NEXTDB03`)** to stop historical project bloat from slowing down concurrent observation | At **100x background project scale** (5,616 artifacts, 145,696 dependencies): logical state reads cut by **99.40%** (56.4 MB → 340 KB); single-turn prepare P50 dropped **997.9 ms → 8.6 ms** (-99.14%); 4-way concurrent batch P50 dropped **5,007.8 ms → 87.8 ms** (-98.25%). |

---

## Key Architecture & Empirical Reports

- **`next-forge/`**
  - Build & architecture guide: [next-forge/README.md](next-forge/README.md) · [0.8.0 Verification](next-forge/验证记录.md) · [0.7.0 Archive](next-forge/验证记录-0.7.md)
  - Empirical reports: [Live Execution Tracing](next-forge/dist/施工监听.md) · [200-Pair Scope Control & Review Benchmark](next-forge/dist/范围控制与复审实测.md) · [Usage & JSON Interface](next-forge/dist/使用说明.md)
  - **Offline Interactive Replay Pages** (clone and open locally in any browser—no network, no API quota): `next-forge/dist/偏航复审.html`, `next-forge/dist/真实施工复盘.html`, `next-forge/dist/平台实测.html`
  - **Custom Kernel Patch**: `next-forge/codex-forge.patch` (anchored to upstream `openai/codex` `rust-v0.177.4`, commit `50c90d2e9294930c2a5ee77eb106498f1e2a096e`). Upstream source trees and prebuilt V8/binaries are excluded from this repository; see [next-forge/README.md](next-forge/README.md) for reproduction instructions.
- **`next-native/`**
  - Benchmarks & architecture: [Isolation & Scale Benchmark](next-native/实测与架构说明.md) · [Managed Test Cleanup Verification](next-native/测试清理与验证.md)
  - Zero-dependency core crate: `next-native/src/`; partitioned board & scheduling studio: `next-native/studio/src/`

---

## Quick Start: Run `next-native` on Linux / macOS / Windows

`next-native` (zero-dependency core) and `next-studio` (partitioned `NEXTDB03` storage & scheduling engine) build and pass their full test suites natively on **Linux, macOS, and Windows** with standard Rust stable—no V8, GPU driver, or upstream Codex patch required:

```bash
# Zero-dependency core crate
cd next-native && cargo test --locked

# Partitioned storage & studio (both default and offline feature builds)
cd studio && cargo test --locked && cargo test --locked --no-default-features
```

---

## Honest Boundaries & Status

We disclose our real measured limits rather than overselling:

1. **Platform Split**: `next-native/` builds and passes CI on **Ubuntu Linux, macOS, and Windows** (offline storage, partitioned pages, and scheduling logic are cross-platform; Windows DPAPI credential sealing in `account.rs` intentionally fails closed off Windows). The full `next-forge/` GUI workbench and `codex-forge.patch` remain a **Windows x64** research preview.
2. **Unmet Tail Latency Under Extreme Concurrency**: Under 32-way concurrent fault-injection stress, `NEXT Forge 0.8.0` passed 100% block-level SHA-256 data integrity readback, but visibility tail latency hit **P95 928 ms / P99 1,500 ms** (above our 250 ms / 1,000 ms targets).
3. **Scheduling policy** remains a project choice. The preview supports small and full role structures. The demonstrations use scripted model replies and real local tool execution.

---

## License

Original source code in this repository is licensed under the [MIT License](LICENSE). If you apply `codex-forge.patch` to build the patched upstream Codex core, please also comply with upstream `openai/codex` (Apache-2.0) and third-party dependency licenses.

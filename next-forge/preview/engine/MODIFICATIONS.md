# NEXT Forge local development build

The codex.exe in bin is a locally modified build of [OpenAI Codex rust-v0.177.4](https://github.com/openai/codex/tree/50c90d2e9294930c2a5ee77eb106498f1e2a096e). It is a private engineering preview. See LICENSE and NOTICE for upstream terms and attribution.

NEXT Forge added an opt-in per-instance journal in the CLI and the Rust core. The changes cover invocation identifiers, policy and attempt events, patch and command summaries, turn lifecycle, tool history and Responses encoding metadata. The build points to local sources for the pinned V8 revision. Changes are provided in the source workspace as codex-forge.patch and the observer crate.

The package layout, Code Mode helper, Windows sandbox helpers and bundled ripgrep executable are from the matching local 0.177.4 Windows x64 package. This distribution is scoped to the Forge app-server workflow. It omits voice resources.


Forge 0.3.0 adds opt-in observations for Code Mode execution, waits and nested dispatch, unified execution session polls, local patch effect digests, encoded request structure, proposals and provider stream lifecycle. Response identifiers are recorded as fingerprints. A wrapper can transform a child result. A completed response does not attest to a remote request body digest. The observing client is built in the development profile. No change to the system Codex installation is required.

Forge 0.4.0 records request text-part metadata, roles, positions and fingerprints in the optional local journal. An opt-in launch ticket connects the private core to its local supervisor. The modified dispatcher consults a per-invocation decision before routing covered tools, including nested Code Mode invocations. A generation limit may reject a new model attempt. Decisions, handler entry and subsequent effects are separate events. This control does not broaden sandbox permissions or intercept every OS call. The platform and the core are separate builds. The bundled core remains a development build.

Forge 0.5.0 adds opt-in command stream measurements at collection, subscription, emission and text conversion. The unified execution watcher takes an early subscription and batches short chunks during recording. The Windows pipe readers for driver-backed execution now use bounded single-reader channels in both Windows backends. They wait for capacity on dedicated reader threads. Existing broadcast drivers retain the earlier interface. The public event budget still applies. This does not change the Windows permission policy or replace the installed system CLI.

Forge 0.6.0 adds optional collection of raw command bytes before public stream clipping. The launcher must explicitly request a per-process byte allowance. The private core advertises the allowance, queues bounded pages, compresses when useful and uses Windows user-scoped DPAPI for storage. Source records contain archive metadata and digests only. Archives are local to the workspace data directory. Public stream and model output limits remain in effect.

# How NEXT Forge limits shared context

[简体中文](agent-collaboration.zh-CN.md) · [Repository overview](../README.md) · [Forge 0.8 implementation guide](README.md)

A controller wants to know whether a check passed. A reviewer needs to see what changed since approval. A worker needs one decision about the next patch. Sending all three agents the same transcript makes each of them reconstruct a different answer.

**Forge keeps the execution record on the host and lets each participant ask a smaller question.** An agent can follow a work item, inspect a particular call or submit a review without another model continuously reading the worker's output.

## What the published 0.8 source supports

| Team question | What to read first | When to go deeper |
| --- | --- | --- |
| Which jobs changed? | The local `pulse` index carries a cursor and short records with a work ID, revision, event number, time and kind. It omits high-frequency output fragments. | Use the separate `events` cursor for a particular job. A local operator can request evidence by sequence number. |
| Did that command finish? | The work-scoped `forge_calls` view connects tool dispatch, process sessions, follow-up reads and exit status. It leaves out raw commands, paths and output. | Inspect the underlying receipt if the command is still pending, the output was truncated or the evidence is incomplete. |
| What should I review? | `forge_status` supplies bounded excerpts, evidence pointers, pending action metadata and a review token for one job. | Use `forge_briefing` or `forge_events` for context. Submit a review through `forge_review`. The controller decides how to act. |
| Does the advice still apply? | The review refers to an observed work state. If the basis changes, obtain a fresh observation. | With a matching observation and a still-pending patch, the controller can accept the review, reject that patch and queue the document address in one transaction. Delivery and the worker's response are separate matters. |
| Can the next job start? | On work with release rules, check approval for the specific candidate. | Check the final files, required evidence and review decisions before writing back. A later review can invalidate approval. Revocation cannot stop work already started. |

See the [local CLI and scoped MCP interfaces](dist/使用说明.md), [review observations](src/observation.rs), [tool authorization](src/guard.rs) and [candidate checks](src/clearance.rs). The local CLI has broader access than the work-scoped advisor. Give an agent only the access it needs.

## How the host gets the evidence

1. The [driver](src/driver.rs) reads public Codex app-server events for the bound thread and turn. These include published plans, tool activity, command output and file changes. Private reasoning is excluded.
2. The [source monitor](src/monitor.rs) checks records emitted by the patched core against the execution instance, process, source sequence and preceding checksum. Public events and core records can arrive in different orders.
3. The [call view](src/calls/link.rs) follows identifiers across tool calls and later reads. It checks which portions of the output reached the subscriber, public interface and store. A gap or a truncated stream matters even when a tool reports success.
4. File observations and candidate manifests give reviewers another way to check what changed. A directory notification alone cannot identify who changed a file.

These guarantees depend on the managed execution path. Forge cannot reconstruct activity it never captured. Full raw command archives require an explicit budget and remain separate from the advisor feed.

## Two examples from later development builds

These are observations from two historical runs with real models on engineering tasks. The public checkout contains **Forge 0.8**. The later team scheduler and entry-audit workflow described below are not included in that checkout. The examples use aggregate measurements and omit private transcripts and work files.

### A successful tool return while the command was still running

A worker started a verification process. The first tool call succeeded and returned 195 bytes with the process still pending. A different command then exited with code 0. Roughly 47 seconds after the first return, a follow-up read of the original process returned another 4,772 bytes and exit code **1**.

The two public fragments reconstructed 4,967 bytes. The stored content matched the original capture and the public receipt. A reviewer could follow the original process and distinguish a failed check from a failed attempt to collect its output. This run still used a follow-up read.

### A new reviewer with a small initial briefing

In another run, the host had recorded 2,660 worker events when it prepared the new reviewer's first material. The reviewer got the original goal, scope, acceptance criteria, a read-only project snapshot and a bounded account of execution. The previous team's explanation was withheld until the reviewer had recorded an independent assessment.

| Measured object | Size in UTF-8 bytes |
| --- | ---: |
| Worker event bodies in the database, excluding separately stored blocks | 2,695,815 |
| Entire first context-tool response, including the task description | 5,633 |
| Execution facts inside that response | 706 |

The facts covered elapsed work, command outcomes, file activity, the snapshot identifier and the scope of the count. The reviewer could inspect the files and found an input-validation issue despite 19 successful commands.

**These are three different objects.** The database includes repeated bookkeeping. The tool response excludes the rest of the prompt, file reads and subsequent turns. Dividing the sizes would not measure token savings. The example demonstrates selective handoff. We have no matched estimate of total team token savings or cost across workloads.

## What has been measured

- **Output completeness.** In a [0.5 local command test](dist/运行质量实测.md), a roughly 4 MiB stream initially lost 77,596 bytes at the subscriber. After changes to subscription timing, batching and buffering, four simultaneous streams of 4,195,366 bytes each matched their expected digests. The model responses in this test were fixed locally.
- **Parallel capture.** A [0.7 simulated load](验证记录-0.7.md) ran 32 producers for 15 minutes. Independent readback confirmed order and checksums for 2,314,526 blocks. This counts simulated producers, not live model sessions.
- **Limits under load.** A [separate 0.8 mixed stress run](验证记录.md) verified 305,130 blocks. Progress visibility reached 928 ms at P95 and 1,500 ms at P99, above both targets. Reliable retention does not guarantee immediate intervention.
- **Relevance to review.** In [200 constructed pairs](dist/范围控制与复审实测.md), examining the latest plan, scope and proposed patch exposed 150 of 200 deviations before execution. A final-answer review identified 75. The comparison concerns available evidence. It does not measure the live intervention rate.

## Where the design could go next

A controller could specify which future changes invalidate an approval, such as two successful jobs using incompatible input versions. A host with trustworthy input records could preserve both receipts and ask the responsible agent for one decision. This requires a source for the actual inputs, an authorized way to hold dependent submissions and a host capable of resuming the session. General cloud-job subscriptions and automatic agent wake-up remain design directions.

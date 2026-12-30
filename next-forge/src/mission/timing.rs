//! On-demand, read-only diagnostics. Never charge overlapping roles twice
//! against elapsed time, or infer network downtime from a retry notice.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
mod ledger;
mod turns;
use ledger::Ledger;

struct Span {
    start: i64,
    end: i64,
    kind: &'static str,
}

impl Span {
    fn overlap(&self, from: i64, to: i64) -> i64 {
        (self.end.min(to) - self.start.max(from)).max(0)
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Role {
    turns: u64,
    queued_ms: i64,
    setup_ms: i64,
    run_ms: i64,
    finish_ms: i64,
    retry_notices: u64,
    requests: u64,
    request_failures: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Execution {
    request_only: i64,
    tool_only: i64,
    overlap: i64,
    other: i64,
}

#[derive(Default)]
struct Activity {
    trace: turns::Trace,
    execution: Execution,
    failed_request_ms: i64,
    after_notice_ms: i64,
    roles: BTreeMap<String, Role>,
    timeline: Vec<Value>,
    spans: Vec<Span>,
}

impl Activity {
    fn add(&mut self, kind: &'static str, start: i64, end: i64) -> i64 {
        if end <= start {
            return 0;
        }
        self.spans.push(Span { kind, start, end });
        end - start
    }

    fn partition(&mut self, l: &Ledger) -> BTreeMap<&'static str, i64> {
        // A suspended mission stays paused even if a running turn winds down.
        // Within active phases count a queue only when no role is busy.
        const ORDER: [&str; 12] = [
            "held",
            "paused",
            "decision",
            "blocked",
            "ready",
            "peer",
            "verifying",
            "running",
            "starting",
            "finishing",
            "queued",
            "other",
        ];
        let mut edges = BTreeMap::<i64, Vec<(&str, i32)>>::new();
        for p in l.phases.iter().chain(self.spans.iter()) {
            edges.entry(p.start).or_default().push((p.kind, 1));
            edges.entry(p.end).or_default().push((p.kind, -1));
        }
        let mut totals: BTreeMap<_, _> = ORDER.into_iter().map(|k| (k, 0)).collect();
        let mut active = BTreeMap::<&str, i32>::new();
        let mut previous = l.start;
        for (at, changes) in edges {
            let kind = ORDER
                .into_iter()
                .find(|&k| active.get(k).copied().unwrap_or_default() > 0)
                .unwrap_or("other");
            *totals.get_mut(kind).unwrap() += at - previous;
            if kind == "running" {
                let present = |k: &str| active.get(k).copied().unwrap_or_default() > 0;
                let duration = at - previous;
                match (present("request"), present("tool")) {
                    (true, true) => self.execution.overlap += duration,
                    (true, false) => self.execution.request_only += duration,
                    (false, true) => self.execution.tool_only += duration,
                    (false, false) => self.execution.other += duration,
                }
                if present("failedRequest") {
                    self.failed_request_ms += duration;
                }
                if present("afterNotice") {
                    self.after_notice_ms += duration;
                }
            }
            for (k, delta) in changes {
                *active.entry(k).or_default() += delta;
            }
            previous = at;
        }
        totals
    }
}

fn duration(ms: i64) -> String {
    match ms {
        0 => "0 秒".into(),
        1..1000 => format!("{ms} 毫秒"),
        1000..60000 => format!("{:.1} 秒", ms as f64 / 1000.0),
        _ => {
            let tenths = (ms + 50) / 100;
            format!(
                "{} 分 {}.{} 秒",
                tenths / 600,
                tenths / 10 % 60,
                tenths % 10
            )
        }
    }
}

fn lines(
    m: &Mission,
    l: &Ledger,
    a: &Activity,
    totals: &BTreeMap<&str, i64>,
    notices: u64,
) -> Vec<String> {
    let mut lines = vec![format!(
        "总历时 {}　回合执行 {}　仅排队 {}　重试提示 {} 条",
        duration(l.end - l.start),
        duration(totals["running"]),
        duration(totals["queued"]),
        notices
    )];
    let parts = [
        ("starting", "启动"),
        ("finishing", "收尾"),
        ("verifying", "机器复验"),
        ("decision", "待答复"),
        ("ready", "待验收"),
        ("peer", "待外部材料"),
        ("held", "暂缓"),
        ("paused", "暂停"),
        ("blocked", "其他阻塞"),
        ("other", "其余及未归类"),
    ]
    .into_iter()
    .filter(|(k, _)| totals[k] > 0)
    .map(|(k, name)| format!("{name} {}", duration(totals[k])))
    .collect::<Vec<_>>();
    if !parts.is_empty() {
        lines.push(parts.join("　"));
    }
    let t = &a.trace;
    let x = &a.execution;
    if t.requests > 0 || t.tool_calls > 0 {
        lines.push(format!(
            "执行期间　仅请求 {}　仅工具 {}　两者同时 {}　其余 {}",
            duration(x.request_only),
            duration(x.tool_only),
            duration(x.overlap),
            duration(x.other)
        ));
        lines.push(format!(
            "请求 {} 次　响应完成 {} 次　打开响应流失败 {} 次　响应失败 {} 次　未见结束 {} 次",
            t.requests,
            t.completed,
            t.stream_failed,
            t.response_failed,
            t.requests - t.completed - t.stream_failed - t.response_failed
        ));
        if t.stream_failed + t.response_failed > 0 {
            lines.push(format!(
                "从发起到报告失败的请求区间共覆盖 {}，已计入执行时间。",
                duration(a.failed_request_ms)
            ));
        }
    }
    if t.next_requests > 0 {
        lines.push(format!("{} 条重试提示后观测到 {} 次后续请求，提示至下次编码的间隔去重后共 {}，可与其他用时重叠。",t.notices_with_next_request,t.next_requests,duration(a.after_notice_ms)));
    }
    if t.gaps || t.missing_turns > 0 {
        lines.push("部分回合缺少完整的请求或工具记录，仅统计能配对的区间。".into());
    }
    for (role, name) in [
        (
            "lead",
            if m.supervision.as_ref().is_some_and(|s| s.lead_controls()) {
                "施工兼主控"
            } else {
                "施工"
            },
        ),
        ("controller", "主控"),
        ("builder", "协作施工"),
        ("inspector", "监察"),
        ("consult", "协查"),
        ("review", "独立审查"),
    ] {
        if let Some(r) = a.roles.get(role) {
            lines.push(format!(
                "{} {} 轮　执行 {}　排队 {}　请求失败 {}/{}　重试提示 {} 条",
                name,
                r.turns,
                duration(r.run_ms),
                duration(r.queued_ms),
                r.request_failures,
                r.requests,
                r.retry_notices
            ));
        }
    }
    for q in &l.questions {
        let mut row = format!("第 {} 次求助", q.request);
        if let Some(ms) = q.after_turn_ms {
            row.push_str(&format!("　施工结束后 {} 进入待答复", duration(ms)));
        }
        if q.used_early_answer {
            row.push_str("　已采用提前答复");
        } else if q.expired_at.is_some() {
            row.push_str("　提前答复已失效");
        } else if q.queued_at.is_some() {
            row.push_str("　已登记提前答复");
        }
        if let Some(ms) = q.decision_ms {
            row.push_str(&format!("　待答复 {}", duration(ms)));
        }
        if q.answered_at.is_some() {
            row.push_str("　已答复");
        }
        lines.push(row);
    }
    lines.push("各角色用时可重叠。请求包含服务处理与传输，重试提示无法确定断线次数或时长。".into());
    if l.partial {
        lines.push("记录不完整，仅列可核对的用时，缺失的区间无法归因。".into());
    }
    lines
}

pub(super) fn snapshot(c: &Connection, m: &Mission) -> Result<Value> {
    let mut l = Ledger::read(c, m, now())?;
    let mut a = Activity::default();
    turns::collect(c, m, &mut l, &mut a)?;
    let totals = a.partition(&l);
    let notices: u64 = a.roles.values().map(|r| r.retry_notices).sum();
    let turns: u64 = a.roles.values().map(|r| r.turns).sum();
    let lines = lines(m, &l, &a, &totals, notices);
    a.timeline
        .sort_by_key(|v| v["eligibleAt"].as_i64().or_else(|| v["claimedAt"].as_i64()));
    let omitted = a.timeline.len().saturating_sub(128);
    a.timeline.drain(..omitted);
    Ok(
        json!({"id":m.id,"epoch":m.epoch,"phase":m.phase,"startedAt":l.start,"asOf":l.end,
        "elapsedMs":l.end-l.start,"partial":l.partial,"historyRows":l.rows,
        "exclusiveMs":totals,"turns":turns,"retryNotices":notices,"roles":a.roles,
        "executionMs":a.execution,"trace":a.trace,"failedRequestCoverageMs":a.failed_request_ms,
        "noticeToNextRequestCoverageMs":a.after_notice_ms,
        "questions":l.questions,"timeline":a.timeline,"omitted":omitted,"lines":lines}),
    )
}

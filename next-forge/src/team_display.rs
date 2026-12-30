//! Shared by the console and desktop. Dispatch and admission belong to Forge.
use next_forge::{clean, clip, text};
use serde_json::Value;

pub(super) const LIGHT_HINT: &str = "适合范围明确、工作量不确定的任务。1 人施工，另有独立终审。有效施工满 3 分钟只记录，满 10 分钟由平台安排独立审计。先纠偏再定岗。整单限 10 回合，最多修正 2 次。";

// A creation shortcut for the regular team scheduler. Do not infer this
// preset from a live roster, which may already have changed.
pub(super) fn light(request: &mut Value) -> anyhow::Result<()> {
    opening(1, true, 2, 10, request["peer"] == true)?;
    let fields = serde_json::json!({
        "structure":"team", "startRoles":1, "maxRoles":6, "threeMinutes":45,
        "teamTurns":10, "windowTurns":10, "maxFixes":2, "review":true
    });
    for (key, value) in fields.as_object().unwrap() {
        request[key] = value.clone();
    }
    Ok(())
}

pub(super) fn opening(
    start: usize,
    review: bool,
    fixes: usize,
    turns: usize,
    peer: bool,
) -> anyhow::Result<String> {
    if let Err(error) = next_forge::team_opening(start, review, fixes, turns, peer) {
        if start == 6 && fixes > 1 {
            anyhow::bail!("{error}。6 人开工须明确选择 0 或 1 次退修（--fixes 0 或 --fixes 1）");
        }
        return Err(error);
    }
    let reserve = if review || start > 1 { 1 + fixes } else { 0 };
    let limit = 8 - reserve.max(2);
    let minimum = start + usize::from(start > 1) + fixes + reserve + usize::from(peer);
    Ok(format!(
        "退修 {fixes} 次 · 预留 {reserve} 个独立终审 · 当前常规最多 {limit} 个 · 累计最多 8 个对话 · 至少 {minimum} 回合"
    ))
}

fn value(v: &Value) -> String {
    let s = v.as_str().map(str::to_owned).unwrap_or_else(|| {
        if v.is_null() {
            "待核对".into()
        } else {
            v.to_string()
        }
    });
    clip(&clean(&s).replace(char::is_control, " "), 900)
}

fn duration(ms: &Value) -> String {
    match ms.as_u64() {
        Some(n) => format!("{:02}:{:02}", n / 60_000, n / 1000 % 60),
        None => "待核对".into(),
    }
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn stamp(at: u64) -> String {
    let ms = (at % 86_400_000 + 8 * 3_600_000) % 86_400_000;
    format!(
        "北京时间 {:02}:{:02}:{:02}.{:03} · 时间戳 {at} 毫秒",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub(super) fn unlock(t: &Value) -> Option<String> {
    let at = t["budget"]["nextUnlockAt"].as_u64()?;
    Some(format!("滚动窗口下次释放 · {}", stamp(at)))
}

fn reconnecting(timing: &Value) -> bool {
    timing["asOf"].is_number()
        && rows(&timing["members"]).iter().any(|member| {
            rows(&member["waits"]).iter().any(|span| {
            matches!(rows(span), [kind, _, end] if kind == "retry" && end == &timing["asOf"])
        })
        })
}

fn forecast_label(f: &Value) -> &'static str {
    if f["estimatesMs"]
        .as_object()
        .is_none_or(|est| est.is_empty())
    {
        "未给估时，仅滚动窗口下界"
    } else if f["incomplete"] == true {
        "排期信息不全，仅已知下界"
    } else {
        "按分项估时推算"
    }
}

pub(super) fn audit_phase(t: &Value) -> &str {
    if !text(t, "auditLabel").is_empty() {
        return text(t, "auditLabel");
    }
    if t["obligation"]["stage"] == "queued"
        || rows(&t["members"])
            .iter()
            .any(|p| p["role"] == "auditor" && matches!(text(p, "status"), "queued" | "starting"))
    {
        "审计待启动"
    } else {
        "入场审计中"
    }
}

fn stage(t: &Value) -> &str {
    match text(&t["obligation"], "stage") {
        "pending" => "待调度",
        "queued" | "audit" => audit_phase(t),
        "correction" => "待纠偏复核",
        "correcting" => "纠偏中",
        "handoff" if !text(t, "auditLabel").is_empty() => text(t, "auditLabel"),
        "handoff" => "试岗交接",
        "decision" => "待定岗",
        "escalated" => "待实际控制者裁定",
        "resolved" => "已结清",
        "internal" => "在队复核",
        "blocked" => "组队受阻",
        _ => "待核对",
    }
}

/// Four stable rows. Only the second and fourth rows contain running clocks.
pub(super) fn summary(t: &Value) -> Option<[String; 4]> {
    let b = &t["budget"];
    if t["policyVersion"] != 2 || !b.is_object() {
        return None;
    }
    let o = &t["obligation"];
    let running = rows(&t["members"])
        .iter()
        .filter(|p| p["status"] == "running")
        .count();
    let changing = rows(&t["members"])
        .iter()
        .filter(|p| matches!(text(p, "status"), "starting" | "stopping"))
        .count();
    let busy = if changing == 0 {
        String::new()
    } else {
        format!(" · 另有 {changing} 路启停中")
    };
    let seats = if text(t, "seats").is_empty() {
        "无在岗席位".into()
    } else {
        value(&t["seats"])
    };
    let roster = format!(
        "{} 人在岗 · {seats} · 执行中 {running}/{}{busy}",
        t["formalRoles"],
        b["parallelLimit"].as_u64().unwrap_or(4)
    );
    let timing = &t["timing"];
    let working = t["stage"] == "working";
    let partial = timing["partial"] == true;
    let stopped = timing["live"] == false;
    let reconnect = stopped && reconnecting(timing);
    let enough = t["tierMs"]
        .as_u64()
        .zip(
            t["nextThresholdMs"]
                .as_u64()
                .or_else(|| t["thresholdMs"].as_u64()),
        )
        .is_some_and(|(now, threshold)| now >= threshold);
    let source = match text(o, "source") {
        _ if working && o["stage"] == "resolved" => "平台计时",
        "timer" => "平台时间锁",
        "evidence" => "证据触发",
        "controller" => "实际控制者邀请",
        _ if t["due"] == true && enough && !partial => "已到检查点",
        _ => "平台计时",
    };
    let state = if o.is_object() && o["stage"] != "resolved" {
        format!(" · {}", stage(t))
    } else {
        String::new()
    };
    let threshold = if t["stage"] == "working" && t["nextThresholdMs"].is_number() {
        &t["nextThresholdMs"]
    } else if o["stage"] != "resolved" && o["thresholdMs"].is_number() {
        &o["thresholdMs"]
    } else {
        &t["thresholdMs"]
    };
    let mut clock = format!(
        "本档 {} / {} · {source}{state}",
        duration(&t["tierMs"]),
        duration(threshold)
    );
    if partial {
        clock.push_str(" · 有效工时记录不全");
    }
    if let Some(original) = t["replacementFrom"].as_u64() {
        clock.push_str(&format!(" · 替换中，保留 {original} 人档计时"));
    }
    if working && stopped {
        clock.push_str(if reconnect {
            " · 重连等待，不计入有效工时"
        } else {
            " · 当前未累计有效工时"
        });
    }
    let outlook = &timing["outlook"];
    if outlook["deadlineBeforeLock"] == true {
        clock.push_str(" · 授权将先于检查点到期");
    } else if outlook["pacePastDeadline"] == true {
        clock.push_str(" · 按近三分钟进度，预计截止前无法触线");
    } else if outlook["state"] == "waiting" {
        clock.push_str(" · 近期等待较多，暂不估算触线时间");
    }
    if let Some(deadline) = b["deadlineAt"].as_u64() {
        clock.push_str(&format!(" · 整单截止 {}", stamp(deadline)));
    }
    if b["forecast"].is_object() {
        clock.push_str(&format!(" · {}", forecast_label(&b["forecast"])));
    }
    let regular = t["started"].as_u64().unwrap_or_default();
    let left = b["regularLimit"]
        .as_u64()
        .unwrap_or_default()
        .saturating_sub(regular);
    let used = regular + t["reviews"].as_u64().unwrap_or_default();
    let resources = format!(
        "累计常规 {regular}/{} · 终审已派 {}，预留 {} · 常规余 {left} · 共派 {used}/{} · 剩余修正 {} 次",
        b["regularLimit"],
        t["reviews"],
        b["reviewReserve"],
        b["totalLimit"].as_u64().unwrap_or(8),
        b["remainingFixes"]
    );
    let mut next = value(&t["next"]);
    if working && (next.starts_with("本档再用 ") || next.starts_with("已到时间锁")) {
        if partial {
            next = "先核实有效工作记录，暂不推算到点时间".into();
        } else if !enough {
            let remaining = threshold
                .as_u64()
                .zip(t["tierMs"].as_u64())
                .map(|(limit, used)| limit.saturating_sub(used).div_ceil(1000));
            next = match remaining {
                Some(sec) => format!("还需累计 {sec} 秒有效工作才到检查点"),
                None => "待核对本档有效工作和检查点".into(),
            };
            if !stopped
                && let Some((_, reason)) = text(t, "next").split_once('。')
                && !reason.is_empty()
                && t["canInvite"] == false
                && b["forecast"]["warning"].is_null()
            {
                next.push_str(&format!("。{}", value(&Value::from(reason))));
            }
        }
    }
    if b["deadlinePassed"] == true || b["waitReason"] == "deadline" {
        next = "整单已到截止时间，停止派单，请实际控制者核查".into();
    } else {
        if b["waitReason"] == "parallel" {
            next.push_str(" · 并发已满，等待空位");
        } else if b["waitReason"] == "window" {
            next.push_str(" · 等待滚动窗口释放");
        }
        if b["forecast"]["warning"].is_string() {
            next.push_str(" · 当前排期无法在截止前完成，请展开预算核对缺口");
        }
    }
    if o["stage"] != "resolved"
        && o["work"].is_string()
        && let Some(seat) = rows(&t["members"])
            .iter()
            .find(|p| p["work"] == o["work"])
            .and_then(|p| p["seat"].as_str())
    {
        let duty = if t["stage"] == "handoff" {
            "交接席"
        } else {
            "复核席"
        };
        next.push_str(&format!(" · {duty} {}", value(&Value::from(seat))));
    }
    if o.is_object() {
        let title = if o["stage"] == "resolved" {
            "已结清"
        } else {
            "待办"
        };
        next.push_str(&format!(
            " · {title} {} · 组队版 {}",
            value(&o["id"]),
            t["version"]
        ));
        if o["epoch"].is_number() {
            next.push_str(&format!(" · 触发决定版 {}", o["epoch"]));
        }
        if o["leadRev"].is_number() {
            next.push_str(&format!(" · 触发时施工第 {} 轮", o["leadRev"]));
        }
        if !text(o, "reason").is_empty() && o["reason"] != t["next"] {
            next.push_str(&format!(" · 登记依据 {}", value(&o["reason"])));
        }
    }
    Some([roster, clock, resources, next])
}

fn reason(s: &str) -> &str {
    match s {
        "paused" => "暂停",
        "blocked" => "阻塞",
        "held" => "暂缓",
        "sealed" => "封存",
        "ready" => "待验收",
        "reviewing" => "独立终审",
        "verifying" => "复验",
        "answer" => "等待答复",
        "retry" => "重试等待",
        "admission" => "请求排队",
        "command" => "命令等待",
        "approval" => "等待批准",
        "waiting_peer" => "等待外部成果",
        "unverifiedPhase" => "阶段未核实",
        _ => s,
    }
}

fn spans(lines: &mut Vec<String>, label: &str, items: &Value) {
    for group in rows(items).chunks(5) {
        let parts = group
            .iter()
            .map(|item| match rows(item) {
                [a, b] => format!("[{a}, {b})"),
                [r, a, b] => format!("{} [{a}, {b})", reason(&value(r))),
                _ => value(item),
            })
            .collect::<Vec<_>>();
        lines.push(format!("{label}  {}", parts.join(" · ")));
    }
}

pub(super) fn details(t: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if t["policyVersion"] != 2 {
        return lines;
    }
    let b = &t["budget"];
    if let Some(max) = t["maxRoles"].as_u64() {
        lines.push(format!(
            "在队上限 {max} 人 · 常规名额按累计分配计算，退场不返还"
        ));
    }
    if let Some(previous) = t["previousController"].as_str() {
        lines.push(format!(
            "上任主控 {previous} 已于封存时卸任。A 可独立返工，再组队需确认主控授权。"
        ));
    }
    lines.push(format!(
        "整单回合 · 已用 {}/{} · 锁定 {} · 仍需 {} · 可用 {} · 近 10 分钟 {}/{}",
        t["usedTurns"],
        t["teamTurns"],
        b["lockedTurns"],
        b["requiredTurns"],
        b["availableTurns"],
        t["recentTurns"],
        t["windowTurns"]
    ));
    lines.push(format!(
        "独立终审 · 累计已派 {}/{} · 未来预留 {} · 剩余可修正 {} 次",
        t["reviews"], b["reviewLimit"], b["reviewReserve"], b["remainingFixes"]
    ));
    if b["parallelLimit"].is_number() {
        lines.push(format!(
            "并发占用 {}/{} · 空闲 {} · 滚动窗口剩余 {} 回合",
            b["parallelUsed"], b["parallelLimit"], b["parallelFree"], b["windowFree"]
        ));
    }
    let forecast = &b["forecast"];
    if let Some(finish) = forecast["finishAt"].as_u64() {
        let bounded = forecast["incomplete"] == true
            || forecast["estimatesMs"]
                .as_object()
                .is_none_or(|m| m.is_empty());
        let title = if bounded {
            "最早完成下界"
        } else {
            "预计完成"
        };
        lines.push(format!(
            "{title} · {} · {}，不保证按期交付",
            stamp(finish),
            forecast_label(forecast)
        ));
        if !text(forecast, "warning").is_empty() {
            lines.push(format!("排期提示 · {}", value(&forecast["warning"])));
        } else if let Some(ms) = forecast["slackMs"].as_i64() {
            let title = if bounded {
                "至多剩余"
            } else {
                "估计剩余"
            };
            lines.push(format!("距截止{title} {ms} 毫秒"));
        }
        let names = [
            ("lead", "A 施工或集成"),
            ("member", "成员履职"),
            ("audit", "独立审计"),
            ("review", "终审"),
        ];
        let estimates = names
            .iter()
            .filter_map(|(role, label)| {
                forecast["estimatesMs"][*role]
                    .as_u64()
                    .map(|ms| format!("{label} {ms} 毫秒"))
            })
            .collect::<Vec<_>>();
        if !estimates.is_empty() {
            lines.push(format!("单回合估时 · {}", estimates.join(" · ")));
        }
        for job in rows(&forecast["jobs"]) {
            if let [role, start, end] = rows(job)
                && let Some((_, label)) =
                    names.iter().find(|(name, _)| role.as_str() == Some(*name))
            {
                if start == end {
                    lines.push(format!("{label} · 最早开始 {start}，未提供耗时"));
                } else {
                    lines.push(format!("{label} · 排期 [{start}, {end}) 毫秒"));
                }
            }
        }
    }
    let o = &t["obligation"];
    if o.is_object() {
        lines.push(format!(
            "{} · 触发时本档 {} · 时间戳 {} · 工作 {}",
            stage(t),
            duration(&o["timeMs"]),
            value(&o["at"]),
            value(&o["work"])
        ));
    }
    let timing = &t["timing"];
    if !timing.is_object() {
        return lines;
    }
    let outlook = &timing["outlook"];
    if let Some(earliest) = outlook["earliestAt"].as_u64() {
        lines.push(format!("若持续施工，最早触线 · {}", stamp(earliest)));
    }
    if let Some(at) = outlook["atCurrentPace"].as_u64() {
        lines.push(format!(
            "近三分钟有效 {} · 同速触线推算 {} · 仅提示，不改变调度",
            duration(&outlook["recentActiveMs"]),
            stamp(at)
        ));
    }
    lines.push(format!(
        "团队有效区间并集 {} · 墙钟 {} · {}{} · 区间为绝对毫秒，含起点、不含终点",
        duration(&timing["activeMs"]),
        duration(&timing["wallMs"]),
        if timing["live"] == true {
            "计时中"
        } else {
            "当前未计时"
        },
        if timing["partial"] == true {
            " · 记录不全"
        } else {
            ""
        }
    ));
    spans(&mut lines, "有效", &timing["intervals"]);
    spans(&mut lines, "等待", &timing["waits"]);
    spans(&mut lines, "未计入", &timing["idle"]);
    for member in rows(&timing["members"]) {
        let seat = rows(&t["members"])
            .iter()
            .find(|p| p["work"] == member["work"])
            .map(|p| text(p, "seat"))
            .unwrap_or_default();
        lines.push(format!(
            "{seat} 工作 {} · 有效 {}",
            value(&member["work"]),
            duration(&member["activeMs"])
        ));
        spans(&mut lines, "有效", &member["intervals"]);
        spans(&mut lines, "等待", &member["waits"]);
        if !rows(&member["issues"]).is_empty() {
            lines.push(format!("需核对  {}", value(&member["issues"])));
        }
    }
    lines
}

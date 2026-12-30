use super::*;

pub(in crate::mission::supervision) fn staffing(s: &State, v: &mut Value) {
    if let Some(mut summary) = s.adaptive_summary() {
        summary["controller"] = json!(if s.lead_controls() { "A" } else { "D" });
        summary["joining"] = json!(
            s.adaptive
                .as_ref()
                .and_then(|p| p.entry.as_ref())
                .map(|e| &e.role)
        );
        v["staffing"] = summary;
    }
}

pub(in crate::mission::supervision) fn present(
    c: &Connection,
    m: &Mission,
    s: &State,
    lead: &Work,
    v: &mut Value,
) -> Result<()> {
    let Some(p) = s.adaptive.as_ref() else {
        return Ok(());
    };
    let clock = clockwork::read(c, m, lead, now())?;
    let n = s.count();
    let mut started = 0;
    let mut reviewed = false;
    for member in v["participants"].as_array().into_iter().flatten() {
        if member["current"] == true && member["started"] == true {
            started += 1;
            reviewed |= member["role"] == "review";
        }
    }
    let seconds = clock.active_ms / 1000;
    let formal = n - u8::from(p.entry.is_some());
    let pending = if p.entry.is_some() {
        " + 1 人待转正"
    } else {
        ""
    };
    let fourth = if p.fourth_role == "builder" {
        "D 协作施工"
    } else {
        "D 主控"
    };
    let audit = p.entry.as_ref().map_or(&p.last_audit, |e| &e.audit);
    let headline = format!(
        "{formal} 人在岗{pending} · 已启动 {started} 席 · 起步 {} / 上限 {} · 累计施工 {} 分 {:02} 秒",
        p.initial,
        p.max,
        seconds / 60,
        seconds % 60
    );
    let finished = matches!(m.phase.as_str(), "delivered" | "cancelled");
    let (stage, state) = match &p.entry {
        _ if m.phase == "cancelled" => ("finished", "已取消"),
        _ if finished => ("finished", "已交付"),
        Some(e) if s.stage == "blocked" && !e.audit.is_null() && e.audit["outcome"] != "clear" => {
            ("correction", "路线未通过，先纠偏再重审")
        }
        _ if s.stage == "blocked" => ("blocked", "回执或对话异常，等待确认重试"),
        None => ("watching", "已履职"),
        Some(e) if e.initial.is_null() => ("initial", "待独立初判"),
        Some(e) if !e.compared => ("compare", "初判已交，待阅读旧方案"),
        Some(e) if e.audit.is_null() => ("audit", "待独立路线审计结论"),
        Some(e) if e.audit["outcome"] != "clear" => ("finishing", "审计未放行，正在结束回合"),
        Some(_) if s.receipt.is_null() => ("submit", "审计已通过，待本职回执"),
        Some(_) => ("finishing", "已交回执，待核对回合结果"),
    };
    let a = if s.lead_controls() {
        "A 施工兼主控"
    } else {
        "A 施工"
    };
    let b = if reviewed {
        "B 独立审查"
    } else {
        "B 审查预留"
    };
    let mut seats = format!("{a} · {b}");
    if n >= 3 {
        seats.push_str(if s.joining("inspector") {
            " · C 入场审计（拟任监察）"
        } else {
            " · C 监察"
        });
    }
    if n == 4 {
        seats.push_str(if s.joining("builder") {
            " · D 入场审计（拟协作施工）"
        } else if !s.builder.is_empty() {
            " · D 协作施工"
        } else if s.lead_controls() {
            " · D 入场审计（拟任主控）"
        } else {
            " · D 独立主控"
        });
    }
    let threshold = s.threshold(p).filter(|_| !finished && p.entry.is_none());
    let tier_ms = if n == 3 && p.entry.is_none() {
        clock.active_ms.saturating_sub(p.three_start).max(0)
    } else if n == 2 {
        clock.active_ms
    } else {
        0
    };
    let next = if finished {
        format!("{state}，停止扩编")
    } else if m.phase == "paused" {
        "已暂停，累计施工计时冻结".into()
    } else if s.stage == "blocked" {
        state.into()
    } else if p.entry.is_some() {
        format!(
            "{} · {state}",
            if s.joining("inspector") {
                "C 监察"
            } else {
                fourth
            }
        )
    } else if let Some(ms) = threshold {
        let role = if n == 2 { "C 监察" } else { fourth };
        if clock.active_ms >= ms {
            let why = if s.pending() {
                "等待监察意见处置"
            } else if s.stage != "working" {
                "等待本轮核查结束"
            } else if !m.question_stop.is_null() {
                "等待主控决定"
            } else if clock.can_add {
                "等待调度核对"
            } else {
                clock.defer
            };
            format!("已到补 {role} 节点，{why}")
        } else {
            let early = if n == 2 {
                "明确缺陷退修可提前"
            } else {
                "连续两版同项失败可提前"
            };
            format!(
                "{n} 人档已施工 {} 分 {:02} 秒，满 {} 分钟仍有新动作请 {role} 先审计，{early}",
                tier_ms / 60000,
                (tier_ms / 1000) % 60,
                if n == 2 { 10 } else { p.three_minutes }
            )
        }
    } else {
        "已达授权人数上限".into()
    };
    let next = if !finished && p.max == 4 && (n == 2 || n == 3 && s.joining("inspector")) {
        format!(
            "{next} · 三人到岗后另计 {} 分钟，{fourth} 先审计",
            p.three_minutes
        )
    } else {
        next
    };
    let mut handoff = p.handoff.clone();
    if let Some(op) = handoff["op"].as_str() {
        let transport: Option<String> = c
            .query_row(
                "SELECT state FROM commands WHERE op=? AND work=? AND rev=?",
                params![op, lead.id, handoff["rev"].as_u64()],
                |r| r.get(0),
            )
            .optional()?;
        handoff["transport"] = json!(transport);
    }
    let transition = if p.entry.is_some() {
        format!(
            "{} · {state} · {}",
            p.trigger,
            if s.lead_controls() {
                "A 仍兼主控"
            } else {
                "D 仍为主控"
            }
        )
    } else if n == 4 && !handoff.is_null() {
        let info = if handoff["readAt"].is_i64() {
            "A 已读取交接后的上下文"
        } else if handoff["status"] == "late" || flow::terminal(lead) || handoff["rev"] != lead.rev
        {
            "A 本轮已结束，未确认读取"
        } else {
            match text(&handoff, "transport") {
                "ack" => "通知已送达，待 A 读取",
                "pending" | "sending" => "通知排队中",
                "rejected" | "expired" | "unknown" | "cancelled" => "通知未确认，待 A 读取",
                _ => "待 A 开工读取",
            }
        };
        format!(
            "{} · {} · {info}",
            p.trigger,
            if s.builder.is_empty() {
                "D 已接手主控"
            } else {
                "D 已交施工成果，A 负责集成"
            }
        )
    } else if n > p.initial {
        format!(
            "{} · {}",
            p.trigger,
            if n == 4 {
                "D 已接手"
            } else {
                "C 已履职，A 仍兼主控"
            }
        )
    } else {
        p.trigger.clone()
    };
    v["adaptive"] = json!({"roles":n,"formalRoles":formal,"canAdd":eligible(m,s,lead) && !store::paused(c)?,"fourthRole":p.fourth_role,"threeMinutes":p.three_minutes,"tierMs":tier_ms,"audit":audit,"startedRoles":started,"initialRoles":p.initial,"maxRoles":p.max,
        "activeMs":clock.active_ms,"nextMs":threshold,"stage":stage,"headline":headline,"seats":seats,
        "next":next,"transition":transition,"controller":if s.lead_controls(){"A"}else{"D"},
        "joining":p.entry.as_ref().map(|e|&e.role),"reason":p.trigger,"handoff":handoff});
    Ok(())
}

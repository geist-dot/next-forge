//! Cached mission status for the currently selected Work only.
use super::*;
use iced::widget::column;

#[path = "../team_display.rs"]
mod team_display;

/// A manual choice on the mission form. No inference from task content or owner.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub enum Structure {
    #[default]
    Legacy,
    Light,
    Small,
    Full,
    Team {
        start: u64,
        max: u64,
        minutes: u64,
        solo: bool,
        fixes: u64,
    },
    Adaptive {
        start: u64,
        max: u64,
        minutes: u64,
        builder: bool,
    },
}

impl Structure {
    fn adaptive(start: u64, max: u64) -> Self {
        Self::Adaptive {
            start,
            max,
            minutes: 45,
            builder: false,
        }
    }

    fn from_status(m: &Value) -> Self {
        if m["structure"] == "team" {
            let t = &m["team"];
            return Self::Team {
                start: t["initialRoles"]
                    .as_u64()
                    .or_else(|| m["startRoles"].as_u64())
                    .unwrap_or(1),
                max: t["maxRoles"]
                    .as_u64()
                    .or_else(|| m["maxRoles"].as_u64())
                    .unwrap_or(6),
                minutes: t["threeMinutes"]
                    .as_u64()
                    .or_else(|| m["threeMinutes"].as_u64())
                    .unwrap_or(45),
                solo: m["review"] == false,
                fixes: m["maxFixes"].as_u64().unwrap_or(2),
            };
        }
        // A promoted mission reports its effective structure as small or full.
        // The original selection and cap remain in the adaptive record.
        let a = &m["adaptive"];
        if a.is_object() || m["structure"] == "adaptive" {
            return Self::Adaptive {
                start: a["initialRoles"]
                    .as_u64()
                    .or_else(|| m["startRoles"].as_u64())
                    .unwrap_or(2),
                max: a["maxRoles"]
                    .as_u64()
                    .or_else(|| m["maxRoles"].as_u64())
                    .unwrap_or(4),
                minutes: a["threeMinutes"]
                    .as_u64()
                    .or_else(|| m["threeMinutes"].as_u64())
                    .unwrap_or(45),
                builder: a["fourthRole"]
                    .as_str()
                    .or_else(|| m["fourthRole"].as_str())
                    == Some("builder"),
            };
        }
        match field(m, "structure") {
            "small" => Self::Small,
            "full" => Self::Full,
            _ => Self::Legacy,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Legacy => "原流程",
            Self::Light => "轻量起步 · 1 人",
            Self::Small => "小任务 · 施工（主控）",
            Self::Full => "大任务 · 主控与施工分开",
            Self::Adaptive { .. } => "动态扩编",
            Self::Team { .. } => "动态组队 · 1 至 6 人",
        }
    }

    pub(super) fn picker(self) -> El<'static> {
        let mut options = row![].spacing(6);
        let adaptive = match self {
            Self::Adaptive { .. } => self,
            _ => Self::adaptive(2, 4),
        };
        let team = match self {
            Self::Team { .. } => self,
            _ => Self::Team {
                start: 1,
                max: 6,
                minutes: 45,
                solo: false,
                fixes: 2,
            },
        };
        for item in [
            Self::Light,
            team,
            adaptive,
            Self::Small,
            Self::Full,
            Self::Legacy,
        ] {
            let msg = Msg::PickStructure(item);
            options = options.push(if item == self {
                btn(item.title(), msg, INK, PAPER)
            } else if item == adaptive {
                secondary("动态扩编 · 2 至 4 人", msg)
            } else {
                secondary(item.title(), msg)
            });
        }
        let mut picker = column![options.wrap()].spacing(6);
        let choice = |title: &str, item| {
            let msg = Msg::PickStructure(item);
            if item == self {
                btn(title, msg, TEAL, PAPER)
            } else {
                secondary(title, msg)
            }
        };
        let hint = match self {
            Self::Team {
                start,
                max,
                minutes,
                solo,
                fixes,
            } => {
                let mut starts = row![label("起步人数", 14, INK)].align_y(Center).spacing(5);
                let mut limits = row![label("在队上限", 14, INK)].align_y(Center).spacing(5);
                for n in 1..=max {
                    starts = starts.push(choice(
                        &n.to_string(),
                        Self::Team {
                            start: n,
                            max,
                            minutes,
                            solo: solo && n == 1,
                            fixes,
                        },
                    ));
                }
                for n in start..=6 {
                    limits = limits.push(choice(
                        &n.to_string(),
                        Self::Team {
                            start,
                            max: n,
                            minutes,
                            solo,
                            fixes,
                        },
                    ));
                }
                let mut repairs = row![label("退修上限", 14, INK)].align_y(Center).spacing(5);
                for n in 0..=5 {
                    repairs = repairs.push(choice(
                        &format!("{n} 次"),
                        Self::Team {
                            start,
                            max,
                            minutes,
                            solo,
                            fixes: n,
                        },
                    ));
                }
                let seats = match start {
                    1 => "A 独立施工",
                    2 => "A 施工兼主控 · B 施工",
                    3 => "A 施工兼主控 · B、C 施工",
                    4 => "A 施工兼主控 · B、C 施工 · D 监察",
                    5 => "A 主控 · B、C、E 施工 · D 监察",
                    _ => "A 主控 · B、C、E 施工 · D、F 监察",
                };
                picker = picker
                    .push(label(format!("起步 {start} 人 · 上限 {max} 人   {seats}"),14,INK).wrapping(iced::widget::text::Wrapping::Glyph))
                    .push(starts.wrap())
                    .push(limits.wrap())
                    .push(repairs.wrap())
                    .push(label(format!("1 人 10 分钟 · 2 人 20 分钟 · 3 人 {minutes} 分钟 · 4 至 6 人 45 分钟"),14,BLUE).wrapping(iced::widget::text::Wrapping::Glyph));
                if max >= 3 {
                    picker = picker.push(
                        row![
                            label("三人档", 14, INK),
                            choice(
                                "45 分钟",
                                Self::Team {
                                    start,
                                    max,
                                    minutes: 45,
                                    fixes,
                                    solo
                                }
                            ),
                            choice(
                                "60 分钟",
                                Self::Team {
                                    start,
                                    max,
                                    minutes: 60,
                                    fixes,
                                    solo
                                }
                            )
                        ]
                        .align_y(Center)
                        .spacing(6)
                        .wrap(),
                    );
                }
                if start == 1 {
                    picker = picker.push(
                        row![
                            label("单人完成时", 14, INK),
                            choice(
                                "独立终审",
                                Self::Team {
                                    start,
                                    max,
                                    minutes,
                                    fixes,
                                    solo: false
                                }
                            ),
                            choice(
                                "允许自验",
                                Self::Team {
                                    start,
                                    max,
                                    minutes,
                                    fixes,
                                    solo: true
                                }
                            )
                        ]
                        .align_y(Center)
                        .spacing(6)
                        .wrap(),
                    );
                }
                let (plan, color) =
                    match team_display::opening(start as usize, !solo, fixes as usize, 48, false) {
                        Ok(plan) => (plan, TEAL),
                        Err(err) => (format!("无法开工 · {err}"), RED),
                    };
                picker = picker
                    .push(label(plan, 14, color).wrapping(iced::widget::text::Wrapping::Glyph));
                "到点由平台调度审计。A 负责集成，可报线索。新人先审计再定岗，正式人数变动才重计时。多人或实质协助纠偏须独立终审。整单 48 回合，每 10 分钟 12 回合。"
            }
            Self::Adaptive {
                start,
                max,
                minutes,
                builder,
            } => {
                // Pick a pair atomically. Changing the start cannot silently raise the cap.
                let mut sizes = row![].spacing(5);
                for (s, limit) in [(2, 4), (2, 3), (3, 4), (2, 2), (3, 3), (4, 4)] {
                    let item = if s < 4 && limit == 4 {
                        Self::Adaptive {
                            start: s,
                            max: limit,
                            minutes,
                            builder,
                        }
                    } else {
                        Self::adaptive(s, limit)
                    };
                    let title = if s == limit {
                        format!("固定 {s} 人")
                    } else {
                        format!("{s} → {limit} 人")
                    };
                    sizes = sizes.push(choice(&title, item));
                }
                picker = picker
                    .push(label(
                        format!("起步 {start} 人   ·   上限 {max} 人   ·   实际控制者另计"),
                        14,
                        INK,
                    ))
                    .push(sizes.wrap());
                if start < 4 && max == 4 {
                    let select = |minutes, builder| Self::Adaptive {
                        start,
                        max,
                        minutes,
                        builder,
                    };
                    picker = picker
                        .push(
                            row![
                                label("三人档重新计时", 14, INK),
                                choice("45 分钟", select(45, builder)),
                                choice("60 分钟", select(60, builder)),
                            ]
                            .align_y(Center)
                            .spacing(6)
                            .wrap(),
                        )
                        .push(
                            row![
                                label("D 第四席", 14, INK),
                                choice("独立主控", select(minutes, false)),
                                choice("协作施工", select(minutes, true)),
                            ]
                            .align_y(Center)
                            .spacing(6)
                            .wrap(),
                        );
                }
                for line in staffing_plan(start, max, minutes, builder) {
                    picker = picker
                        .push(label(line, 14, INK).wrapping(iced::widget::text::Wrapping::Glyph));
                }
                if start == max {
                    "本次固定人数，成品由 B 独立审查。"
                } else {
                    "只计施工时间。到点仍需施工才补人，缺陷退修可提前。新人经独立初判、交叉核对、路线审计后才能正式履职。"
                }
            }
            Self::Light => team_display::LIGHT_HINT,
            Self::Small => "主控亲自施工，另设监察和成品审查，共三个角色。",
            Self::Full => "主控负责派工，施工、监察和成品审查各自独立，共四个角色。",
            Self::Legacy => "沿用原有委托流程，负责人施工后独立复核，无在途监察。",
        };
        picker = picker.push(label(hint, 13, MUTED).wrapping(iced::widget::text::Wrapping::Glyph));
        if !matches!(self, Self::Legacy | Self::Light | Self::Team { .. }) {
            picker = picker.push(label(
                "每个角色至少一名参与者，分别为本次任务新建对话。成品封存后才启动审查，返工后另开审查对话。",
                13,
                MUTED,
            ));
        }
        picker.into()
    }

    pub(super) fn configure(self, request: &mut Value) -> anyhow::Result<()> {
        request["owner"] = json!("codex");
        request["review"] = json!(true);
        request["maxFixes"] = json!(2);
        match self {
            Self::Legacy => {}
            Self::Light => team_display::light(request)?,
            Self::Team {
                start,
                max,
                minutes,
                solo,
                fixes,
            } => {
                team_display::opening(start as usize, !solo, fixes as usize, 48, false)?;
                request["structure"] = json!("team");
                request["maxFixes"] = json!(fixes);
                request["startRoles"] = json!(start);
                request["maxRoles"] = json!(max);
                request["threeMinutes"] = json!(minutes);
                request["review"] = json!(start != 1 || !solo);
                request["teamTurns"] = json!(48);
                request["windowTurns"] = json!(12);
            }
            Self::Adaptive {
                start,
                max,
                minutes,
                builder,
            } => {
                request["structure"] = json!("adaptive");
                request["startRoles"] = json!(start);
                request["maxRoles"] = json!(max);
                request["allowConsult"] = json!(false);
                if start < 4 && max == 4 {
                    request["threeMinutes"] = json!(minutes);
                    request["fourthRole"] = json!(if builder { "builder" } else { "controller" });
                }
            }
            Self::Small => {
                request["structure"] = json!("small");
                request["allowConsult"] = json!(false);
            }
            Self::Full => request["structure"] = json!("full"),
        }
        Ok(())
    }
}

fn staffing_plan(start: u64, max: u64, minutes: u64, builder: bool) -> Vec<String> {
    let mut lines = vec![
        match start {
            2 => "开工 2 人   A 施工兼主控   ·   B 预留成品审查",
            3 => "开工 3 人   A 施工兼主控   ·   B 预留成品审查   ·   C 监察",
            _ => "开工 4 人   A 施工   ·   B 预留成品审查   ·   C 监察   ·   D 主控",
        }
        .to_owned(),
    ];
    if start == 2 && max >= 3 {
        lines.push("两人档累计 10 分钟   2 → 3 人   C 先独立检查，再任监察".into());
    }
    if start < 4 && max == 4 {
        let duty = if builder {
            "D 协作施工，交单个文件正文和验证方法，不写 A 的副本。A 兼主控并集成"
        } else {
            "D 接主控，A 继续施工"
        };
        lines.push(format!("正式三人后另计 {minutes} 分钟   3 → 4 人   {duty}"));
    }
    lines
}

fn supervision_stage(stage: &str) -> &'static str {
    match stage {
        "planning" => "拟定计划",
        "inspecting" => "检查计划",
        "dispatching" => "主控派工",
        "working" => "施工中",
        "checking" => "核查进展",
        "responding" => "主控处理监察意见",
        "contributing" => "D 协作施工，A 负责集成",
        "blocked" => "需处理",
        "finished" => "已结束",
        _ => "等待状态更新",
    }
}

fn can_retry_supervision(m: &Value) -> bool {
    m["phase"] == "blocked"
        && m["supervision"]["stage"] == "blocked"
        && m["supervision"]["canRetry"] == true
}

fn coverage_label(m: &Value) -> &'static str {
    if m["rolesCovered"] == true {
        "当前各必需角色均已启动独立对话"
    } else if m["rolesAssigned"] == true {
        "当前各必需角色均已分配，仍有对话尚未启动"
    } else {
        "当前必需角色的对话尚未全部就绪"
    }
}

fn role_label<'a>(m: &Value, role: &'a Value) -> &'a str {
    if m["adaptive"].is_object() {
        match field(role, "role") {
            "lead" => return "A 施工席",
            "review" => return "B 成品审查席",
            "inspector" => return "C 监察席",
            "controller" => return "D 主控席",
            "builder" => return "D 协作施工席",
            _ => {}
        }
    }
    field(role, "label")
}

fn role_count(m: &Value, role: &Value) -> String {
    let missing = m["participants"].as_array().is_some_and(|people| {
        !people
            .iter()
            .any(|p| p["role"] == role["role"] && p["valid"] != false && p["current"] == true)
    });
    let current = if missing {
        "   ·   当前未分配"
    } else {
        ""
    };
    format!(
        "{}   至少 {} 名   ·   累计分配 {}   ·   累计启动 {}{current}",
        role_label(m, role),
        role["minimum"],
        role["assigned"],
        role["started"]
    )
}

fn participant_thread(p: &Value) -> Option<&str> {
    let thread = field(p, "thread").trim();
    (p["valid"] != false && p["started"] != false && !thread.is_empty()).then_some(thread)
}

fn participant_label(m: &Value, p: &Value) -> String {
    let who = role_label(m, p);
    let current = p["current"] == true;
    let which = if current { "当前" } else { "历史" };
    let state = if p["valid"] == false {
        "记录异常，待核查"
    } else if participant_thread(p).is_some() {
        status(field(p, "status"))
    } else if p["role"] == "review"
        && current
        && m["reviewer"].is_null()
        && !matches!(field(m, "phase"), "delivered" | "cancelled")
    {
        "已预留，成品封存后才启动对话"
    } else {
        "对话未启动"
    };
    format!("{who}   ·   {which}   ·   {state}")
}

fn role_roster(m: &Value, required: &[Value], selected: &str) -> El<'static> {
    let accent = if m["rolesCovered"] == true { TEAL } else { INK };
    let mut view = column![label(coverage_label(m), 14, accent)].spacing(4);
    for role in required {
        view = view.push(label(role_count(m, role), 13, MUTED));
    }
    let hide = std::env::var_os("NEXT_FORGE_CAPTURE").is_some();
    for p in m["participants"].as_array().into_iter().flatten() {
        let work = field(p, "work");
        let color = if p["valid"] == false { RED } else { INK };
        let mut item = row![label(participant_label(m, p), 13, color)]
            .spacing(6)
            .align_y(Center);
        if let Some(thread) = participant_thread(p) {
            let title = if hide {
                "复制对话编号".into()
            } else {
                format!("复制对话号 {}", short(thread, 12))
            };
            item = item.push(btn(title, Msg::Copy(thread.into()), PAPER, BLUE));
        }
        if p["valid"] != false && !work.is_empty() && work != selected {
            item = item.push(btn("查看工作", Msg::Select(work.into()), PAPER, INK));
        }
        view = view.push(item.wrap());
    }
    view.into()
}

fn finding_heading(supervision: &Value) -> &'static str {
    if supervision["stage"] == "checking" && supervision["finding"]["status"].is_string() {
        "上次监察意见"
    } else {
        "在途监察"
    }
}

fn staffing_summary(a: &Value, team: bool) -> El<'static> {
    let mut summary = column![].spacing(5);
    let accent = if matches!(field(a, "stage"), "blocked" | "correction" | "escalated")
        || a["budget"]["deadlinePassed"] == true
        || a["budget"]["forecast"]["warning"].is_string()
    {
        RED
    } else {
        TEAL
    };
    if let Some(lines) = team_display::summary(a) {
        for (line, (size, color)) in
            lines
                .into_iter()
                .zip([(16, INK), (14, BLUE), (14, INK), (14, accent)])
        {
            summary = summary
                .push(label(line, size, color).wrapping(iced::widget::text::Wrapping::Glyph));
        }
    } else {
        for (key, size, color) in [
            ("headline", 16, INK),
            ("seats", 14, INK),
            ("next", 14, BLUE),
            ("transition", 14, accent),
        ] {
            let line = field(a, key);
            if !line.is_empty() {
                summary = summary
                    .push(label(line, size, color).wrapping(iced::widget::text::Wrapping::Glyph));
            }
        }
    }
    if team {
        let proposal = field(a, "proposalSeats");
        if !proposal.is_empty() {
            summary = summary.push(
                label(format!("拟定分工（未生效）   {proposal}"), 14, TEAL)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        let controller = match field(a, "controller") {
            "" => "已解除",
            seat => seat,
        };
        for line in [
            format!("组队版 {} · 内部主控 {controller}", a["version"]),
            format!(
                "整单回合 {}/{} · 最近 10 分钟 {}/{}",
                a["usedTurns"], a["teamTurns"], a["recentTurns"], a["windowTurns"]
            ),
        ] {
            summary =
                summary.push(label(line, 13, MUTED).wrapping(iced::widget::text::Wrapping::Glyph));
        }
        if let Some(unlock) = team_display::unlock(a) {
            summary = summary
                .push(label(unlock, 13, MUTED).wrapping(iced::widget::text::Wrapping::Glyph));
        }
        if a["authorityRequired"] == true && a["stage"] != "escalated" {
            summary = summary.push(
                label(
                    "请实际控制者核对主控冲突或失效的交接，明确授权后再继续。",
                    14,
                    RED,
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        if a["mustAccept"] == true {
            summary = summary.push(
                label("交接待 A 亲自确认接权。确认前沿用当前主控。", 14, RED)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        let reason = field(a, "reason");
        if !reason.is_empty() {
            summary = summary.push(
                label(format!("组队依据   {}", short(reason, 360)), 13, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
    }
    if !field(&a["audit"], "outcome").is_empty() {
        let (outcome, color) = match field(&a["audit"], "outcome") {
            "clear" if team => ("未见重大偏差", TEAL),
            "clear" => ("路线可行", TEAL),
            "local" => ("局部错误", RED),
            "route" => ("共同路线错误", RED),
            "power" => ("主控冲突", RED),
            "detour" => ("偏离目标", RED),
            "dead_end" => ("现有路线无法继续", RED),
            "insufficient" => ("证据不足", RED),
            _ => ("结论待核对", MUTED),
        };
        let kind = if team { "入场审计" } else { "路线审计" };
        summary = summary.push(label(format!("{kind}   {outcome}"), 14, color));
    }
    for (key, title) in [("evidence", "路线依据"), ("action", "审计建议")] {
        let value = field(&a["audit"], key);
        if !value.trim().is_empty() {
            summary = summary.push(
                label(format!("{title}   {}", short(value, 360)), 13, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
    }
    container(summary)
        .padding(10)
        .width(Fill)
        .style(|_| panel(BG))
        .into()
}

fn supervision_summary(m: &Value, structure: Structure, selected: &str) -> El<'static> {
    let supervision = &m["supervision"];
    let decision = &supervision["decision"];
    let finding = &supervision["finding"];
    let mut view = column![label(structure.title(), 14, INK)].spacing(4);
    for (line, color) in [
        (field(supervision, "inspectionSummary"), MUTED),
        (field(&supervision["inspectionProgress"], "summary"), INK),
    ] {
        if m["adaptive"]["roles"] != 2 && !line.is_empty() {
            view = view.push(
                label(short(line, 160), 13, color).wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
    }
    if let Some(rows) = supervision["relatedLines"]
        .as_array()
        .filter(|r| !r.is_empty())
    {
        view = view.push(label(
            format!(
                "退修候选 #{} 的关联位置，供核查",
                supervision["relatedChecks"]["seq"]
            ),
            13,
            INK,
        ));
        for line in rows.iter().filter_map(Value::as_str).take(3) {
            view = view.push(
                label(short(line, 540), 12, MUTED).wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        if rows.len() > 3 {
            view = view.push(label(
                format!("另有 {} 条，可用命令行查看", rows.len() - 3),
                12,
                MUTED,
            ));
        }
    }
    if let Some(required) = m["roleRequirements"].as_array().filter(|v| !v.is_empty()) {
        view = view.push(role_roster(m, required, selected));
    } else {
        let mut roles = Vec::new();
        for (role, title) in [
            ("controller", "主控"),
            ("inspector", "监察"),
            ("builder", "协作施工"),
        ] {
            let member = &m[role];
            if member["id"].is_string()
                && member["status"].is_string()
                && !(role == "controller"
                    && m["adaptive"].is_object()
                    && member["id"] == m["lead"]["id"])
            {
                roles.push(format!("{title}  {}", status(field(member, "status"))));
            }
        }
        if !roles.is_empty() {
            view = view.push(label(roles.join("     "), 13, MUTED));
        }
    }
    for (title, value) in [
        ("主控计划", field(decision, "plan")),
        ("验收方法", field(decision, "verification")),
    ] {
        if !value.trim().is_empty() {
            view = view.push(
                label(format!("{title}   {}", short(value, 260)), 13, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
    }
    let (finding_label, color) = match field(finding, "status") {
        "clear" => ("未发现偏离", TEAL),
        "risk" => ("发现风险", RED),
        _ => ("暂无结论", MUTED),
    };
    let heading = finding_heading(supervision);
    if m["adaptive"]["roles"] != 2 {
        view = view.push(label(format!("{heading}   {finding_label}"), 14, color));
    }
    for (title, value) in [
        ("依据", field(finding, "evidence")),
        ("建议", field(finding, "advice")),
    ] {
        if !value.trim().is_empty() {
            view = view.push(
                label(format!("{title}   {}", short(value, 360)), 13, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
    }
    container(view)
        .padding(10)
        .width(Fill)
        .style(|_| panel(BG))
        .into()
}

pub(super) struct PendingExtension {
    pub generation: u64,
    pub mission: String,
    pub op: String,
    pub action: String,
    pub draft: Option<SubmittedDraft>,
}

#[derive(PartialEq)]
pub(super) struct SubmittedDraft {
    work: String,
    digest: String,
    token: Option<DraftToken>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Extension {
    pub key: String,
    epoch: u64,
    seq: i64,
    add: u64,
}

impl Extension {
    pub(super) fn check(&self, m: &Value) -> anyhow::Result<()> {
        anyhow::ensure!(
            m["id"] == self.key
                && m["epoch"] == self.epoch
                && m["phase"] == "blocked"
                && m["extension"]["seq"] == self.seq
                && m["candidate"]["seq"] == self.seq
                && self.add > 0
                && m["extension"]["maxAdd"]
                    .as_u64()
                    .is_some_and(|n| self.add <= n),
            "可追加次数或候选已变化，请刷新委托"
        );
        Ok(())
    }

    pub(super) fn request(&self, m: &Value) -> anyhow::Result<Value> {
        self.check(m)?;
        Ok(
            json!({"cmd":"mission","action":"extend","id":self.key,"epoch":self.epoch,
            "seq":self.seq,"add":self.add,"confirm":true,"op":id()}),
        )
    }
}

fn phase(m: &Value, structure: Structure) -> (&str, &'static str) {
    if m["team"]["budget"]["deadlinePassed"] == true {
        return (
            "整单截止时间已到",
            "请实际控制者核查未完成工作、排期和验收记录。",
        );
    }
    if matches!(structure, Structure::Team { .. }) && m["phase"] == "working" {
        match field(&m["team"], "stage") {
            "audit" => {
                return (
                    team_display::audit_phase(&m["team"]),
                    "审计席只读。平台核对同版结论后再决定岗位。",
                );
            }
            "internal" => return ("在队独立复核", "由已有上下文的在队人员检查未参与的分支。"),
            "escalated" => {
                return (
                    "待实际控制者裁定",
                    "须由实际控制者核实独立证据后，使用 team-change resolve --revise 并明确 --authority。",
                );
            }
            "decision" => {
                return (
                    "待定岗",
                    "请实际控制者核对审计证据，再用 team-change 决定全队分工。",
                );
            }
            "correction" => {
                return (
                    "待纠偏复核",
                    "需 A 修正时用 team-change correct。已有复核证据可用 team-change resolve 提交。主控冲突须另行裁决。",
                );
            }
            "correcting" => return ("A 纠偏中", "限于本次修正范围，完成后由原审计者复查。"),
            "handoff" => return ("交接中", "新分工待履职回执，当前主控以在岗记录为准。"),
            "blocked" => return ("组队受阻", "请核对阻塞原因和剩余额度。"),
            _ => (),
        }
    }
    match field(m, "phase") {
        "held" => ("暂缓", "等待启动"),
        "working" if m["adaptive"]["stage"] == "correction" => (
            "路线待纠偏，暂不转正",
            "待审计回合结束后核对结果，再决定是否重审。",
        ),
        "working" if m["earlyAnswer"]["state"] == "queued" => (
            "已记录答复，尚未生效",
            "原问题仍有效且检查通过后自动继续。无需重复提交。",
        ),
        "working" if m["help"]["canQueueAnswer"] == true => (
            "施工提问可提前答复",
            "请核对问题和附件。也可以等本轮结束后再决定。",
        ),
        "working"
            if matches!(
                field(&m["adaptive"], "stage"),
                "initial" | "compare" | "audit" | "submit" | "finishing"
            ) =>
        {
            (
                match field(&m["adaptive"], "stage") {
                    "initial" => "新人待独立初判",
                    "compare" => "新人待交叉核对",
                    "audit" => "待路线审计结论",
                    "submit" => "新人待提交交接",
                    _ => "待确认履职",
                },
                "新人须先独立初判、交叉核对并审计路线。通过后方可正式履职。",
            )
        }
        "working" if m["supervision"]["repairPending"] == true => (
            if m["supervision"]["stage"] == "contributing" {
                "D 提交协作施工成果"
            } else if m["supervision"]["stage"] == "responding" {
                "主控核对返工范围"
            } else {
                "返工前监察"
            },
            "本轮尚未开工。先核对原要求、退修证据和需要裁决的取舍，其他委托可继续。",
        ),
        "working" if m["team"]["policyVersion"] == 2 => (
            "施工中",
            "A 集成成果。平台到点独立调度审计，实际控制者也可用 team-change 主动邀请。",
        ),
        "working" if matches!(structure, Structure::Team { .. }) => (
            "施工中",
            "A 集成成果。中途增援和换岗由实际控制者用 team-change 决定。",
        ),
        "working" if structure != Structure::Legacy => (
            supervision_stage(field(&m["supervision"], "stage")),
            "各角色按所选策略参与本次任务。涉及授权范围外的事项会在这里提示。",
        ),
        "working" => ("施工中", "负责人处理工作，遇到超出授权的事项会在这里提示。"),
        "waiting_peer" => ("等待外部成果", "请通过已绑定的协作入口提交约定的文件。"),
        "verifying" => (
            "独立复验",
            "平台核对受管运行和清理收据，通过后才送交独立审查。",
        ),
        "reviewing" if matches!(structure, Structure::Team { .. }) => (
            "独立终审中",
            "按原验收条件检查封存候选。入场审计不能代替终审。",
        ),
        "reviewing" if structure != Structure::Legacy && m["rolesCovered"] != true => (
            "成品已封存",
            "本次审查按原验收条件检查封存候选。各角色的启动状态见下方。",
        ),
        "reviewing" if structure != Structure::Legacy => {
            ("成品审查中", "按原验收条件检查封存候选。")
        }
        "reviewing" => ("独立复核中", "按原验收条件检查封存候选。"),
        "ready" if structure != Structure::Legacy => {
            ("待实际控制者验收", "请到施工工作的调配页逐项验收。")
        }
        "ready" => ("待主控验收", "请到负责人工作的调配页逐项验收。"),
        "delivered" => ("已交还", "成果已另存，未写回原项目。"),
        "blocked" if m["adaptive"]["stage"] == "correction" => (
            "路线待纠偏，暂不转正",
            "请核对路线审计结论。可在输入框填写纠偏依据，再选择附带依据重审。",
        ),
        "blocked" if m["help"]["source"] == "supervision" => {
            ("监察待决", "请核对本轮监察意见和实际工作，再决定如何接续。")
        }
        "blocked"
            if m["adaptive"]["stage"] == "blocked" && m["adaptive"]["joining"].is_string() =>
        {
            ("交接受阻", "请先核对缺失的检查或交接记录，再决定是否重试。")
        }
        "blocked" => ("需要处理", "查看原因及最近记录，按需答复或退修。"),
        "paused" => ("已暂停", "暂停后续推进，运行中的轮次仍可能完成。"),
        "cancelled" => ("已取消", "不再推进此委托。"),
        _ => ("状态未知", "请刷新委托状态。"),
    }
}

impl App {
    pub(super) fn submitted_draft(&self, text: &str) -> SubmittedDraft {
        let work = self.draft_key();
        SubmittedDraft {
            token: self.draft_tokens.get(&work).cloned(),
            work,
            digest: next_forge::hash(text),
        }
    }

    fn check_mission_draft(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.cur.as_ref().is_some_and(|w| !self.stale_draft(w)),
            "工作或求助已变化，草稿未发。请核对当前问题后选择“已核对，沿用草稿”，或清空重写。"
        );
        Ok(())
    }

    pub(super) fn can_answer_lead(&self) -> bool {
        self.mission["phase"] == "blocked"
            && self.mission["help"]["kind"] == "lead"
            && self.mission["help"]["canAnswer"] == true
    }

    pub(super) fn can_queue_answer(&self) -> bool {
        let help = &self.mission["help"];
        self.mission["phase"] == "working"
            && help["kind"] == "lead"
            && help["canQueueAnswer"] == true
            && help["id"].is_u64()
            && help["rev"].is_u64()
            && help["rev"] == self.mission["lead"]["rev"]
    }

    pub(super) fn execution_request(
        &self,
        expected: &DraftToken,
        execution: &str,
    ) -> anyhow::Result<Value> {
        let w = self
            .cur
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("请先选择负责人工作"))?;
        let m = &self.mission;
        let lead = &m["lead"];
        anyhow::ensure!(
            w.duty == "lead"
                && w.mission == m["id"]
                && w.id == lead["id"]
                && w.rev == lead["rev"]
                && w.status == lead["status"]
                && *expected == DraftToken::new(w, m)
                && (lead["execution"] == "unconfirmed"
                    || (w.status == "unknown"
                        && lead["execution"] == "started"
                        && execution == "started"))
                && matches!(execution, "started" | "not_started"),
            "开工凭证或工作已变化，请重新核查"
        );
        self.check_mission_draft()?;
        let reason = self.input.text();
        anyhow::ensure!(
            !reason.trim().is_empty(),
            "请写明是否开工及已停止的核查依据"
        );
        Ok(json!({"execution":execution,"confirmed":true,"reason":reason,"epoch":m["epoch"]}))
    }

    pub(super) fn advice_request(&self, key: &str, epoch: u64) -> anyhow::Result<Value> {
        let m = &self.mission;
        let help = &m["help"];
        anyhow::ensure!(
            !self.ops.waiting
                && self.cur.as_ref().is_some_and(|w| w.mission == key)
                && m["id"] == key
                && m["epoch"] == epoch
                && m["phase"] == "blocked"
                && help["kind"] == "review"
                && help["canAnswer"] == true
                && help["seq"].is_i64()
                && help["seq"] == m["candidate"]["seq"],
            "本次求助或候选已变化，请先刷新核对"
        );
        self.check_mission_draft()?;
        let value = self.input.text();
        anyhow::ensure!(!value.trim().is_empty(), "请在输入框填写本次修复方向");
        Ok(
            json!({"cmd":"mission","action":"advise","id":key,"op":id(),"epoch":epoch,
            "seq":help["seq"],"text":value}),
        )
    }

    pub(super) fn finish_extension(
        &mut self,
        generation: u64,
        result: &Value,
    ) -> anyhow::Result<()> {
        // Even an error (which carries no mission or op) belongs to the
        // original background request, not to the latest work revision.
        let Some(pending) = self.ops.extending.as_ref() else {
            return Ok(());
        };
        if generation != pending.generation
            || !self
                .cur
                .as_ref()
                .is_some_and(|w| w.mission == pending.mission)
        {
            return Ok(());
        }
        let matches = result["id"] == pending.mission && result["op"] == pending.op;
        let pending = self.ops.extending.take().unwrap();
        self.ops.waiting = false;
        self.mission_at = None;
        self.last = -1;
        if let Some(error) = result["error"].as_str() {
            let action = match pending.action.as_str() {
                "extend" => "追加",
                "rework" => "退修",
                _ => "答复",
            };
            self.notice = format!("本机{action}未收到成功回执 · {error}。请核对最新委托记录。");
        } else if let Some(draft) = pending.draft {
            let queued = pending.action == "queue-answer";
            let early = &result["earlyAnswer"];
            anyhow::ensure!(
                matches
                    && if queued {
                        early["op"] == pending.op
                            && early["state"] == "queued"
                            && early["request"].is_u64()
                            && early["rev"].is_u64()
                    } else {
                        result["rev"].is_u64()
                            && result["fixes"].is_u64()
                            && result["maxFixes"].is_u64()
                            && (pending.action == "rework" || result["request"].is_u64())
                    },
                "主控决定回执不匹配，请核对委托"
            );
            self.retry_ops.retain(|_, op| *op != pending.op);
            if draft == self.submitted_draft(&self.input.text()) {
                self.draft_tokens.remove(&draft.work);
                self.input = empty();
            }
            if queued {
                self.notice = format!(
                    "求助 #{} 的答复已记录，登记时尚未生效。请在自主委托查看最新结果。",
                    early["request"]
                );
                return Ok(());
            }
            let message = match pending.action.as_str() {
                "rework" => "已退修一次".to_owned(),
                "answer" if result["source"] == "supervision" => {
                    "已答复监察待决事项，未扣返工次数".to_owned()
                }
                "answer" => format!("已答复求助 #{}，未扣返工次数", result["request"]),
                _ => format!("已答复求助 #{}，将返工并重新复核", result["request"]),
            };
            self.notice = format!(
                "{message}，原工作第 {} 轮已排队。已用 {} / {} 次。",
                result["rev"], result["fixes"], result["maxFixes"]
            );
        } else {
            anyhow::ensure!(
                matches && result["added"].is_u64(),
                "追加回执不匹配，请核对最新委托记录"
            );
            self.notice = format!(
                "本机已追加 {} 次，原工作第 {} 轮已排队。已用 {} / {} 次，完成后重新复核。",
                result["added"], result["rev"], result["fixes"], result["maxFixes"]
            );
        }
        Ok(())
    }

    pub(super) fn refresh_mission(&mut self) {
        let Some(w) = self.cur.as_ref().filter(|w| !w.mission.is_empty()) else {
            return;
        };
        if self
            .mission_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.mission_at = Some(Instant::now());
        let status = call(&json!({"cmd":"mission","action":"status","id":w.mission}))
            .unwrap_or_else(|err| json!({"error":err.to_string()}));
        self.set_mission_status(status);
    }
    fn set_mission_status(&mut self, mut status: Value) {
        if status["id"].is_string()
            && status["id"] == self.mission["id"]
            && status["epoch"] == self.mission["epoch"]
            && self.mission["timingSnapshot"].is_object()
        {
            status["timingSnapshot"] = self.mission["timingSnapshot"].take();
        }
        if self.mission["epoch"] != status["epoch"] {
            self.extension = None;
            self.ops.candidate = Value::Null;
            self.ops.findings.clear();
        }
        self.mission = status;
    }
    pub(super) fn mission_action(
        &mut self,
        key: String,
        epoch: u64,
        action: &str,
    ) -> anyhow::Result<Option<Value>> {
        let w = self
            .cur
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("请先选择委托"))?;
        anyhow::ensure!(
            w.mission == key && !key.is_empty(),
            "当前委托已变化，请刷新"
        );
        self.mission_at = None;
        if action == "refresh" {
            self.refresh_mission();
            return Ok(None);
        }
        anyhow::ensure!(
            self.mission["id"] == key && self.mission["epoch"] == epoch,
            "委托已更新，请核对最新状态"
        );
        if action == "timing" || action == "hide-timing" {
            self.mission["timingSnapshot"] = Value::Null;
            if action == "timing" {
                let data = call(&json!({"cmd":"mission","action":"timing","id":key}))?;
                anyhow::ensure!(
                    data["epoch"] == epoch && data["id"] == key,
                    "委托已变化，请刷新后重新查看耗时"
                );
                self.mission["timingSnapshot"] = json!({"lines":data["lines"],"readAt":next_forge::now(),"partial":data["partial"]});
            }
            return Ok(None);
        }
        let with_evidence = action == "retry-route";
        if with_evidence {
            anyhow::ensure!(
                self.mission["adaptive"]["stage"] == "correction",
                "只有路线待纠偏时可附依据重审"
            );
        }
        let action = if with_evidence {
            "retry-supervision"
        } else {
            action
        };
        let mut q = json!({"cmd":"mission","action":action,"id":key,"op":id(),"epoch":epoch});
        if action == "retry-supervision" {
            anyhow::ensure!(
                can_retry_supervision(&self.mission) && !self.ops.waiting,
                "当前不能重试，请刷新并核对委托状态"
            );
            q["confirm"] = json!(true);
        }
        if action == "answer" {
            anyhow::ensure!(
                self.can_answer_lead(),
                "当前暂不可答复，请刷新并核对工作状态"
            );
        }
        if action == "queue-answer" {
            anyhow::ensure!(
                self.can_queue_answer(),
                "请刷新并核对当前可提前答复的施工提问"
            );
            q["request"] = self.mission["help"]["id"].clone();
            q["rev"] = self.mission["help"]["rev"].clone();
        }
        if action == "rework" {
            anyhow::ensure!(
                self.mission["supervision"]["stage"] != "blocked",
                "请先处理未交回执的环节"
            );
            anyhow::ensure!(!self.mission["reworkBlocker"].is_object(), "请先核查副本");
        }
        let written =
            with_evidence || matches!(action, "answer" | "queue-answer" | "rework" | "post");
        if written {
            self.check_mission_draft()?;
            let value = self.input.text();
            anyhow::ensure!(!value.trim().is_empty(), "请填写本次交接内容");
            q["text"] = json!(value);
        }
        if matches!(action, "answer" | "queue-answer" | "rework") {
            anyhow::ensure!(!self.ops.waiting, "请等待当前核验完成");
            self.pin_operation(&mut q);
            return Ok(Some(q));
        }
        self.operator_call(q)?;
        if written {
            self.draft_tokens.remove(&self.draft_key());
            self.input = empty();
        }
        self.last = -1;
        self.refresh()?;
        self.notice = match action {
            "pause" => "已暂停后续推进，当前轮次仍可能完成。",
            "post" => "消息已存入委托记录，不会立即改变正在执行的指令。",
            "retry-supervision" => "已申请重试，请查看当前席位和路线审计进展。",
            _ => "委托状态已更新。",
        }
        .into();
        Ok(None)
    }
    pub(super) fn mission_button(&self, w: &Work, action: &'static str) -> Msg {
        Msg::MissionAction(
            w.mission.clone(),
            self.mission["epoch"].as_u64().unwrap_or(0),
            action,
        )
    }
    pub(super) fn mission_panel(&self, w: &Work) -> El<'_> {
        let m = &self.mission;
        let mut header = row![
            label("自主委托", 17, INK),
            space().width(Fill),
            secondary("刷新", self.mission_button(w, "refresh")),
            secondary("复制委托号", Msg::Copy(w.mission.clone()))
        ]
        .spacing(6)
        .align_y(Center);
        if m["id"] != w.mission {
            return column![
                header,
                label(format!("委托状态暂不可用  {}", field(m, "error")), 14, RED)
            ]
            .spacing(7)
            .into();
        }
        let state = field(m, "phase");
        let structure = Structure::from_status(m);
        let team = matches!(structure, Structure::Team { .. });
        let (title, hint) = phase(m, structure);
        let owner = if m["owner"] == "external" {
            "外部对话"
        } else {
            "Codex"
        };
        let owner_label = if structure == Structure::Legacy {
            "主控"
        } else {
            "实际控制者"
        };
        let review = if team && m["review"] == false {
            "单人自验"
        } else if structure != Structure::Legacy {
            "独立成品审查"
        } else if m["review"] == true {
            "独立复核"
        } else {
            "人工验收"
        };
        let accent =
            if matches!(state, "blocked" | "ready" | "waiting_peer") || self.can_queue_answer() {
                RED
            } else {
                TEAL
            };
        match state {
            "held" if m["team"]["budget"]["deadlinePassed"] != true => {
                header = header.push(action("启动委托", self.mission_button(w, "start")))
            }
            "paused" if m["team"]["budget"]["deadlinePassed"] != true => {
                header = header.push(action("恢复推进", self.mission_button(w, "resume")))
            }
            "working" | "waiting_peer" | "ready" | "reviewing" | "blocked" | "verifying" => {
                header = header.push(secondary("暂停后续推进", self.mission_button(w, "pause")))
            }
            _ => {}
        }
        let mut view = column![header].spacing(7);
        if team && m["team"].is_object() {
            view = view.push(staffing_summary(&m["team"], true));
        } else if m["adaptive"].is_object() {
            view = view.push(staffing_summary(&m["adaptive"], false));
        }
        view = view.push(label(
                format!(
                    "{title}   ·   {owner_label} {owner}   ·   {review}   ·   已返工 {} / {} 次",
                    m["fixes"], m["maxFixes"]
                ),
                14,
                accent
            ).wrapping(iced::widget::text::Wrapping::Glyph))
            .push(label(
                if m["extension"]["maxAdd"] == 0 && m["team"]["policyVersion"] == 2 {
                    "当前不能追加修正。请核对阻塞原因和终审预算。"
                } else if m["extension"]["maxAdd"] == 0 {
                    "独立复核未通过，已达返工总上限 5 次，不能再追加。"
                } else if m["extension"].is_object() {
                    "独立复核未通过，已停止。追加后会按原报告立即返工一次，完成后重新复核。"
                } else {
                    hint
                },
                13,
                MUTED
            ).wrapping(iced::widget::text::Wrapping::Glyph));
        let timing = &m["timingSnapshot"];
        if let Some(lines) = timing["lines"].as_array() {
            let age =
                (next_forge::now() - timing["readAt"].as_i64().unwrap_or_default()).max(0) / 1000;
            view = view.push(
                row![
                    label(format!("耗时快照 · {age} 秒前读取"), 13, MUTED),
                    secondary("更新耗时", self.mission_button(w, "timing")),
                    secondary("收起", self.mission_button(w, "hide-timing")),
                ]
                .spacing(8)
                .align_y(Center),
            );
            for line in team_display::details(&m["team"]) {
                view =
                    view.push(label(line, 13, INK).wrapping(iced::widget::text::Wrapping::Glyph));
            }
            for line in lines.iter().filter_map(Value::as_str) {
                view = view.push(
                    label(
                        line,
                        13,
                        if timing["partial"] == true {
                            MUTED
                        } else {
                            INK
                        },
                    )
                    .wrapping(iced::widget::text::Wrapping::Glyph),
                );
            }
        } else {
            let caption = if m["team"]["policyVersion"] == 2 {
                "查看耗时和组队预算"
            } else {
                "查看耗时"
            };
            view = view.push(secondary(caption, self.mission_button(w, "timing")));
        }
        if structure != Structure::Legacy && !team {
            let source = if m["brief"]["goalSource"] == "forge-goal" {
                "方案库"
            } else {
                "Forge 内置"
            };
            let digest = field(&m["brief"], "goalSha256");
            view = view.push(label(
                format!(
                    "本次 Goal 已固定 · {source} · {}",
                    digest.chars().take(12).collect::<String>()
                ),
                13,
                MUTED,
            ));
            view = view.push(supervision_summary(m, structure, &w.id));
        }
        let reason = field(m, "reason");
        if m["verification"].is_object() {
            view = view.push(
                label(field(&m["verification"], "summary"), 14, accent)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        if !m["extension"].is_object() && !reason.is_empty() && reason != hint {
            view =
                view.push(label(reason, 14, accent).wrapping(iced::widget::text::Wrapping::Glyph));
        }
        if can_retry_supervision(m) && !self.ops.waiting && m["adaptive"]["stage"] == "correction" {
            view = view.push(
                label(
                    if m["mode"] == "copy" {
                        "重审使用模型额度。附带依据会提交当前输入框的内容。"
                    } else {
                        "本地演练重审。附带依据会提交当前输入框的内容。"
                    },
                    13,
                    MUTED,
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
            );
            view = view.push(
                row![
                    action("附带依据重审", self.mission_button(w, "retry-route")),
                    secondary("不附依据重审", self.mission_button(w, "retry-supervision"))
                ]
                .spacing(6)
                .wrap(),
            );
        } else if can_retry_supervision(m) && !self.ops.waiting {
            let title = if m["mode"] == "copy" {
                "确认重试未交回执的环节 · 使用模型额度"
            } else {
                "重试未交回执的环节 · 本地演练"
            };
            view = view.push(action(title, self.mission_button(w, "retry-supervision")));
        }
        let help = &m["help"];
        let early = &m["earlyAnswer"];
        if early.is_object() {
            let (message, color) = match field(early, "state") {
                "queued" => (
                    "已记录，尚未生效。检查通过且问题仍有效时自动继续。".to_owned(),
                    TEAL,
                ),
                "applied" => (format!("已生效，已安排第 {} 轮。", early["nextRev"]), TEAL),
                _ => (format!("已失效，未发送。{}", field(early, "reason")), RED),
            };
            view = view.push(
                label(
                    format!(
                        "提前答复 · 第 {} 轮求助 #{}   {message}",
                        early["rev"], early["request"]
                    ),
                    14,
                    color,
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        if m["reworkBlocker"].is_object() {
            view = view.push(
                label(field(&m["reworkBlocker"], "reason"), 14, RED)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
        }
        let lead = &m["lead"];
        if lead["execution"] == "unconfirmed" {
            view = view.push(label(
                "只登记了派发，未确认是否开工。请核对运行记录和副本，无法确认时不要提交结论。",
                14,
                RED,
            ));
        } else if lead["status"] == "unknown" && lead["execution"] == "started" {
            view = view.push(label(
                "已有开工凭证，请确认工作已停止并核查本轮成果。",
                14,
                RED,
            ));
        } else if lead["status"] == "stopped" && lead["execution"] == "not_started" {
            view = view.push(label(
                "本轮未开工。请恢复开工前的成果，再按当前附件和预算决定是否退修。",
                14,
                TEAL,
            ));
        }
        if help.is_object() {
            let blocker = &help["blocker"];
            if blocker.is_object() {
                view = view.push(
                    label(field(blocker, "reason"), 14, RED)
                        .wrapping(iced::widget::text::Wrapping::Glyph),
                );
                if blocker["status"] == "unknown" && blocker["id"] != w.id {
                    view = view.push(secondary(
                        "前往核查该工作",
                        Msg::Select(field(blocker, "id").to_owned()),
                    ));
                }
            }
            let title = if help["source"] == "supervision" {
                format!("第 {} 轮监察待决", help["rev"])
            } else {
                format!("求助 #{}", help["id"])
            };
            view = view.push(label(
                format!(
                    "{title}   剩余返工 {} 次，答复将用 {} 次。{}",
                    help["remaining"],
                    help["cost"],
                    if help["canAnswer"] == true {
                        "核对后在输入框填写决定。"
                    } else if self.can_queue_answer() {
                        "可提前填写决定。通过检查后自动继续，真实副本将使用模型额度。"
                    } else if early["state"] == "queued" {
                        "无需重复提交。"
                    } else {
                        "当前暂不可答复。"
                    }
                ),
                14,
                if early["state"] == "queued" {
                    TEAL
                } else {
                    RED
                },
            ));
            if let Some(attempts) = m["reviewDecisions"].as_array() {
                for d in attempts {
                    view = view.push(
                        label(
                            format!(
                                "第 {} 轮 · 候选 #{} · 未通过项 {}   {}  {}",
                                d["rev"],
                                d["seq"],
                                d["unresolved"],
                                field(d, "reason"),
                                short(field(d, "attempt"), 240)
                            ),
                            13,
                            INK,
                        )
                        .wrapping(iced::widget::text::Wrapping::Glyph),
                    );
                }
            }
            if help["kind"] == "lead" {
                view = view.push(label(short(field(help, "attempt"), 480), 13, INK));
            }
            for row in m["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["status"] != "pass")
            {
                view = view.push(
                    label(
                        format!(
                            "{} · {}   {}   依据  {}",
                            field(row, "status"),
                            field(row, "criterion"),
                            field(row, "actual"),
                            field(row, "evidence")
                        ),
                        13,
                        INK,
                    )
                    .wrapping(iced::widget::text::Wrapping::Glyph),
                );
            }
        }
        if let (Some(max), Some(epoch), Some(seq)) = (
            m["extension"]["maxAdd"].as_u64(),
            m["epoch"].as_u64(),
            m["extension"]["seq"].as_i64(),
        ) {
            let reason = field(&m["extension"], "reason");
            if !reason.is_empty() {
                view = view.push(
                    label(format!("追加限制   {}", short(reason, 800)), 14, RED)
                        .wrapping(iced::widget::text::Wrapping::Glyph),
                );
            }
            for item in m["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["status"] != "pass")
            {
                view = view.push(
                    label(
                        format!(
                            "{} · {}  {}",
                            field(item, "status"),
                            short(field(item, "criterion"), 80),
                            short(field(item, "actual"), 160)
                        ),
                        13,
                        INK,
                    )
                    .wrapping(iced::widget::text::Wrapping::Glyph),
                );
            }
            if max > 0 && !self.ops.waiting {
                let mut choices = row![label("追加次数", 14, INK)].spacing(5).align_y(Center);
                for add in 1..=max {
                    choices = choices.push(btn(
                        format!("{add} 次"),
                        Msg::PickExtension(Some(Extension {
                            key: w.mission.clone(),
                            epoch,
                            seq,
                            add,
                        })),
                        BG,
                        INK,
                    ));
                }
                view = view.push(choices);
                if let Some(choice) = &self.extension
                    && choice.check(m).is_ok()
                {
                    let cost = if m["mode"] == "copy" {
                        "会使用本机账号额度"
                    } else {
                        "本地演练"
                    };
                    view = view.push(label(format!(
                        "候选 #{seq} · 追加 {} 次，返工上限增至 {} 次。{cost}，沿用原范围和附件。",
                        choice.add, m["maxFixes"].as_u64().unwrap_or(0) + choice.add
                    ), 14, INK)).push(row![
                        action("确认追加并立即返工", Msg::ConfirmExtension(choice.clone())),
                        secondary("取消选择", Msg::PickExtension(None))
                    ].spacing(6));
                }
            }
        }
        let mut links = row![].spacing(5);
        let mut show = false;
        if team && let Some(members) = m["team"]["members"].as_array() {
            for member in members {
                let sid = field(member, "work");
                let seat = field(member, "seat");
                if !sid.is_empty() && sid != w.id && !seat.is_empty() && member["role"] != "review"
                {
                    let title = if member["role"] == "retired" {
                        format!("查看 {seat} 历史")
                    } else {
                        format!("查看 {seat}")
                    };
                    links = links.push(secondary(&title, Msg::Select(sid.into())));
                    show = true;
                }
            }
        }
        let roster = structure != Structure::Legacy
            && m["roleRequirements"]
                .as_array()
                .is_some_and(|v| !v.is_empty());
        let lead_label = if m["adaptive"].is_object() {
            "查看 A 施工"
        } else if structure == Structure::Small {
            "查看主控施工"
        } else {
            "查看负责人"
        };
        for (member, title) in [
            ("controller", "查看主控"),
            ("builder", "查看 D 协作施工"),
            ("lead", lead_label),
            ("inspector", "查看监察"),
            ("reviewer", "查看复核"),
            ("consult", "查看咨询"),
        ] {
            if team && member != "reviewer" {
                continue;
            }
            let sid = field(&m[member], "id");
            if roster
                && m["participants"]
                    .as_array()
                    .is_some_and(|people| people.iter().any(|p| p["work"] == sid))
            {
                continue;
            }
            if member == "controller" && sid == field(&m["lead"], "id") {
                continue;
            }
            if !sid.is_empty() && sid != w.id {
                links = links.push(secondary(title, Msg::Select(sid.into())));
                show = true;
            }
        }
        if state == "ready"
            && w.duty == "lead"
            && self.tab != 5
            && m["team"]["budget"]["deadlinePassed"] != true
        {
            links = links.push(action("前往逐项验收", Msg::Tab(5)));
            show = true;
        }
        if show {
            view = view.push(links.wrap());
        }
        if let Some(path) = m["candidate"]["path"].as_str().filter(|s| !s.is_empty()) {
            let path = candidate_path(path);
            view = view.push(
                label(format!("候选 #{}   {path}", m["candidate"]["seq"]), 13, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
            );
            if matches!(state, "ready" | "delivered")
                && !self.ops.waiting
                && let Some(seq) = m["candidate"]["seq"].as_i64()
                && let Some(epoch) = m["epoch"].as_u64()
            {
                view = view.push(secondary(
                    "重新核验并打开候选目录",
                    Msg::Pickup(w.mission.clone(), epoch, seq),
                ));
            }
        }
        if let Some(name) = m["submission"]["name"].as_str() {
            view = view.push(label(
                format!("外部成果   {name}   ·   {} 字节", m["submission"]["bytes"]),
                13,
                TEAL,
            ));
        }
        if let Some(events) = m["history"].as_array() {
            if let Some(event) = events.iter().rev().find(|e| e["event"] == "fixes_extended") {
                let data = &event["data"];
                view = view.push(label(
                    format!(
                        "最近追加   {}为候选 #{} 追加 {} 次，返工上限 {} → {}",
                        if data["by"] == "external" && structure != Structure::Legacy {
                            "外部控制者"
                        } else if data["by"] == "external" {
                            "外部主控"
                        } else {
                            "本机"
                        },
                        data["seq"],
                        data["add"],
                        data["previousMax"],
                        data["maxFixes"]
                    ),
                    13,
                    TEAL,
                ));
            }
            for event in events
                .iter()
                .rev()
                .filter(|e| e["event"] == "message")
                .take(2)
            {
                view = view.push(label(
                    format!("留言  {}", short(field(&event["data"], "text"), 360)),
                    13,
                    INK,
                ));
            }
        }
        view.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reserved_review_is_not_a_started_conversation() {
        let mut m = json!({
            "structure":"small", "phase":"held", "rolesCovered":false, "rolesAssigned":true,
            "supervision":{"stage":"checking"},
            "roleRequirements":[
                {"role":"controller","label":"施工（主控）","minimum":1,"assigned":1,"started":0},
                {"role":"inspector","label":"监察","minimum":1,"assigned":1,"started":0},
                {"role":"review","label":"审查（验收成品）","minimum":1,"assigned":1,"started":0}
            ],
            "participants":[{"role":"review","label":"审查（验收成品）","work":"r",
                "status":"queued","current":true,"thread":null,"started":false,"valid":true}]
        });
        assert_eq!(phase(&m, Structure::Small).0, "暂缓");
        assert!(coverage_label(&m).contains("尚未启动"));
        assert!(role_count(&m, &m["roleRequirements"][0]).starts_with("施工（主控）"));
        assert!(role_count(&m, &m["roleRequirements"][2]).contains("累计启动 0"));
        let reserved = &m["participants"][0];
        assert!(participant_thread(reserved).is_none());
        assert!(participant_label(&m, reserved).contains("成品封存后才启动"));
        m["phase"] = json!("reviewing");
        m["reviewer"] = json!({"id":"r"});
        assert!(participant_label(&m, &m["participants"][0]).contains("对话未启动"));
        assert_ne!(phase(&m, Structure::Small).0, "成品审查中");
        m["participants"][0]["thread"] = json!("r-thread");
        m["participants"][0]["started"] = json!(true);
        m["participants"][0]["status"] = json!("running");
        m["rolesCovered"] = json!(true);
        assert_eq!(participant_thread(&m["participants"][0]), Some("r-thread"));
        assert_eq!(phase(&m, Structure::Small).0, "成品审查中");
        assert!(participant_label(&m, &m["participants"][0]).contains("执行中"));
        assert!(coverage_label(&m).contains("均已启动"));
    }

    #[test]
    fn history_and_unverified_threads_do_not_imply_current_coverage() {
        let m = json!({
            "structure":"full", "phase":"working", "rolesCovered":false,
            "rolesAssigned":true, "supervision":{"stage":"responding"}
        });
        let old = json!({"role":"review","label":"审查","current":false,
            "status":"done","thread":"previous","started":true,"valid":true});
        assert!(participant_label(&m, &old).contains("历史"));
        assert_eq!(participant_thread(&old), Some("previous"));
        let revision = json!({"participants":[old]});
        let role = json!({"role":"review","label":"审查","minimum":1,"assigned":1,"started":1});
        assert!(role_count(&revision, &role).contains("当前未分配"));
        assert!(coverage_label(&m).contains("尚未启动"));
        assert_eq!(phase(&m, Structure::Full).0, "主控处理监察意见");
        let invalid = json!({"current":true,"valid":false,"thread":"stale","started":true});
        assert!(participant_thread(&invalid).is_none());
        assert!(participant_label(&m, &invalid).contains("记录异常"));
        let legacy = json!({"phase":"working"});
        assert_eq!(phase(&legacy, Structure::from_status(&legacy)).0, "施工中");
    }

    #[test]
    fn desktop_uses_the_selected_structure_only_for_this_mission() -> anyhow::Result<()> {
        let mut app = App::initial();
        for choice in [
            Structure::Light,
            Structure::Small,
            Structure::Full,
            Structure::Team {
                start: 1,
                max: 6,
                minutes: 45,
                solo: false,
                fixes: 2,
            },
            Structure::Team {
                start: 1,
                max: 1,
                minutes: 45,
                solo: true,
                fixes: 0,
            },
            Structure::Team {
                start: 3,
                max: 5,
                minutes: 60,
                solo: false,
                fixes: 2,
            },
            Structure::Team {
                start: 6,
                max: 6,
                minutes: 45,
                solo: false,
                fixes: 1,
            },
            Structure::adaptive(2, 4),
            Structure::adaptive(2, 3),
            Structure::adaptive(3, 4),
            Structure::adaptive(2, 2),
            Structure::adaptive(3, 3),
            Structure::adaptive(4, 4),
            Structure::Adaptive {
                start: 2,
                max: 4,
                minutes: 60,
                builder: true,
            },
            Structure::Adaptive {
                start: 3,
                max: 4,
                minutes: 45,
                builder: true,
            },
            Structure::Adaptive {
                start: 3,
                max: 4,
                minutes: 60,
                builder: false,
            },
            Structure::Legacy,
        ] {
            let _ = app.handle(Msg::PickStructure(choice))?;
            let _ = app.ops.structure.picker();
            assert_eq!(app.ops.structure, choice);
            assert!(!app.ops.has_limits());
            let draft = app.ops.form_options();
            app.ops.reset();
            assert_eq!(app.ops.structure, Structure::Legacy);
            if let Some(draft) = draft {
                app.ops.restore_form(draft);
            }
            assert_eq!(app.ops.structure, choice);
            for mode in ["copy", "lab"] {
                let mut q = json!({"cmd":"mission_new","mode":mode,"held":true});
                app.ops.structure.configure(&mut q)?;
                assert_eq!(q["owner"], "codex");
                assert_eq!(
                    q["review"],
                    !matches!(choice, Structure::Team { solo: true, .. })
                );
                assert_eq!(
                    q["maxFixes"],
                    match choice {
                        Structure::Team { fixes, .. } => fixes,
                        _ => 2,
                    }
                );
                assert_eq!(q["mode"], mode);
                assert_eq!(q["held"], true);
                match choice {
                    Structure::Legacy => assert!(q.get("structure").is_none()),
                    Structure::Light => {
                        assert_eq!(q["structure"], "team");
                        assert_eq!(q["startRoles"], 1);
                        assert_eq!(q["maxRoles"], 6);
                        assert_eq!(q["teamTurns"], 10);
                        assert_eq!(q["windowTurns"], 10);
                        assert_eq!(q["review"], true);
                        assert!(matches!(
                            Structure::from_status(&q),
                            Structure::Team {
                                start: 1,
                                solo: false,
                                ..
                            }
                        ));
                        continue;
                    }
                    Structure::Small => {
                        assert_eq!(q["structure"], "small");
                        assert_eq!(q["allowConsult"], false);
                    }
                    Structure::Full => assert_eq!(q["structure"], "full"),
                    Structure::Team {
                        start,
                        max,
                        minutes,
                        ..
                    } => {
                        assert_eq!(q["structure"], "team");
                        assert_eq!(q["startRoles"], start);
                        assert_eq!(q["maxRoles"], max);
                        assert_eq!(q["threeMinutes"], minutes);
                        assert_eq!(q["teamTurns"], 48);
                        assert_eq!(q["windowTurns"], 12);
                        assert!(q.get("fourthRole").is_none());
                    }
                    Structure::Adaptive {
                        start,
                        max,
                        minutes,
                        builder,
                    } => {
                        assert_eq!(q["structure"], "adaptive");
                        assert_eq!(q["startRoles"], start);
                        assert_eq!(q["maxRoles"], max);
                        assert_eq!(q["allowConsult"], false);
                        let plan = staffing_plan(start, max, minutes, builder);
                        assert!(plan[0].contains(&format!("开工 {start} 人")));
                        assert!(plan[0].contains("B 预留"));
                        assert_eq!(plan.len(), (max - start + 1) as usize);
                        assert_eq!(
                            plan.iter().any(|s| s.contains("10 分钟")),
                            start == 2 && max >= 3
                        );
                        assert_eq!(
                            plan.iter()
                                .any(|s| s.contains(&format!("正式三人后另计 {minutes} 分钟"))),
                            start < 4 && max == 4
                        );
                        if start < 4 && max == 4 {
                            assert_eq!(q["threeMinutes"], minutes);
                            assert_eq!(
                                q["fourthRole"],
                                if builder { "builder" } else { "controller" }
                            );
                            assert_eq!(plan.last().unwrap().contains("A 兼主控并集成"), builder);
                        } else {
                            assert!(
                                q.get("threeMinutes").is_none() && q.get("fourthRole").is_none()
                            );
                        }
                    }
                }
                assert_eq!(Structure::from_status(&q), choice);
            }
        }
        Ok(())
    }

    #[test]
    fn team_rejects_short_review_budget_without_changing_the_desktop_selection() {
        let mut request = json!({"mode":"lab"});
        let selection = Structure::Team {
            start: 6,
            max: 6,
            minutes: 45,
            solo: false,
            fixes: 2,
        };
        let _ = selection.picker();
        let err = selection.configure(&mut request).unwrap_err().to_string();
        assert!(
            err.contains("缺 1 个对话") && err.contains("0 或 1 次退修"),
            "{err}"
        );
        assert_eq!(request["maxFixes"], 2);
        assert!(request.get("structure").is_none());
        let mut state = json!({"structure":"team","phase":"working","review":true,
            "team":{"policyVersion":2,"stage":"audit","formalRoles":5,"roles":6,
            "obligation":{"source":"timer","stage":"queued","id":"event1","reason":"平台时锁"},
            "budget":{"regularLimit":6,"reviewReserve":2,"remainingFixes":1},
            "seats":"A 主控 · F 待启动审计","next":"F 先独立判断"}});
        let _ = staffing_summary(&state["team"], true);
        assert_eq!(phase(&state, selection).0, "审计待启动");
        state["team"]["obligation"]["stage"] = json!("audit");
        assert_eq!(phase(&state, selection).0, "入场审计中");
        for label in [
            "已交初判，待对照",
            "已交结论，等 A 收工",
            "待启动纠偏复查",
            "纠偏复查中",
        ] {
            state["team"]["auditLabel"] = json!(label);
            let (title, hint) = phase(&state, selection);
            assert_eq!(title, label);
            assert!(!hint.contains("先提交独立判断"));
        }
        state["team"]["stage"] = json!("escalated");
        assert_eq!(phase(&state, selection).0, "待实际控制者裁定");
        assert!(phase(&state, selection).1.contains("--authority"));
    }

    #[test]
    fn team_status_distinguishes_audit_decision_and_effective_assignment() {
        let mut state = json!({"structure":"team","phase":"working","review":true,
            "team":{"initialRoles":3,"maxRoles":5,"threeMinutes":60,"roles":4,"formalRoles":3,
              "headline":"3 人在岗 + D 审计","seats":"A 施工兼主控 · B、C 施工 · D 入场审计",
              "next":"核对旧记录","controller":"A","version":7,"audit":{"outcome":"power","evidence":"调度矛盾"},
              "authorityRequired":true}
        });
        let choice = Structure::Team {
            start: 3,
            max: 5,
            minutes: 60,
            solo: false,
            fixes: 2,
        };
        assert_eq!(Structure::from_status(&state), choice);
        for (stage, title) in [
            ("audit", "入场审计中"),
            ("correction", "待纠偏复核"),
            ("correcting", "A 纠偏中"),
            ("decision", "待定岗"),
            ("handoff", "交接中"),
            ("blocked", "组队受阻"),
            ("working", "施工中"),
        ] {
            state["team"]["stage"] = json!(stage);
            assert_eq!(phase(&state, choice).0, title);
            let _ = staffing_summary(&state["team"], true);
        }
        state["phase"] = json!("paused");
        assert_eq!(phase(&state, choice).0, "已暂停");
        state["phase"] = json!("reviewing");
        assert_eq!(phase(&state, choice).0, "独立终审中");
    }

    #[test]
    fn adaptive_status_keeps_the_selected_plan_after_promotion_and_marks_handoff() {
        let mut app = App::initial();
        let work = Work {
            mission: "m".into(),
            id: "a".into(),
            ..Default::default()
        };
        let mut state = json!({"id":"m","epoch":1,"phase":"working","supervision":{"stage":"working"},
            "adaptive":{"initialRoles":2,"maxRoles":4,"stage":"watching",
                "headline":"累计施工 10 分钟","seats":"A 施工兼主控 · B 预留",
                "next":"正式三人后另计 45 分钟补 D","transition":"C 已到岗"}});
        let choice = Structure::adaptive(2, 4);
        for (effective, count) in [("micro", 2), ("small", 3), ("full", 4)] {
            state["structure"] = json!(effective);
            state["adaptive"]["roles"] = json!(count);
            assert_eq!(Structure::from_status(&state), choice);
            app.set_mission_status(state.clone());
            let _ = app.mission_panel(&work);
        }
        for (stage, expected) in [
            ("initial", "独立初判"),
            ("compare", "交叉核对"),
            ("audit", "路线审计"),
            ("submit", "提交交接"),
            ("finishing", "确认履职"),
        ] {
            state["adaptive"]["stage"] = json!(stage);
            assert!(phase(&state, choice).0.contains(expected));
        }
        state["phase"] = json!("blocked");
        state["adaptive"]["stage"] = json!("correction");
        assert!(phase(&state, choice).0.contains("暂不转正"));
        state["phase"] = json!("paused");
        assert_eq!(phase(&state, choice).0, "已暂停");
        for (role, id) in [
            ("lead", "A"),
            ("review", "B"),
            ("inspector", "C"),
            ("controller", "D"),
            ("builder", "D"),
        ] {
            let p = json!({"role":role,"current":true,"valid":true,"started":false});
            assert!(participant_label(&state, &p).starts_with(id));
            if role == "review" {
                assert!(participant_label(&state, &p).contains("预留"));
            }
        }
    }

    #[test]
    fn prior_inspection_cannot_look_like_the_current_conclusion() {
        let mut supervision = json!({"stage":"checking","finding":{"status":"clear"}});
        assert_eq!(finding_heading(&supervision), "上次监察意见");
        supervision["finding"]["status"] = json!("risk");
        assert_eq!(finding_heading(&supervision), "上次监察意见");
        supervision["stage"] = json!("working");
        assert_eq!(finding_heading(&supervision), "在途监察");
        assert_eq!(finding_heading(&json!({"stage":"checking"})), "在途监察");
    }

    #[test]
    fn retry_requires_an_explicit_current_supervision_block() {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "lead".into(),
            mission: "m".into(),
            duty: "lead".into(),
            ..Work::default()
        });
        let mut m = json!({"id":"m","epoch":7,"phase":"blocked"});
        assert!(!can_retry_supervision(&m));
        m["supervision"] = json!({"stage":"blocked","canRetry":true});
        assert!(can_retry_supervision(&m));
        app.set_mission_status(m.clone());
        assert!(app.mission_action("m".into(), 7, "retry-route").is_err());
        m["adaptive"] = json!({"stage":"correction","audit":{"outcome":"blocked","action":"补齐验证","evidence":"缺结果"}});
        app.set_mission_status(m.clone());
        assert!(app.mission_action("m".into(), 7, "retry-route").is_err());
        let _ = app.mission_panel(app.cur.as_ref().unwrap());
        m["adaptive"] = Value::Null;
        app.set_mission_status(m.clone());
        assert!(
            app.mission_action("m".into(), 6, "retry-supervision")
                .is_err()
        );
        assert!(app.mission_action("m".into(), 7, "rework").is_err());
        for (phase, stage, allow) in [
            ("blocked", "blocked", false),
            ("blocked", "finished", true),
            ("working", "blocked", true),
        ] {
            m["phase"] = json!(phase);
            m["supervision"] = json!({"stage":stage, "canRetry":allow});
            assert!(!can_retry_supervision(&m));
            app.set_mission_status(m.clone());
            assert!(
                app.mission_action("m".into(), 7, "retry-supervision")
                    .is_err()
            );
        }
        assert!(app.retry_ops.is_empty());
    }

    #[test]
    fn local_execution_finding_is_explicit_and_bound_to_the_selected_turn() -> anyhow::Result<()> {
        let mut app = App::initial();
        let w = Work {
            id: "lead".into(),
            mission: "m".into(),
            duty: "lead".into(),
            rev: 2,
            sent: true,
            status: "unknown".into(),
            ..Work::default()
        };
        app.cur = Some(w.clone());
        let mut m = json!({"id":"m","phase":"blocked","epoch":4,
            "lead":{"id":"lead","rev":2,"status":"unknown","execution":"unconfirmed"}});
        app.set_mission_status(m.clone());
        let selected = DraftToken::new(&w, &m);
        assert!(app.execution_request(&selected, "not_started").is_err());
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert('证'),
        )))?;
        assert!(app.execution_request(&selected, "unconfirmed").is_err());
        for answer in ["not_started", "started"] {
            let extra = app.execution_request(&selected, answer)?;
            assert_eq!(extra["execution"], answer);
            assert_eq!(extra["reason"], "证");
            assert_eq!(extra["epoch"], 4);
        }
        m["lead"]["execution"] = json!("started");
        app.set_mission_status(m.clone());
        assert!(app.execution_request(&selected, "not_started").is_err());
        m["epoch"] = json!(5);
        app.set_mission_status(m);
        assert!(app.execution_request(&selected, "started").is_err());
        assert!(app.retry_ops.is_empty());
        assert_eq!(app.input.text(), "证");
        Ok(())
    }

    // Exercise the desktop's actual request registration and completion path
    // without starting the host. Supply the snapshots in a deterministic order.
    fn pending() -> (App, u64, Value) {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "lead".into(),
            mission: "m".into(),
            duty: "lead".into(),
            rev: 3,
            ..Work::default()
        });
        app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":9,
            "candidate":{"seq":42},"extension":{"seq":42,"maxAdd":3}}));
        let choice = Extension {
            key: "m".into(),
            epoch: 9,
            seq: 42,
            add: 3,
        };
        let q = choice.request(&app.mission).unwrap();
        let generation = app.begin_files(&q).unwrap();
        assert!(app.notice.contains("正在核验"));
        let receipt = json!({"id":"m","op":q["op"],"epoch":10,"seq":42,"added":3,
            "rev":4,"fixes":3,"maxFixes":5,"phase":"working"});
        (app, generation, receipt)
    }

    fn refresh_first(app: &mut App, limit: u64) {
        app.mission_at = Some(Instant::now());
        app.last = 99;
        app.set_mission_status(json!({"id":"m","phase":"working","epoch":10,
            "lead":{"id":"lead","rev":4},"fixes":3,"maxFixes":limit}));
        let work = app.cur.as_mut().unwrap();
        work.rev = 4;
        app.ops.reset_for(&work.mission);
        assert!(app.ops.waiting && app.ops.extending.is_some());
        assert!(app.begin_files(&json!({"cmd":"compare"})).is_none());
    }

    #[test]
    fn completed_reviewer_draft_cannot_answer_the_next_question() -> anyhow::Result<()> {
        let mut app = App::initial();
        let reviewer = Work {
            id: "review-1".into(),
            mission: "m".into(),
            duty: "review".into(),
            status: "done".into(),
            rev: 1,
            ..Work::default()
        };
        app.switch_work(Some(reviewer.clone()));
        let first = json!({"id":"m","phase":"blocked","epoch":9,"owner":"external",
            "lead":{"id":"lead","rev":1},"needsAnswer":true,
            "help":{"id":1,"kind":"review","seq":42,"rev":1,"canAnswer":true},
            "candidate":{"seq":42}});
        app.set_mission_status(first.clone());
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert('甲'),
        )))?;
        assert_eq!(app.advice_request("m", 9)?["text"], "甲");
        let mut refresh = first.clone();
        refresh["history"] = json!([{"event":"message"}]);
        app.set_mission_status(refresh.clone());
        assert!(!app.stale_draft(&reviewer));
        refresh["help"]["id"] = json!(2);
        app.set_mission_status(refresh);
        assert!(app.advice_request("m", 9).is_err());
        let mut rebound = first.clone();
        rebound["epoch"] = json!(10);
        app.set_mission_status(rebound);
        assert!(app.advice_request("m", 10).is_err());
        // Another controller answers. The original reviewer stays selected.
        let second = json!({"id":"m","phase":"blocked","epoch":13,"owner":"external",
            "lead":{"id":"lead","rev":2},"needsAnswer":true,
            "help":{"id":2,"kind":"review","seq":77,"rev":2,"canAnswer":true},
            "candidate":{"seq":77}});
        app.set_mission_status(second.clone());
        assert_eq!(
            app.cur.as_ref().unwrap().review_token(),
            reviewer.review_token()
        );
        assert!(app.advice_request("m", 13).is_err());
        assert_eq!(app.input.text(), "甲");
        assert!(!app.ops.waiting);
        assert!(app.stale_draft(&reviewer));
        // Editing and reselecting the old reviewer do not consent to reuse.
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert('乙'),
        )))?;
        app.switch_work(None);
        app.switch_work(Some(reviewer.clone()));
        app.set_mission_status(second.clone());
        assert_eq!(app.input.text(), "甲乙");
        assert!(app.advice_request("m", 13).is_err());
        let _ = app.handle(Msg::RecheckDraft(DraftToken::new(&reviewer, &first)))?;
        assert!(app.advice_request("m", 13).is_err());
        let _ = app.handle(Msg::RecheckDraft(DraftToken::new(&reviewer, &second)))?;
        assert!(!app.stale_draft(&reviewer));
        assert!(app.notice.contains("尚未发送") && !app.ops.waiting);
        let q = app.advice_request("m", 13)?;
        assert_eq!(q["seq"], 77);
        assert_eq!(q["text"], "甲乙");
        assert_eq!(q["epoch"], 13);
        // A delayed success may clear only the submitted draft. Explicitly
        // adopting the same text for a new question creates a different draft.
        let g = app.begin_files(&q).unwrap();
        let mut third = second.clone();
        third["epoch"] = json!(17);
        third["help"]["id"] = json!(3);
        third["help"]["seq"] = json!(95);
        third["candidate"]["seq"] = json!(95);
        app.set_mission_status(third.clone());
        let _ = app.handle(Msg::RecheckDraft(DraftToken::new(&reviewer, &third)))?;
        app.finish_extension(
            g,
            &json!({"id":"m","op":q["op"],"rev":3,"fixes":2,
            "maxFixes":5,"request":2}),
        )?;
        assert_eq!(app.advice_request("m", 17)?["text"], "甲乙");
        Ok(())
    }

    #[test]
    fn timing_snapshot_is_explicit_and_never_crosses_mission_or_epoch() -> anyhow::Result<()> {
        let mut app = App::initial();
        app.cur = Some(Work {
            mission: "m".into(),
            ..Work::default()
        });
        let state = json!({"id":"m","phase":"working","epoch":3});
        for next in [
            json!({"id":"n","epoch":3}),
            json!({"id":"m","epoch":4}),
            json!({"error":"missing"}),
        ] {
            app.set_mission_status(state.clone());
            app.mission["timingSnapshot"] = json!({"lines":["耗时"],"readAt":next_forge::now()});
            app.set_mission_status(state.clone());
            assert_eq!(app.mission["timingSnapshot"]["lines"][0], "耗时");
            let _ = app.mission_panel(app.cur.as_ref().unwrap());
            assert!(app.mission_action("other".into(), 3, "timing").is_err());
            app.set_mission_status(next);
            assert!(app.mission["timingSnapshot"].is_null());
        }
        Ok(())
    }

    #[test]
    fn old_mission_draft_cannot_become_a_lead_answer_or_rework() -> anyhow::Result<()> {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "consult".into(),
            mission: "m".into(),
            duty: "consult".into(),
            status: "done".into(),
            rev: 1,
            ..Work::default()
        });
        app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":3,
            "needsAnswer":true,"help":{"kind":"lead","id":1,"rev":1,"canAnswer":true}}));
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert('乙'),
        )))?;
        app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":7,
            "needsAnswer":true,"help":{"kind":"lead","id":2,"rev":2,"canAnswer":true}}));
        assert!(app.mission_action("m".into(), 7, "answer").is_err());
        app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":11,
            "needsAnswer":false,"questionStop":{"work":"lead","rev":4}}));
        assert!(app.mission_action("m".into(), 11, "rework").is_err());
        assert_eq!(app.input.text(), "乙");
        assert!(app.retry_ops.is_empty());
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Backspace,
        )))?;
        assert!(app.input.text().is_empty());
        let _ = app.handle(Msg::Edit(text_editor::Action::Edit(
            text_editor::Edit::Insert('丙'),
        )))?;
        app.mission["reworkBlocker"] = json!({"status":"files.unavailable"});
        assert!(app.mission_action("m".into(), 11, "rework").is_err());
        assert!(app.retry_ops.is_empty());
        app.mission["reworkBlocker"] = Value::Null;
        let q = app.mission_action("m".into(), 11, "rework")?.unwrap();
        assert_eq!(q["text"], "丙");
        assert_eq!(q["epoch"], 11);
        Ok(())
    }

    #[test]
    fn queue_answer_honors_the_selected_draft_and_reports_only_registration() -> anyhow::Result<()>
    {
        let mut app = App::initial();
        let work = Work {
            id: "lead".into(),
            mission: "m".into(),
            rev: 3,
            ..Work::default()
        };
        app.cur = Some(work.clone());
        let mut s = json!({"id":"m","phase":"working","epoch":9,"lead":{"id":"lead","rev":3},
            "help":{"kind":"lead","canQueueAnswer":true,"canAnswer":false,"id":2,"rev":3}});
        app.set_mission_status(s.clone());
        app.input = text_editor::Content::with_text("核对旧格式");
        app.draft_tokens
            .insert(work.id.clone(), DraftToken::new(&work, &s));
        assert!(app.can_queue_answer() && !app.can_answer_lead());
        assert_eq!(phase(&s, Structure::Legacy).0, "施工提问可提前答复");
        assert!(app.mission_action("m".into(), 8, "queue-answer").is_err());
        s["help"]["id"] = json!(3);
        app.set_mission_status(s.clone());
        assert!(app.mission_action("m".into(), 9, "queue-answer").is_err());
        s["help"]["id"] = json!(2);
        app.set_mission_status(s.clone());
        let q = app.mission_action("m".into(), 9, "queue-answer")?.unwrap();
        assert_eq!(q["request"], 2);
        assert_eq!(q["rev"], 3);
        assert_eq!(q["text"], "核对旧格式");
        let g = app.begin_files(&q).unwrap();
        assert!(app.mission_action("m".into(), 9, "queue-answer").is_err());
        app.finish_extension(g, &json!({"error":"未取得回执"}))?;
        assert_eq!(app.input.text(), "核对旧格式");
        assert_eq!(
            app.mission_action("m".into(), 9, "queue-answer")?.unwrap(),
            q
        );
        let g = app.begin_files(&q).unwrap();
        let receipt = json!({"id":"m","op":q["op"],"earlyAnswer":{
            "op":q["op"],"state":"queued","request":2,"rev":3}});
        app.finish_extension(g, &receipt)?;
        assert!(app.notice.contains("已记录") && !app.notice.contains("已排队"));
        assert!(app.input.text().is_empty());
        s["help"]["canQueueAnswer"] = json!(false);
        s["earlyAnswer"] = receipt["earlyAnswer"].clone();
        assert_eq!(phase(&s, Structure::Legacy).0, "已记录答复，尚未生效");
        app.set_mission_status(s);
        assert!(!app.can_queue_answer());
        Ok(())
    }

    #[test]
    fn inspection_answer_receipt_does_not_name_the_previous_question() -> anyhow::Result<()> {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "lead".into(),
            mission: "m".into(),
            ..Work::default()
        });
        let s = json!({"id":"m","phase":"blocked","epoch":7,"needsAnswer":true,
            "help":{"kind":"lead","id":1,"rev":2,"source":"supervision","canAnswer":true}});
        assert_eq!(phase(&s, Structure::Small).0, "监察待决");
        app.set_mission_status(s);
        app.input = text_editor::Content::with_text("请核对第二入口");
        let q = app.mission_action("m".into(), 7, "answer")?.unwrap();
        let generation = app.begin_files(&q).unwrap();
        app.finish_extension(
            generation,
            &json!({"id":"m","op":q["op"],"rev":3,"fixes":0,
            "maxFixes":2,"request":1,"source":"supervision"}),
        )?;
        assert!(app.notice.contains("监察待决") && !app.notice.contains("求助 #"));
        Ok(())
    }

    #[test]
    fn lead_answer_waits_for_consult_reconciliation_even_at_same_epoch() {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "lead".into(),
            mission: "m".into(),
            ..Work::default()
        });
        let mut pending = json!({"id":"m","phase":"blocked","epoch":6,"needsAnswer":true,
            "lead":{"status":"done"},"help":{"kind":"lead","canAnswer":false,
            "blocker":{"id":"consult","status":"unknown","reason":"请先核查协查工作"}}});
        app.set_mission_status(pending.clone());
        assert!(!app.can_answer_lead());
        assert!(
            app.mission_action("m".into(), 6, "answer")
                .unwrap_err()
                .to_string()
                .contains("暂不可答复")
        );
        pending["help"]["blocker"] = Value::Null;
        pending["help"]["canAnswer"] = json!(true);
        app.set_mission_status(pending);
        assert!(app.can_answer_lead());
    }

    #[test]
    fn lead_decisions_keep_the_draft_and_operation_on_a_copy_check_error() -> anyhow::Result<()> {
        for action in ["answer", "rework"] {
            let mut app = App::initial();
            app.cur = Some(Work {
                id: "lead".into(),
                mission: "m".into(),
                ..Work::default()
            });
            app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":9,
                "needsAnswer":action=="answer","help":{"kind":"lead","canAnswer":action=="answer"}}));
            app.input = text_editor::Content::with_text("按原材料复测");
            let q = app.mission_action("m".into(), 9, action)?.unwrap();
            let g = app.begin_files(&q).unwrap();
            assert!(app.mission_action("m".into(), 9, action).is_err());
            app.finish_extension(g, &json!({"error":"副本已变化"}))?;
            assert!(app.notice.contains("副本已变化"));
            assert_eq!(app.input.text(), "按原材料复测");
            assert_eq!(app.mission_action("m".into(), 9, action)?.unwrap(), q);
            let g = app.begin_files(&q).unwrap();
            refresh_first(&mut app, 5);
            let mut receipt = json!({"id":"m","op":q["op"],"rev":4,"fixes":3,"maxFixes":5});
            if action == "answer" {
                receipt["request"] = json!(2);
            }
            app.finish_extension(g, &receipt)?;
            assert!(app.notice.contains(if action == "answer" {
                "未扣返工次数"
            } else {
                "已退修一次"
            }));
            assert!(app.input.text().is_empty() && !app.ops.waiting);
            assert!(app.retry_ops.is_empty());
        }
        Ok(())
    }

    #[test]
    fn advice_stays_with_the_selected_decision_and_preserves_new_edits() -> anyhow::Result<()> {
        let mut app = App::initial();
        app.cur = Some(Work {
            id: "lead".into(),
            mission: "m".into(),
            ..Work::default()
        });
        app.set_mission_status(json!({"id":"m","phase":"blocked","epoch":9,
            "help":{"kind":"review","seq":42,"canAnswer":true},"candidate":{"seq":42}}));
        assert!(app.advice_request("m", 9).is_err());
        app.input = text_editor::Content::with_text("核对边界");
        assert!(app.advice_request("m", 8).is_err());
        assert!(app.advice_request("other", 9).is_err());
        let q = app.advice_request("m", 9)?;
        assert_eq!(q["action"], "advise");
        assert_eq!(q["seq"], 42);
        let g = app.begin_files(&q).unwrap();
        assert!(app.advice_request("m", 9).is_err());
        refresh_first(&mut app, 5);
        app.input = text_editor::Content::with_text("新草稿");
        app.finish_extension(
            g,
            &json!({"id":"m","op":q["op"],"request":2,
            "rev":4,"fixes":3,"maxFixes":5}),
        )?;
        assert!(app.notice.contains("已答复求助 #2"));
        assert_eq!(app.input.text(), "新草稿");
        assert!(!app.ops.waiting);
        Ok(())
    }

    #[test]
    fn extension_success_after_revision_refresh_replaces_the_pending_notice() {
        let (mut app, g, receipt) = pending();
        refresh_first(&mut app, 5);
        assert_ne!(app.ops.generation, g);
        let _ = app.update(Msg::Checked(g, Box::new(receipt)));
        assert!(app.notice.contains("本机已追加 3 次") && app.notice.contains("3 / 5"));
        assert!(!app.notice.contains("正在核验"));
        assert!(!app.ops.waiting && app.ops.extending.is_none());
        assert!(app.mission_at.is_none() && app.last == -1);
        assert_eq!(app.mission["epoch"], 10);
    }

    #[test]
    fn extension_conflict_after_external_revision_refresh_shows_local_error() {
        let (mut app, g, _) = pending();
        refresh_first(&mut app, 4);
        let error = json!({"error":"委托授权或版本已变化，请重新读取"});
        let _ = app.update(Msg::Checked(g, Box::new(error)));
        assert!(app.notice.contains("委托授权或版本已变化"));
        assert!(!app.notice.contains("正在核验") && !app.notice.contains("本机已追加"));
        assert_eq!(app.mission["maxFixes"], 4);
        assert!(!app.ops.waiting && app.ops.extending.is_none());
        assert!(app.mission_at.is_none() && app.last == -1);
    }

    #[test]
    fn switching_missions_discards_old_success_and_error_without_unlocking_a_new_request() {
        let (mut app, g, receipt) = pending();
        app.cur.as_mut().unwrap().mission = "other".into();
        app.ops.reset_for("other");
        assert!(!app.ops.waiting && app.ops.extending.is_none());
        let current = app
            .begin_files(&json!({"cmd":"mission","action":"extend",
            "id":"other","op":"new"}))
            .unwrap();
        app.notice = "另一委托".into();
        for stale in [receipt, json!({"error":"旧操作"})] {
            let _ = app.update(Msg::Checked(g, Box::new(stale)));
            assert_eq!(app.notice, "另一委托");
            assert!(app.ops.waiting);
        }
        let _ = app.update(Msg::Checked(current, Box::new(json!({"error":"本次操作"}))));
        assert!(app.notice.contains("本次操作") && !app.ops.waiting);
    }

    #[test]
    fn ordinary_checks_still_expire_on_revision_change() {
        let mut app = App::initial();
        let g = app.begin_files(&json!({"cmd":"compare"})).unwrap();
        app.ops.reset_for("m");
        app.notice = "已换轮".into();
        let _ = app.update(Msg::Checked(g, Box::new(json!({"changes":["old"]}))));
        assert_eq!(app.notice, "已换轮");
        assert!(!app.ops.waiting && app.ops.comparison.is_null());
    }

    #[test]
    fn extension_confirmation_is_bound_to_the_selected_mission_and_review() -> anyhow::Result<()> {
        let choice = Extension {
            key: "m".into(),
            epoch: 9,
            seq: 42,
            add: 3,
        };
        let state = json!({"id":"m","phase":"blocked","epoch":9,"candidate":{"seq":42},
            "extension":{"seq":42,"maxAdd":3}});
        let q = choice.request(&state)?;
        assert_eq!(q["action"], "extend");
        assert_eq!(q["confirm"], true);
        assert_eq!(q["add"], 3);
        assert_eq!(q["seq"], 42);
        assert_eq!(q["epoch"], 9);
        assert!(!field(&q, "op").is_empty());
        assert!(q.get("text").is_none());
        for (pointer, value) in [
            ("/id", json!("other")),
            ("/epoch", json!(10)),
            ("/phase", json!("working")),
            ("/candidate/seq", json!(43)),
            ("/extension/maxAdd", json!(2)),
            ("/extension", Value::Null),
        ] {
            let mut stale = state.clone();
            *stale.pointer_mut(pointer).unwrap() = value;
            assert!(choice.request(&stale).is_err(), "{pointer}");
        }
        Ok(())
    }
}

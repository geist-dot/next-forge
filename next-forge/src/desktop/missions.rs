//! Cached mission status for the currently selected Work only.
use super::*;
use iced::widget::column;

/// A manual choice on the mission form. No inference from task content or owner.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub enum Structure {
    #[default]
    Legacy,
    Small,
    Full,
}

impl Structure {
    fn from_status(m: &Value) -> Self {
        match field(m, "structure") {
            "small" => Self::Small,
            "full" => Self::Full,
            _ => Self::Legacy,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Legacy => "原流程",
            Self::Small => "小任务 · 施工（主控）",
            Self::Full => "大任务 · 主控与施工分开",
        }
    }

    pub(super) fn picker(self) -> El<'static> {
        let mut options = row![].spacing(6);
        for item in [Self::Small, Self::Full, Self::Legacy] {
            let msg = Msg::PickStructure(item);
            options = options.push(if item == self {
                btn(item.title(), msg, INK, PAPER)
            } else {
                secondary(item.title(), msg)
            });
        }
        let hint = match self {
            Self::Small => "主控亲自施工，另设监察和成品审查，共三个角色。",
            Self::Full => "主控负责派工，施工、监察和成品审查各自独立，共四个角色。",
            Self::Legacy => "沿用原有委托流程，负责人施工后独立复核，无在途监察。",
        };
        let mut picker = column![options.wrap(), label(hint, 13, MUTED)].spacing(6);
        if self != Self::Legacy {
            picker = picker.push(label(
                "每个角色至少一名参与者，分别为本次任务新建对话。成品封存后才启动审查，返工后另开审查对话。",
                13,
                MUTED,
            ));
        }
        picker.into()
    }

    pub(super) fn configure(self, request: &mut Value) {
        request["owner"] = json!("codex");
        request["review"] = json!(true);
        request["maxFixes"] = json!(2);
        match self {
            Self::Legacy => {}
            Self::Small => {
                request["structure"] = json!("small");
                request["allowConsult"] = json!(false);
            }
            Self::Full => request["structure"] = json!("full"),
        }
    }
}

fn supervision_stage(stage: &str) -> &'static str {
    match stage {
        "planning" => "拟定计划",
        "inspecting" => "检查计划",
        "dispatching" => "主控派工",
        "working" => "施工中",
        "checking" => "核查进展",
        "responding" => "主控处理监察意见",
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
        field(role, "label"),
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
    let who = field(p, "label");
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

fn supervision_summary(m: &Value, structure: Structure, selected: &str) -> El<'static> {
    let supervision = &m["supervision"];
    let decision = &supervision["decision"];
    let finding = &supervision["finding"];
    let mut view = column![label(structure.title(), 14, INK)].spacing(4);
    if let Some(required) = m["roleRequirements"].as_array().filter(|v| !v.is_empty()) {
        view = view.push(role_roster(m, required, selected));
    } else {
        let mut roles = Vec::new();
        for (role, title) in [("controller", "主控"), ("inspector", "监察")] {
            let member = &m[role];
            if member["id"].is_string() && member["status"].is_string() {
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
    view = view.push(label(format!("在途监察   {finding_label}"), 14, color));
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

fn phase(m: &Value, structure: Structure) -> (&'static str, &'static str) {
    match field(m, "phase") {
        "held" => ("暂缓", "等待启动"),
        "working" if m["supervision"]["repairPending"] == true => (
            if m["supervision"]["stage"] == "responding" {
                "主控核对返工范围"
            } else {
                "返工前监察"
            },
            "本轮尚未开工。先核对原要求、退修证据和需要裁决的取舍，其他委托可继续。",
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
            anyhow::ensure!(
                matches
                    && result["rev"].is_u64()
                    && result["fixes"].is_u64()
                    && result["maxFixes"].is_u64()
                    && (pending.action == "rework" || result["request"].is_u64()),
                "主控决定回执不匹配，请核对委托"
            );
            self.retry_ops.retain(|_, op| *op != pending.op);
            if draft == self.submitted_draft(&self.input.text()) {
                self.draft_tokens.remove(&draft.work);
                self.input = empty();
            }
            let message = match pending.action.as_str() {
                "rework" => "已退修一次".to_owned(),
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
    fn set_mission_status(&mut self, status: Value) {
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
        if action == "rework" {
            anyhow::ensure!(
                self.mission["supervision"]["stage"] != "blocked",
                "请先处理未交回执的环节"
            );
            anyhow::ensure!(!self.mission["reworkBlocker"].is_object(), "请先核查副本");
        }
        let written = matches!(action, "answer" | "rework" | "post");
        if written {
            self.check_mission_draft()?;
            let value = self.input.text();
            anyhow::ensure!(!value.trim().is_empty(), "请填写本次交接内容");
            q["text"] = json!(value);
        }
        if matches!(action, "answer" | "rework") {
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
            "retry-supervision" => "已提交重试，请查看最新的主控和监察进展。",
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
        let review = if structure != Structure::Legacy {
            "独立成品审查"
        } else if m["review"] == true {
            "独立复核"
        } else {
            "人工验收"
        };
        let accent = if matches!(state, "blocked" | "ready" | "waiting_peer") {
            RED
        } else {
            TEAL
        };
        match state {
            "held" => header = header.push(action("启动委托", self.mission_button(w, "start"))),
            "paused" => header = header.push(action("恢复推进", self.mission_button(w, "resume"))),
            "working" | "waiting_peer" | "ready" | "reviewing" | "blocked" | "verifying" => {
                header = header.push(secondary("暂停后续推进", self.mission_button(w, "pause")))
            }
            _ => {}
        }
        let mut view = column![
            header,
            label(
                format!(
                    "{title}   ·   {owner_label} {owner}   ·   {review}   ·   已返工 {} / {} 次",
                    m["fixes"], m["maxFixes"]
                ),
                14,
                accent
            ),
            label(
                if m["extension"]["maxAdd"] == 0 {
                    "独立复核未通过，已达返工总上限 5 次，不能再追加。"
                } else if m["extension"].is_object() {
                    "独立复核未通过，已停止。追加后会按原报告立即返工一次，完成后重新复核。"
                } else {
                    hint
                },
                13,
                MUTED
            )
        ]
        .spacing(7);
        if structure != Structure::Legacy {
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
        if can_retry_supervision(m) && !self.ops.waiting {
            let title = if m["mode"] == "copy" {
                "确认重试未交回执的环节 · 使用模型额度"
            } else {
                "重试未交回执的环节 · 本地演练"
            };
            view = view.push(action(title, self.mission_button(w, "retry-supervision")));
        }
        let help = &m["help"];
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
            view = view.push(label(
                format!(
                    "求助 #{}   剩余返工 {} 次，答复将用 {} 次。{}",
                    help["id"],
                    help["remaining"],
                    help["cost"],
                    if help["canAnswer"] == true {
                        "核对后在输入框填写决定。"
                    } else {
                        "当前暂不可答复。"
                    }
                ),
                14,
                RED,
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
        let roster = structure != Structure::Legacy
            && m["roleRequirements"]
                .as_array()
                .is_some_and(|v| !v.is_empty());
        let lead_label = if structure == Structure::Small {
            "查看主控施工"
        } else {
            "查看负责人"
        };
        for (member, title) in [
            ("controller", "查看主控"),
            ("lead", lead_label),
            ("inspector", "查看监察"),
            ("reviewer", "查看复核"),
            ("consult", "查看咨询"),
        ] {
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
        if state == "ready" && w.duty == "lead" && self.tab != 5 {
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
        for choice in [Structure::Small, Structure::Full, Structure::Legacy] {
            let _ = app.handle(Msg::PickStructure(choice))?;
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
                app.ops.structure.configure(&mut q);
                assert_eq!(q["owner"], "codex");
                assert_eq!(q["review"], true);
                assert_eq!(q["maxFixes"], 2);
                assert_eq!(q["mode"], mode);
                assert_eq!(q["held"], true);
                match choice {
                    Structure::Legacy => assert!(q.get("structure").is_none()),
                    Structure::Small => {
                        assert_eq!(q["structure"], "small");
                        assert_eq!(q["allowConsult"], false);
                    }
                    Structure::Full => assert_eq!(q["structure"], "full"),
                }
                assert_eq!(Structure::from_status(&q), choice);
            }
        }
        Ok(())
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

use super::*;
use iced::widget::column;
use std::collections::{BTreeMap, BTreeSet};

const VERDICTS: [(&str, &str); 4] = [
    ("untested", "未测试"),
    ("blocked", "受阻"),
    ("fail", "未通过"),
    ("pass", "通过"),
];
#[derive(Clone)]
pub(super) struct Finding {
    pub status: &'static str,
    pub actual: String,
    pub evidence: String,
}
impl Default for Finding {
    fn default() -> Self {
        Self {
            status: "untested",
            actual: String::new(),
            evidence: String::new(),
        }
    }
}
impl Finding {
    fn reason(&self, structured: bool) -> Option<&'static str> {
        if structured {
            match self.status {
                "pass" => {}
                "fail" => return Some("未通过，须修复后重新验收"),
                "blocked" => return Some("受阻，须先解决阻碍"),
                _ => return Some("尚未测试"),
            }
        }
        if self.actual.trim().is_empty() {
            return Some("缺少核对结果");
        }
        if structured && self.evidence.trim().is_empty() {
            return Some("缺少验收依据");
        }
        if self.actual.len() > 2048 || self.evidence.len() > 2048 {
            return Some("单个输入框内容超过 2048 字节");
        }
        None
    }
}
pub(super) struct FormOptions {
    waits: Option<waits::Draft>,
    structure: missions::Structure,
    hold: bool,
    review_all: bool,
    limit: String,
    scope_input: String,
    criteria: String,
}
#[derive(Default)]
pub(super) struct Panel {
    pub board: Value,
    pub structure: missions::Structure,
    pub waits: Option<waits::Draft>,
    pub hold: bool,
    pub review_all: bool,
    pub archive: bool,
    pub strict: bool,
    pub proof: Value,
    pub checking_archive: Option<i64>,
    pub archive_result: Option<(i64, String, bool)>,
    pub limit: String,
    pub scope_input: String,
    pub criteria: String,
    pub candidate: Value,
    pub findings: Vec<Finding>,
    pub pending: Vec<Value>,
    pub deployments: Vec<Value>,
    pub deployment: Value,
    pub page: usize,
    pub deploy_page: usize,
    pub file_view: Value,
    pub carry: BTreeSet<String>,
    pub generation: u64,
    pub extending: Option<missions::PendingExtension>,
    pub comparison: Value,
    pub choices: BTreeMap<String, String>,
    pub waiting: bool,
}
impl Panel {
    pub(super) fn has_limits(&self) -> bool {
        self.hold
            || self
                .waits
                .as_ref()
                .is_some_and(|draft| !draft.selected.is_empty())
            || self.review_all
            || self.archive
            || !self.limit.trim().is_empty()
            || !self.scope_input.trim().is_empty()
            || !self.criteria.trim().is_empty()
    }
    pub(super) fn form_options(&self) -> Option<FormOptions> {
        (self.has_limits() || self.structure != missions::Structure::Legacy).then(|| FormOptions {
            waits: self.waits.clone(),
            structure: self.structure,
            hold: self.hold,
            review_all: self.review_all,
            limit: self.limit.clone(),
            scope_input: self.scope_input.clone(),
            criteria: self.criteria.clone(),
        })
    }
    pub(super) fn restore_form(&mut self, options: FormOptions) {
        self.waits = options.waits;
        self.structure = options.structure;
        self.hold = options.hold;
        self.review_all = options.review_all;
        self.limit = options.limit;
        self.scope_input = options.scope_input;
        self.criteria = options.criteria;
        self.archive = false;
    }
    pub(super) fn checks(&self) -> Vec<Value> {
        list(&self.candidate["criteria"])
            .iter()
            .zip(&self.findings)
            .map(|(criterion, row)| {
                json!({"criterion":criterion,"status":row.status,"actual":row.actual,"evidence":row.evidence})
            })
            .collect()
    }
    pub(super) fn can_approve(&self, structured: bool, count: usize) -> bool {
        !self.waiting
            && self.candidate["ready"] == true
            && self.candidate["structured"] == structured
            && count > 0
            && self.findings.len() == count
            && list(&self.candidate["criteria"]).len() == count
            && self
                .findings
                .iter()
                .all(|row| row.reason(structured).is_none())
    }
    pub(super) fn can_return(&self) -> bool {
        !self.waiting
            && self.candidate["ready"] == true
            && self.candidate["structured"] == true
            && self.findings.iter().any(|r| r.status != "pass")
            && self
                .findings
                .iter()
                .any(|r| !r.actual.trim().is_empty() || !r.evidence.trim().is_empty())
            && self
                .findings
                .iter()
                .all(|r| r.actual.len() <= 2048 && r.evidence.len() <= 2048)
    }
    pub fn reset(&mut self) {
        self.reset_for("");
    }
    pub(super) fn reset_for(&mut self, mission: &str) {
        // An extension can itself advance the lead's revision before the
        // worker returns. All file checks still expire with the old revision.
        self.extending = self
            .extending
            .take()
            .filter(|p| !mission.is_empty() && p.mission == mission);
        self.generation += 1;
        self.hold = false;
        self.structure = missions::Structure::Legacy;
        self.waits = None;
        self.review_all = false;
        self.archive = false;
        self.strict = false;
        self.proof = Value::Null;
        self.archive_result = None;
        // Keep the single running verification until its worker exits, even on a selection change.
        self.limit.clear();
        self.scope_input.clear();
        self.criteria.clear();
        self.candidate = Value::Null;
        self.findings.clear();
        self.pending.clear();
        self.deployments.clear();
        self.deployment = Value::Null;
        self.page = 0;
        self.deploy_page = 0;
        self.file_view = Value::Null;
        self.carry.clear();
        self.choices.clear();
        self.waiting = self.extending.is_some();
        self.comparison = Value::Null;
    }
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

// Only show controls for current work. The server rechecks the live assignment
// and the request token when the operator makes a decision.
fn show_tool_decision(m: &Value, w: &Work) -> bool {
    if w.mission.is_empty() {
        return true;
    }
    if m["id"] != w.mission {
        return false;
    }
    if m["structure"] == "team" {
        if w.duty == "review" {
            return m["phase"] == "reviewing"
                && m["reviewer"]["id"] == w.id
                && m["lead"]["id"] == w.parent;
        }
        let stage = field(&m["team"], "stage");
        return m["phase"] == "working"
            && w.status == "running"
            && list(&m["team"]["members"]).iter().any(|p| {
                if p["work"] != w.id
                    || p["role"] == "retired"
                    || p["rev"] != w.rev
                    || p["status"] != "running"
                {
                    return false;
                }
                // A keeps the writable integration Work. Each other member uses
                // a read-only builder Work even while auditing or changing roles.
                match w.duty.as_str() {
                    "lead" => {
                        p["seat"] == "A"
                            && m["lead"]["id"] == w.id
                            && (matches!(stage, "working" | "audit" | "correcting")
                                || (stage == "handoff" && m["team"]["mustAccept"] == true))
                    }
                    "builder" if p["seat"] != "A" && m["lead"]["id"] == w.parent => match stage {
                        "audit" => p["role"] == "auditor",
                        "internal" => {
                            p["role"] == "inspector"
                                && m["team"]["obligation"]["work"] == w.id
                                && m["team"]["obligation"]["stage"] == "internal"
                        }
                        "handoff" => true,
                        "working" => matches!(
                            field(p, "role"),
                            "builder" | "inspector" | "controller" | "lead"
                        ),
                        _ => false,
                    },
                    _ => false,
                }
            });
    }
    let stage = field(&m["supervision"], "stage");
    match (w.duty.as_str(), field(m, "phase")) {
        ("controller", "working") => {
            // A retains control while D checks the handoff. D's tool requests
            // belong to the current controller Work in the roster.
            let assigned = if m["adaptive"]["joining"] == "controller" {
                list(&m["participants"]).iter().any(|p| {
                    p["role"] == "controller"
                        && p["current"] == true
                        && p["valid"] == true
                        && p["work"] == w.id
                })
            } else {
                m["controller"]["id"] == w.id
            };
            assigned && matches!(stage, "planning" | "dispatching" | "responding")
        }
        ("inspector", "working") => {
            m["inspector"]["id"] == w.id && matches!(stage, "checking" | "inspecting")
        }
        ("builder", "working") => {
            stage == "contributing"
                && m["builder"]["id"] == w.id
                && list(&m["participants"]).iter().any(|p| {
                    p["role"] == "builder"
                        && p["current"] == true
                        && p["valid"] == true
                        && p["work"] == w.id
                })
        }
        ("lead", "working") => {
            m["lead"]["id"] == w.id
                && m["supervision"]["repairPending"] != true
                && (!m["supervision"].is_object()
                    || matches!(
                        stage,
                        "working" | "checking" | "responding" | "contributing"
                    ))
        }
        ("consult", "working") => m["consult"]["id"] == w.id,
        ("review", "reviewing") => m["reviewer"]["id"] == w.id,
        _ => false,
    }
}

#[cfg(test)]
mod clearance_tests {
    use super::*;

    #[test]
    fn team_controls_track_the_running_work_across_audit_and_handoff() {
        let mut m = json!({
            "id":"job","phase":"working","structure":"team","lead":{"id":"a"},
            "team":{"stage":"audit","members":[
                {"seat":"A","work":"a","role":"lead","rev":2,"status":"running"},
                {"seat":"D","work":"d","role":"auditor","rev":1,"status":"running"}
            ]}
        });
        let mut d = Work {
            mission: "job".into(),
            id: "d".into(),
            parent: "a".into(),
            duty: "builder".into(),
            status: "running".into(),
            rev: 1,
            ..Work::default()
        };
        let a = Work {
            id: "a".into(),
            parent: String::new(),
            duty: "lead".into(),
            rev: 2,
            ..d.clone()
        };
        assert!(show_tool_decision(&m, &d));
        assert!(show_tool_decision(&m, &a));
        for stage in ["blocked", "correction", "decision", "internal", "escalated"] {
            m["team"]["stage"] = json!(stage);
            assert!(!show_tool_decision(&m, &d));
        }
        m["team"]["stage"] = json!("handoff");
        assert!(show_tool_decision(&m, &d));
        assert!(!show_tool_decision(&m, &a));
        m["team"]["mustAccept"] = json!(true);
        assert!(show_tool_decision(&m, &a));
        m["team"]["members"][1]["rev"] = json!(2);
        assert!(!show_tool_decision(&m, &d));
        d.rev = 2;
        m["team"]["stage"] = json!("internal");
        m["team"]["members"][1]["role"] = json!("inspector");
        m["team"]["obligation"] = json!({"stage":"internal","work":"d"});
        assert!(show_tool_decision(&m, &d));
        assert!(!show_tool_decision(&m, &a));
        m["team"]["obligation"]["work"] = json!("e");
        assert!(!show_tool_decision(&m, &d));
        m["team"]["obligation"]["work"] = json!("d");
        m["team"]["members"][1]["role"] = json!("controller");
        assert!(!show_tool_decision(&m, &d));
        m["team"]["stage"] = json!("working");
        assert!(show_tool_decision(&m, &d));
        m["phase"] = json!("paused");
        assert!(!show_tool_decision(&m, &d));
        m["phase"] = json!("working");
        m["team"]["members"][1]["role"] = json!("retired");
        assert!(!show_tool_decision(&m, &d));
    }

    #[test]
    fn tool_controls_follow_the_current_assignment_and_stage() {
        let mut m = json!({
            "id":"m","phase":"working","supervision":{"stage":"planning"},
            "lead":{"id":"builder"},"controller":{"id":"c"},"inspector":{"id":"i"}
        });
        let assigned = |duty: &str, id: &str| Work {
            mission: "m".into(),
            duty: duty.into(),
            id: id.into(),
            ..Work::default()
        };
        let controller = assigned("controller", "c");
        let inspector = assigned("inspector", "i");
        let lead = assigned("lead", "builder");
        assert!(show_tool_decision(&m, &controller));
        assert!(!show_tool_decision(&m, &lead));
        assert!(!show_tool_decision(&m, &inspector));
        m["supervision"]["stage"] = json!("checking");
        assert!(show_tool_decision(&m, &inspector));
        assert!(show_tool_decision(&m, &lead));
        assert!(!show_tool_decision(&m, &assigned("inspector", "previous")));
        m["supervision"]["stage"] = json!("responding");
        assert!(show_tool_decision(&m, &controller));
        assert!(show_tool_decision(&m, &lead));
        m["phase"] = json!("paused");
        assert!(!show_tool_decision(&m, &controller));
        assert!(!show_tool_decision(&m, &lead));
        assert!(show_tool_decision(&m, &Work::default()));
        let legacy = json!({"id":"m", "phase":"working", "lead":{"id":"builder"}});
        assert!(show_tool_decision(&legacy, &lead));
    }

    #[test]
    fn controller_tools_follow_the_incoming_dialogue_before_handoff() {
        let mut m = json!({
            "id":"m","phase":"working","supervision":{"stage":"responding"},
            "lead":{"id":"a"},"controller":{"id":"a"},
            "adaptive":{"controller":"A","joining":"controller"},
            "participants":[
                {"role":"controller","work":"d","current":true,"valid":true},
                {"role":"controller","work":"old","current":false,"valid":true},
                {"role":"controller","work":"invalid","current":true,"valid":false},
                {"role":"lead","work":"a","current":true,"valid":true}
            ]
        });
        let controller = |id: &str| Work {
            mission: "m".into(),
            duty: "controller".into(),
            id: id.into(),
            ..Work::default()
        };
        let incoming = controller("d");
        assert!(show_tool_decision(&m, &incoming));
        for id in ["old", "invalid", "a", "unassigned"] {
            assert!(!show_tool_decision(&m, &controller(id)));
        }
        for phase in ["paused", "cancelled", "blocked"] {
            m["phase"] = json!(phase);
            assert!(!show_tool_decision(&m, &incoming));
        }
        m["phase"] = json!("working");
        m["supervision"]["stage"] = json!("checking");
        assert!(!show_tool_decision(&m, &incoming));
        m["supervision"]["stage"] = json!("responding");
        m["adaptive"]["joining"] = json!("inspector");
        assert!(!show_tool_decision(&m, &incoming));
        m["adaptive"]["joining"] = Value::Null;
        assert!(!show_tool_decision(&m, &incoming));
        m["controller"]["id"] = json!("d");
        assert!(show_tool_decision(&m, &incoming));
    }

    #[test]
    fn builder_controls_do_not_transfer_internal_control() {
        let mut m = json!({
            "id":"m","phase":"working","supervision":{"stage":"contributing"},
            "lead":{"id":"a"},"controller":{"id":"a"},"builder":{"id":"d"},
            "adaptive":{"controller":"A","joining":"builder"},
            "participants":[{"role":"builder","work":"d","current":true,"valid":true}]
        });
        let w = Work {
            mission: "m".into(),
            duty: "builder".into(),
            id: "d".into(),
            ..Work::default()
        };
        assert!(show_tool_decision(&m, &w));
        assert!(!show_tool_decision(
            &m,
            &Work {
                duty: "controller".into(),
                ..w.clone()
            }
        ));
        m["adaptive"]["joining"] = Value::Null;
        assert!(show_tool_decision(&m, &w));
        m["participants"][0]["current"] = json!(false);
        assert!(!show_tool_decision(&m, &w));
        m["participants"][0]["current"] = json!(true);
        m["phase"] = json!("paused");
        assert!(!show_tool_decision(&m, &w));
        m["phase"] = json!("working");
        m["supervision"]["stage"] = json!("responding");
        assert!(!show_tool_decision(&m, &w));
    }

    #[test]
    fn corrupt_work_does_not_appear_dispatchable() {
        let label = reason(&json!({"blocked":"invalid_work"}));
        assert!(label.contains("工作记录损坏"));
        assert_ne!(label, reason(&json!({"blocked":""})));
        assert_ne!(label, reason(&json!({"blocked":"stale"})));
    }

    #[test]
    fn damaged_release_has_a_distinct_queue_label() {
        let invalid = reason(&json!({"blocked":"invalid_release"}));
        for other in ["", "waiting", "blocked", "stale"] {
            assert_ne!(invalid, reason(&json!({"blocked":other})));
        }
    }

    #[test]
    fn invalid_mission_is_distinct_from_an_intentional_hold() {
        let label = reason(&json!({"blocked":"invalid_mission"}));
        assert!(label.contains("委托记录缺失或损坏"));
        for other in ["", "mission", "held", "waiting", "invalid_release"] {
            assert_ne!(label, reason(&json!({"blocked":other})));
        }
    }

    #[test]
    fn switching_work_keeps_unsubmitted_limits_without_reusing_archive_consent() {
        let mut p = Panel {
            hold: true,
            review_all: true,
            archive: true,
            limit: "6".into(),
            scope_input: "src/".into(),
            criteria: "核查入口".into(),
            ..Panel::default()
        };
        let options = p.form_options().unwrap();
        p.reset();
        assert!(!p.has_limits());
        p.restore_form(options);
        assert!(p.hold && p.review_all && !p.archive);
        assert_eq!(p.limit, "6");
        assert_eq!(p.scope_input, "src/");
        assert_eq!(p.criteria, "核查入口");
    }
    #[test]
    fn no_approval_control_for_unsatisfied_conditions() {
        let mut panel = Panel {
            candidate: json!({"ready":true,"structured":true,"criteria":["启动","打开"]}),
            findings: vec![Finding::default(); 2],
            ..Panel::default()
        };
        for f in &mut panel.findings {
            f.actual = "可复现".into();
            f.evidence = "实测记录".into();
        }
        panel.findings[0].status = "pass";
        for state in ["untested", "blocked", "fail"] {
            panel.findings[1].status = state;
            assert!(!panel.can_approve(true, 2));
            assert!(panel.can_return());
        }
        panel.findings[1].status = "pass";
        assert!(panel.can_approve(true, 2));
        assert!(!panel.can_return());
        assert_eq!(panel.checks()[1]["criterion"], "打开");
        assert!(!panel.can_approve(false, 2));
        assert!(!panel.can_approve(true, 1));
        panel.findings[1].evidence.clear();
        assert!(!panel.can_approve(true, 2));
        panel.candidate["structured"] = json!(false);
        assert!(panel.can_approve(false, 2));
        panel.candidate["ready"] = json!(false);
        assert!(!panel.can_approve(false, 2));
    }
}
fn reason(e: &Value) -> &'static str {
    match field(e, "blocked") {
        "mission" => "委托尚未允许派发",
        "invalid_mission" => "委托记录缺失或损坏",
        "invalid_work" => "前置工作记录损坏",
        "held" => "单项暂缓",
        "exclusive" => "等待独占组",
        "blocked" => "前置未完成",
        "invalid_release" => "前置成果或验收凭据失效",
        "waiting" => "等待前置",
        "stale" => "前置已换轮",
        "paused" => "全局暂停",
        "" => "可派发",
        _ => "暂不可派发，请核对",
    }
}
impl App {
    pub(super) fn check_files(&mut self, seq: Option<i64>) -> Task<Msg> {
        let Some(w) = &self.cur else {
            return Task::none();
        };
        if self.ops.waiting {
            return Task::none();
        }
        let basis = if self.ops.choices.is_empty() {
            Value::Null
        } else {
            self.ops.comparison["original"].clone()
        };
        if seq.is_none() {
            self.ops.comparison = Value::Null;
            self.ops.file_view = Value::Null;
        }
        let q = json!({"cmd":if seq.is_some(){"verify"}else{"compare"},"id":w.id,"rev":w.rev,"seq":seq,"original":basis,"resolutions":self.ops.choices});
        self.background_files(q)
    }
    pub(super) fn begin_files(&mut self, q: &Value) -> Option<u64> {
        if self.ops.waiting {
            return None;
        }
        self.ops.generation += 1;
        let g = self.ops.generation;
        self.ops.deployment = Value::Null;
        self.ops.waiting = true;
        self.notice = if q["cmd"] == "release_check" {
            "正在重新核验输入、源记录和命令归档"
        } else if q["cmd"] == "mission"
            && matches!(
                field(q, "action"),
                "extend" | "advise" | "answer" | "queue-answer" | "rework"
            )
        {
            self.ops.extending = Some(missions::PendingExtension {
                generation: g,
                mission: field(q, "id").to_owned(),
                op: field(q, "op").to_owned(),
                action: field(q, "action").to_owned(),
                draft: (q["action"] != "extend").then(|| self.submitted_draft(field(q, "text"))),
            });
            match field(q, "action") {
                "queue-answer" => "正在记录提前答复，检查完成前不会接续施工",
                "answer" => "正在核验施工副本和附件，通过后答复并继续",
                "rework" => "正在核验退修依据和施工副本，通过后退修一次",
                "advise" => "正在核验原候选、施工副本和附件，通过后答复并返工一次",
                _ => "正在核验原候选、施工副本和附件，通过后追加并接续原工作",
            }
        } else if q["cmd"] == "deploy" {
            "正在核对并更改原项目，不要同时编辑文件"
        } else {
            "正在后台读取文件并核算摘要"
        }
        .into();
        Some(g)
    }
    pub(super) fn background_files(&mut self, q: Value) -> Task<Msg> {
        let Some(g) = self.begin_files(&q) else {
            return Task::none();
        };
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = call(&q).unwrap_or_else(|e| json!({"error":e.to_string()}));
            let _ = tx.send(result);
        });
        Task::perform(
            async move { rx.await.unwrap_or_else(|_| json!({"error":"核对未完成"})) },
            move |result| Msg::Checked(g, Box::new(result)),
        )
    }
    pub(super) fn comparison(&self) -> El<'_> {
        let mut panel = column![
            label("原项目与施工副本", 16, INK),
            label(
                "逐文件对照初始版本。合并成果另存，不写回任一来源。",
                13,
                MUTED
            )
        ]
        .spacing(7);
        if self.ops.waiting {
            return panel.push(label("正在核对文件…", 14, TEAL)).into();
        }
        panel = panel.push(secondary("重新核对两边文件", Msg::Compare));
        let report = &self.ops.comparison;
        if let Some(unresolved) = report["conflicts"].as_u64() {
            let total =
                unresolved as usize + report["resolutions"].as_object().map_or(0, |m| m.len());
            let n = total.saturating_sub(self.ops.choices.len());
            panel = panel.push(label(
                format!(
                    "{} 项有变化    {} 项待选择",
                    list(&report["changes"]).len(),
                    n
                ),
                14,
                if n > 0 { RED } else { TEAL },
            ));
            if let Some(n) = report["excludedChanges"].as_u64().filter(|n| *n > 0) {
                panel = panel.push(label(
                    format!("{n} 项副本变更超出范围，合并时一律保留对应的原项目状态"),
                    14,
                    RED,
                ));
            }
            let changes = list(&report["changes"]);
            let page = self.ops.page.min(changes.len().saturating_sub(1) / 40);
            if changes.len() > 40 {
                let mut bar = row![label(
                    format!("第 {} / {} 页", page + 1, changes.len().div_ceil(40)),
                    13,
                    INK
                )]
                .spacing(6)
                .align_y(Center);
                if page > 0 {
                    bar = bar.push(secondary("上一页", Msg::ChangePage(page - 1)));
                }
                if (page + 1) * 40 < changes.len() {
                    bar = bar.push(secondary("下一页", Msg::ChangePage(page + 1)));
                }
                panel = panel.push(bar);
            }
            let change = &changes[(page * 40)..(changes.len().min((page + 1) * 40))];
            let view = &self.ops.file_view;
            if view["path"].is_string() {
                panel = panel.push(label(
                    format!(
                        "{}    摘录从第 {} 行开始",
                        field(view, "path"),
                        view["from"]
                    ),
                    14,
                    TEAL,
                ));
                for (key, title) in [("original", "原项目"), ("copy", "施工副本")] {
                    let part = &view[key];
                    let value = match field(part, "state") {
                        "absent" => "无此文件",
                        "text" if field(part, "excerpt").is_empty() => "空文件",
                        "text" => field(part, "excerpt"),
                        _ => "二进制、非 UTF-8 或超过 2 MiB，未展示",
                    };
                    panel = panel
                        .push(label(title, 13, MUTED))
                        .push(label(value, 13, INK).wrapping(iced::widget::text::Wrapping::Glyph));
                }
                panel = panel.push(label(
                    "仅显示首处差异附近的摘录，按整份文件选择。换行符等差异请核对原件。",
                    12,
                    MUTED,
                ));
            }
            for (i, item) in change
                .iter()
                .enumerate()
                .filter(|(_, e)| e["conflict"] == true)
            {
                let path = field(item, "path");
                let selected = self
                    .ops
                    .choices
                    .get(path)
                    .map(String::as_str)
                    .unwrap_or_default();
                let source = if item["original"].is_null() {
                    "原项目删除"
                } else {
                    "用原项目"
                };
                let copy = if item["copy"].is_null() {
                    "副本删除"
                } else {
                    "用副本"
                };
                panel = panel.push(
                    row![
                        label(path, 13, INK)
                            .width(Fill)
                            .wrapping(iced::widget::text::Wrapping::Glyph),
                        secondary("对照", Msg::PreviewFile(page * 40 + i)),
                        btn(
                            source,
                            Msg::ResolveFile(path.into(), "original"),
                            if selected == "original" { TEAL } else { BG },
                            if selected == "original" { PAPER } else { INK }
                        ),
                        btn(
                            copy,
                            Msg::ResolveFile(path.into(), "copy"),
                            if selected == "copy" { TEAL } else { BG },
                            if selected == "copy" { PAPER } else { INK }
                        )
                    ]
                    .spacing(6)
                    .align_y(Center),
                );
            }
            for (i, item) in change
                .iter()
                .enumerate()
                .filter(|(_, e)| e["conflict"] != true)
            {
                let label_side = match field(item, "side") {
                    _ if item["excluded"] == true => "超出范围，排除",
                    "original" => "保留原项目",
                    "copy" => "采用施工副本",
                    _ => "两边一致",
                };
                let mut line = row![
                    label(format!("{label_side}    {}", field(item, "path")), 13, INK)
                        .width(Fill)
                        .wrapping(iced::widget::text::Wrapping::Glyph)
                ]
                .align_y(Center);
                if item["side"] != "same" {
                    line = line.push(secondary("对照", Msg::PreviewFile(page * 40 + i)));
                }
                panel = panel.push(line);
            }
            if n == 0 && report["token"].is_null() {
                panel = panel.push(action("集中核对全部选择", Msg::RecheckChoices));
            } else if n == 0 {
                panel = panel.push(action("复核并另存合并成果", Msg::Combine));
            }
        }
        panel.into()
    }
    pub(super) fn operations(&self, w: &Work) -> El<'_> {
        let board = &self.ops.board;
        let queue = list(&board["queue"]);
        let active = list(&board["active"]);
        let reviews = list(&board["inbox"]);
        let mut out = column![
            row![
                label("本机调度", 17, INK),
                space().width(Fill),
                label(
                    format!(
                        "{} 执行中    {} 排队    {} 待复审",
                        active.len(),
                        queue.len(),
                        reviews.len()
                    ),
                    14,
                    TEAL
                )
            ]
            .align_y(Center)
        ]
        .spacing(10);
        if let Some(error) = board["readError"].as_str() {
            out = out.push(label(
                format!("调度信息读取失败，请重新读取。{error}"),
                14,
                RED,
            ));
        }
        let damaged = list(&board["invalidWorks"]);
        if !damaged.is_empty() {
            out = out.push(label(
                format!(
                    "另有 {} 项排队或执行记录损坏，请核对左侧工作编号。",
                    damaged.len()
                ),
                14,
                RED,
            ));
        }
        let health = &board["health"];
        if health["fresh"] == true && health["low"] == true {
            out = out.push(label(
                format!(
                    "磁盘可用 {} MiB，低于预警值 {} MiB。请检查空间后再派发。",
                    health["free"].as_u64().unwrap_or(0) >> 20,
                    health["warningThreshold"].as_u64().unwrap_or(0) >> 20
                ),
                14,
                RED,
            ));
        }
        if !w.mission.is_empty() {
            out = out.push(self.mission_panel(w));
        }
        if let Some(policy) = &w.release_rules {
            out = out.push(label("交付验收", 17, INK));
            if policy.structured {
                out = out.push(label(
                    "逐项验收 · 所有条件均须通过，并注明实测结果与依据。",
                    13,
                    BLUE,
                ));
            } else {
                out = out.push(label("旧版验收 · 本工作沿用原约定的文字结论。", 13, MUTED));
            }
            if policy.require_evidence {
                out = out.push(label("已约定完整证据。封存前须先核验并绑定。", 13, BLUE));
            }
            if w.status == "review" && (w.mission.is_empty() || self.mission["phase"] == "ready") {
                let p = &self.ops.candidate;
                out = out.push(
                    label(
                        format!(
                            "候选 #{}    {}",
                            w.candidate_seq,
                            candidate_path(&w.published)
                        ),
                        13,
                        MUTED,
                    )
                    .wrapping(iced::widget::text::Wrapping::Glyph),
                );
                if !self.ops.waiting {
                    out = out.push(secondary(
                        "重新核验候选文件与复审依据",
                        Msg::ReviewCandidate,
                    ));
                }
                if let Some(basis) = p["reviewBasis"].as_str() {
                    out = out.push(
                        label(format!("成果摘要    {}", field(p, "digest")), 13, TEAL)
                            .wrapping(iced::widget::text::Wrapping::Glyph),
                    );
                    for f in list(&p["checks"]) {
                        let ok = f["pass"] == true;
                        out = out.push(label(
                            format!(
                                "{}    {}    {}",
                                if ok { "通过" } else { "不满足" },
                                if f["present"] == true {
                                    "应存在"
                                } else {
                                    "应缺失"
                                },
                                field(f, "path")
                            ),
                            13,
                            if ok { TEAL } else { RED },
                        ));
                    }
                    if p["ready"] == true {
                        out = out.push(label(
                            "请在上面的候选目录验证实际效果。下列结论会保存在本机验收记录里。",
                            13,
                            MUTED,
                        ));
                        for (i, (item, value)) in
                            policy.criteria.iter().zip(&self.ops.findings).enumerate()
                        {
                            out = out.push(label(format!("{}. {item}", i + 1), 14, INK));
                            if policy.structured {
                                let mut choices = row![].spacing(6);
                                for (key, title) in VERDICTS {
                                    let msg = Msg::FindingStatus(i, key);
                                    let selected = if key == "pass" { TEAL } else { RED };
                                    choices = choices.push(if value.status == key {
                                        btn(title, msg, selected, PAPER)
                                    } else {
                                        secondary(title, msg)
                                    });
                                }
                                out = out.push(choices);
                            }
                            out = out.push(
                                text_input(
                                    if policy.structured {
                                        "实测结果或受阻原因"
                                    } else {
                                        "记录核对方法与结论"
                                    },
                                    &value.actual,
                                )
                                .on_input(move |s| Msg::Finding(i, s))
                                .padding(8),
                            );
                            if policy.structured {
                                out = out.push(
                                    text_input("验收依据，如测试记录或报告路径", &value.evidence)
                                        .on_input(move |s| Msg::FindingEvidence(i, s))
                                        .padding(8),
                                );
                                if let Some(reason) = value.reason(true) {
                                    out = out.push(label(
                                        format!("第 {} 项{reason}", i + 1),
                                        13,
                                        RED,
                                    ));
                                }
                            }
                        }
                        if self
                            .ops
                            .can_approve(policy.structured, policy.criteria.len())
                        {
                            out = out.push(action(
                                "确认全部通过，允许交付",
                                Msg::ApproveCandidate(basis.into()),
                            ));
                        } else if self.ops.can_return() && w.mission.is_empty() {
                            out = out.push(secondary(
                                "保存为复审文档，暂不放行",
                                Msg::SaveFindings(basis.into()),
                            ));
                        }
                    } else {
                        out = out.push(label(
                            format!(
                                "仍有 {} 份意见待处理。请核对复审和文件条件后重新验收。",
                                p["openReviews"]
                            ),
                            14,
                            RED,
                        ));
                    }
                } else {
                    for item in &policy.criteria {
                        out = out.push(label(item, 14, INK));
                    }
                }
            } else if w.status == "released" {
                out = out.push(label(
                    format!("已通过验收    许可 #{}", w.approval_seq),
                    14,
                    TEAL,
                ));
                if w.mission.is_empty() {
                    out = out.push(secondary(
                        "撤销验收许可，保留已写入内容",
                        Msg::Withdraw(w.approval_seq),
                    ));
                }
                if policy.structured {
                    if !self.ops.waiting {
                        out = out.push(secondary("复核已签认的结果与依据", Msg::ReviewCandidate));
                    }
                    for (criterion, check) in policy
                        .criteria
                        .iter()
                        .zip(list(&self.ops.candidate["approvedChecks"]))
                    {
                        out = out
                            .push(label(format!("已通过 · {criterion}"), 14, TEAL))
                            .push(label(format!("实测  {}", field(check, "actual")), 13, INK))
                            .push(label(
                                format!("依据  {}", field(check, "evidence")),
                                13,
                                MUTED,
                            ));
                    }
                }
            } else {
                for item in &policy.criteria {
                    out = out.push(label(item, 14, INK));
                }
            }
        }
        let stats = &health["timing"];
        if health["fresh"] == true && stats["commit"]["count"].as_u64().unwrap_or(0) > 0 {
            out = out.push(label(
                format!(
                    "主机累计 P99 毫秒    收取 {}    成批等待 {}    写锁 {}    写入 {}    提交 {}",
                    stats["ingress"]["p99"],
                    stats["queue"]["p99"],
                    stats["lock"]["p99"],
                    stats["insert"]["p99"],
                    stats["commit"]["p99"]
                ),
                13,
                MUTED,
            ));
            if ["ingress", "queue", "lock", "insert", "commit"]
                .iter()
                .any(|k| stats[*k]["over1s"].as_u64().unwrap_or(0) > 0)
            {
                out = out.push(label(
                    "本次主机曾有阶段耗时超过 1 秒，当前进度可能滞后。",
                    13,
                    RED,
                ));
            }
        }
        for pending in &self.ops.pending {
            let request = |choice: &str| {
                Msg::Permit(Box::new(
                    json!({"id":pending["id"],"rev":pending["rev"],"turn":pending["turn"],"instance":pending["instance"],"span":pending["span"],"sha256":pending["sha256"],"reviewToken":w.review_token(),"choice":choice}),
                ))
            };
            let remain =
                (pending["expires"].as_i64().unwrap_or(0) - next_forge::now()).max(0) / 1000;
            let mut review = column![
                label(
                    format!(
                        "待决定     #{}    {}    {} 秒内有效",
                        pending["span"],
                        field(pending, "tool"),
                        remain
                    ),
                    16,
                    RED
                ),
                label(
                    "这是当前工作提交的工具参数。允许仅针对本次调度，仍受原权限限制。",
                    13,
                    MUTED
                ),
                label(field(pending, "preview"), 14, INK)
                    .wrapping(iced::widget::text::Wrapping::Glyph),
                label(field(pending, "sha256"), 12, MUTED)
                    .wrapping(iced::widget::text::Wrapping::Glyph)
            ]
            .spacing(8);
            if !show_tool_decision(&self.mission, w) {
                review = review.push(label(
                    "委托未处于本工作可授权的阶段，当前不能放行。",
                    13,
                    RED,
                ));
            } else if remain > 0 {
                review = review.push(
                    row![
                        btn("拒绝", request("deny"), RED, PAPER),
                        action("仅允许这一次", request("allow"))
                    ]
                    .spacing(10),
                );
            }
            out = out.push(
                container(review)
                    .padding(14)
                    .width(Fill)
                    .style(|_| panel(BG)),
            );
        }
        for req in list(&board["pending"]).iter().filter(|e| e["id"] != w.id) {
            out = out.push(
                btn(
                    format!(
                        "待决定    {}    #{}    {}",
                        short(field(req, "id"), 9),
                        req["span"],
                        field(req, "tool")
                    ),
                    Msg::InspectTool(field(req, "id").into()),
                    BG,
                    RED,
                )
                .width(Fill),
            );
        }
        if let Some(scope) = &w.change_scope {
            out = out.push(label(
                format!(
                    "可改范围    目录 {}    文件 {}",
                    scope.trees.join("、"),
                    scope.files.join("、")
                ),
                14,
                INK,
            ));
            let count = self
                .changes
                .iter()
                .filter(|item| item["inScope"] == false)
                .count();
            if count > 0 {
                out = out.push(label(
                    format!("累计 {count} 项超出可改范围，已阻止直接封存。请在文件页核对并合并。"),
                    14,
                    RED,
                ));
            }
        }
        if w.schedule.archive_mib > 0 {
            out = out.push(label(
                format!(
                    "本轮保留原始命令输出，合计上限 {} MiB",
                    w.schedule.archive_mib
                ),
                14,
                INK,
            ));
        }
        if w.guard.generation_limit > 0 || w.guard.max_tools > 0 || w.guard.review_all {
            let used = self
                .events
                .iter()
                .filter(|e| {
                    e["rev"] == w.rev
                        && e["kind"] == "core.generation_slot"
                        && e["data"]["allowed"] == true
                })
                .count();
            let mode = if w.guard.review_all {
                "工具逐次确认"
            } else {
                "按工具规则执行"
            };
            let budget = if w.guard.generation_limit > 0 {
                format!("已准入生成 {used} / {}", w.guard.generation_limit)
            } else {
                "未设生成次数上限".into()
            };
            out = out.push(label(format!("{mode}    {budget}"), 14, INK));
        }
        if w.mission.is_empty() && w.status == "queued" {
            let policy = &w.schedule;
            out = out.push(
                row![
                    action(
                        if policy.held {
                            "解除暂缓"
                        } else {
                            "暂缓本项"
                        },
                        Msg::Schedule(!policy.held, policy.priority)
                    ),
                    secondary("优先", Msg::Schedule(policy.held, 2)),
                    secondary("正常", Msg::Schedule(policy.held, 0)),
                    secondary("稍后", Msg::Schedule(policy.held, -2))
                ]
                .spacing(6),
            );
            out = out.push(self.wait_editor(Some(w)));
        }
        if !w.approved_inputs.is_empty() {
            out = out.push(label(format!("R{} 开工时采用的批准", w.rev), 16, INK));
            for input in &w.approved_inputs {
                out = out
                    .push(label(
                        format!("{}    R{}    批准 #{}", input.id, input.rev, input.approval),
                        14,
                        TEAL,
                    ))
                    .push(label(format!("封存摘要    {}", input.digest), 13, MUTED));
            }
            out = out.push(secondary(
                "复制批准记录",
                Msg::Copy(json!(w.approved_inputs).to_string()),
            ));
        }
        for e in active.iter().chain(queue) {
            let name = short(field(e, "title"), 21);
            let state = if e["blocked"].is_string() {
                reason(e)
            } else {
                status(field(e, "status"))
            };
            let group = field(&e["schedule"], "group");
            let extra = if group.is_empty() {
                String::new()
            } else {
                format!("    组 {}", short(group, 16))
            };
            out = out.push(
                btn(
                    format!(
                        "{state}    R{}    {name}    优先级 {}{extra}",
                        e["rev"], e["schedule"]["priority"]
                    ),
                    Msg::Select(field(e, "id").into()),
                    BG,
                    INK,
                )
                .width(Fill),
            );
            let inputs = list(&e["inputs"]);
            if !inputs.is_empty() {
                let ready = inputs.iter().filter(|v| v["ready"] == true).count();
                out = out.push(label(
                    format!("前置就绪  {ready} / {}", inputs.len()),
                    13,
                    MUTED,
                ));
            }
        }
        for e in reviews {
            let title = self
                .list
                .iter()
                .find(|v| v["id"] == e["id"])
                .map_or("", |v| field(v, "title"));
            out = out.push(
                btn(
                    format!(
                        "复审    {}    R{}    {}",
                        short(title, 18),
                        e["rev"],
                        short(field(e, "source"), 15)
                    ),
                    Msg::Review(field(e, "id").into()),
                    BG,
                    BLUE,
                )
                .width(Fill),
            );
        }
        out = out.push(label(
            format!("本项 R{}    本地请求中的输入", w.rev),
            16,
            INK,
        ));
        let usage = &self.activity["usage"];
        if usage["samples"].as_u64().is_some_and(|n| n > 0) {
            out = out.push(label(
                format!(
                    "本轮 Token    输入 {}    其中缓存 {}    输出 {}    {}",
                    usage["input"],
                    usage["cached"],
                    usage["output"],
                    if usage["aligned"] == true {
                        "样本数相符"
                    } else {
                        "部分可核"
                    }
                ),
                13,
                MUTED,
            ));
        }
        if usage["limited"] == true {
            out = out.push(label("本轮已达到生成次数上限", 14, RED));
        }
        let inputs = list(&self.activity["inputs"]);
        if inputs.is_empty() {
            out = out.push(label("还没有可核对的输入。", 13, MUTED));
        }
        for e in inputs {
            let tag = match field(e, "kind") {
                "task" => "本轮任务",
                "profile" => "开发者指令",
                _ => "在途补充",
            };
            let hits = list(&e["matches"]);
            let state = if hits.is_empty() {
                "未见同角色全文匹配".into()
            } else {
                format!("首次见于请求 #{}    共 {} 次", hits[0], hits.len())
            };
            out = out.push(
                row![
                    label(tag, 14, INK).width(104),
                    label(state, 14, if hits.is_empty() { MUTED } else { TEAL }),
                    space().width(Fill),
                    label(short(field(e, "sha256"), 14), 13, MUTED)
                ]
                .align_y(Center),
            );
        }
        out = out
            .push(label(
                "按内容摘要和角色核对，前序引用不计为重复发送。",
                13,
                MUTED,
            ))
            .push(secondary("逐次查看请求与响应", Msg::CallFilter(3)));
        if w.mission.is_empty() && w.status == "done" && w.writable() && !w.digest.is_empty() {
            out=out.push(label("本次交付的证据核验",16,INK))
              .push(label("核验通过后绑定当前选择下的封存与合并。切换工作或轮次后需重新选择。需核查的工具仍须人工判断。",13,MUTED));
            if !self.ops.waiting {
                out = out.push(secondary("核验并绑定本次交付", Msg::CheckRelease));
                if self.ops.strict {
                    out = out.push(secondary("取消本次证据绑定", Msg::ClearProof));
                }
            }
            if self.ops.strict {
                let p = &self.ops.proof;
                if p["token"].is_string() {
                    out = out.push(label(
                        format!(
                            "已绑定    {} 次请求    {} 条流    {} 字节    {} 项调用需核查",
                            p["requestCount"], p["streams"], p["sourceBytes"], p["reviewCalls"]
                        ),
                        14,
                        TEAL,
                    ));
                } else {
                    out = out.push(label("尚未通过核验，本次封存与合并已暂停。", 14, RED));
                }
            }
        }
        if w.status == "released" && !w.evidence_token.is_empty() {
            out = out.push(label("此交付已绑定证据，写回前将再次核验。", 14, TEAL));
        }
        out = out.push(label("交付记录", 16, INK));
        let mut count = 0;
        for e in self
            .events
            .iter()
            .rev()
            .filter(|e| e["kind"] == "release.ready" || e["kind"] == "release.combined")
        {
            if let Some(n) = e["seq"].as_i64() {
                count += 1;
                let name = if e["kind"] == "release.combined" {
                    "合并成果"
                } else {
                    "副本封存"
                };
                out = out.push(
                    row![
                        label(format!("R{}    {name}    #{}", e["rev"], n), 14, INK),
                        space().width(Fill),
                        secondary("核验文件", Msg::Verify(n))
                    ]
                    .align_y(Center),
                );
            }
        }
        if count == 0 {
            out = out.push(label("尚无已封存的交付。", 13, MUTED));
        }
        scrollable(out).height(Fill).spacing(8).into()
    }
}
impl App {
    pub(super) fn deployments(&self, w: &Work) -> El<'_> {
        let mut out = column![].spacing(8);
        if self.ops.waiting {
            return out.push(label("文件操作正在进行", 13, MUTED)).into();
        }
        let p = &self.ops.deployment;
        if let Some(token) = p["token"].as_str() {
            let forward = p["mode"] == "apply";
            out = out
                .push(label(
                    if forward {
                        "原项目写入预览"
                    } else {
                        "恢复到生效前的文件版本"
                    },
                    16,
                    RED,
                ))
                .push(label(&w.project, 14, INK).wrapping(iced::widget::text::Wrapping::Glyph))
                .push(label(
                    "这会更改原目录。仅处理清单内的普通文件，不保留时间戳和权限等元数据。",
                    13,
                    RED,
                ));
            let changes = list(&p["changes"]);
            let page = self
                .ops
                .deploy_page
                .min(changes.len().saturating_sub(1) / 40);
            if changes.len() > 40 {
                let mut bar = row![label(
                    format!(
                        "共 {} 项    第 {} / {} 页",
                        changes.len(),
                        page + 1,
                        changes.len().div_ceil(40)
                    ),
                    13,
                    INK
                )]
                .spacing(8)
                .align_y(Center);
                if page > 0 {
                    bar = bar.push(secondary("上一页", Msg::DeployPage(page - 1)));
                }
                if (page + 1) * 40 < changes.len() {
                    bar = bar.push(secondary("下一页", Msg::DeployPage(page + 1)));
                }
                out = out.push(bar);
            } else if changes.is_empty() {
                out = out.push(label("文件内容已恢复，确认后只核对并更新状态。", 14, INK));
            }
            for change in changes.iter().skip(page * 40).take(40) {
                let before = &change[if forward { "before" } else { "after" }];
                let after = &change[if forward { "after" } else { "before" }];
                let act = if after.is_null() {
                    "移除"
                } else if before.is_null() {
                    "新增"
                } else {
                    "替换"
                };
                out = out.push(label(
                    format!("{act}    {}", field(change, "path")),
                    14,
                    if after.is_null() { RED } else { INK },
                ));
            }
            return out
                .push(btn(
                    if forward {
                        "确认备份并写入上述原项目"
                    } else {
                        "确认恢复上述原项目"
                    },
                    Msg::DeployConfirm(token.into()),
                    RED,
                    PAPER,
                ))
                .push(btn("取消预览", Msg::DismissPreview, BG, INK))
                .into();
        }
        if w.status == "released"
            && !w.merge_token.is_empty()
            && let Some(e) = self.events.iter().rev().find(|e| {
                e["rev"] == w.rev
                    && e["kind"] == "release.combined"
                    && (w.release_rules.is_none() || e["seq"] == w.approval_seq)
            })
        {
            out = out.push(secondary(
                "预览写入原项目",
                Msg::DeployPreview("apply", e["seq"].as_i64().unwrap_or(0), String::new()),
            ));
        }
        for d in &self.ops.deployments {
            let state = field(d, "state");
            let name = match state {
                "applied" => "已生效",
                "restored" => "已恢复",
                "executing" => "进行中或待恢复",
                _ => "操作中断",
            };
            let mut line = row![
                label(
                    format!("R{}    {name}    交付 #{}", d["rev"], d["seq"]),
                    14,
                    INK
                ),
                space().width(Fill)
            ]
            .align_y(Center);
            if state != "restored" {
                let rollback = state == "applied";
                line = line.push(secondary(
                    if rollback {
                        "预览撤回"
                    } else {
                        "核查恢复"
                    },
                    Msg::DeployPreview(
                        if rollback { "rollback" } else { "recover" },
                        d["seq"].as_i64().unwrap_or(0),
                        field(d, "deployment").into(),
                    ),
                ));
            }
            out = out.push(line);
        }
        out.into()
    }
}

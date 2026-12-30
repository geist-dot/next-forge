mod evidence;
mod missions;
mod operations;
mod reader;
mod waits;
mod work_list;
use crate::render::{Camera, Scene, Track};
use iced::{
    widget::{
        button, column, container, row, scrollable, shader, space, text, text_editor, text_input,
    },
    *,
};
use next_forge::{call, clip, id, profiles, root, store::Work, text as field};
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};
const INK: Color = color!(0x172f45);
const MUTED: Color = color!(0x556e82);
const PAPER: Color = color!(0xffffff);
const BG: Color = color!(0xeef3f7);
const BLUE: Color = color!(0x2455ce);
const TEAL: Color = color!(0x007973);
const RED: Color = color!(0xb94039);
const LANES: [&str; 5] = ["调度", "输入", "模型", "工具", "成果"];
type El<'a> = Element<'a, Msg>;
// A selected reviewer can stay unchanged while its mission moves on. Keep
// the Work token for reviewToken and track the controller's decision too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftToken {
    work: String,
    decision: Option<String>,
}

impl DraftToken {
    fn new(w: &Work, m: &Value) -> Self {
        let decision = (!w.mission.is_empty()).then(|| {
            let help = &m["help"];
            next_forge::hash(
                json!([
                    w.mission,
                    m["id"],
                    m["owner"],
                    m["epoch"],
                    m["phase"],
                    m["lead"]["id"],
                    m["lead"]["rev"],
                    m["submission"]["version"],
                    help["id"],
                    help["kind"],
                    help["rev"],
                    help["seq"],
                    m["candidate"]["seq"],
                    m["questionStop"]["work"],
                    m["questionStop"]["rev"],
                    m["questionStop"]["seq"]
                ])
                .to_string(),
            )
        });
        Self {
            work: w.review_token(),
            decision,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Drop(std::path::PathBuf),
    Tick,
    ReloadWorks,
    New,
    Select(String),
    Mode(&'static str),
    Project(String),
    Model(String),
    Edit(text_editor::Action),
    RecheckDraft(DraftToken),
    Profile(text_editor::Action),
    RefreshProfiles,
    PickProfile(Option<profiles::Entry>),
    Run(&'static str),
    ConfirmExecution(DraftToken, &'static str),
    PickStructure(missions::Structure),
    MissionLab,
    MissionAction(String, u64, &'static str),
    PickExtension(Option<missions::Extension>),
    ConfirmExtension(missions::Extension),
    Pickup(String, u64, i64),
    Decide(String, &'static str),
    Carry(String),
    ToggleHold,
    ToggleReview,
    Limit(String),
    ToggleArchive,
    ScopeInput(String),
    Criteria(String),
    ReviewCandidate,
    Finding(usize, String),
    FindingStatus(usize, &'static str),
    FindingEvidence(usize, String),
    SaveFindings(String),
    ApproveCandidate(String),
    Withdraw(i64),
    BlockPatch(String, u64),
    VerifyArchive(u64, i64),
    ArchiveChecked(String, i64, Box<Value>),
    Permit(Box<Value>),
    InspectTool(String),
    Schedule(bool, i64),
    Waits(waits::Edit),
    Review(String),
    Compare,
    RecheckChoices,
    PreviewFile(usize),
    DeployPage(usize),
    DeployPreview(&'static str, i64, String),
    DismissPreview,
    DeployConfirm(String),
    ChangePage(usize),
    Verify(i64),
    ResolveFile(String, &'static str),
    Checked(u64, Box<Value>),
    CheckRelease,
    ClearProof,
    Combine,
    Tab(usize),
    ShowRound(u64),
    CallFilter(usize),
    CallPage(usize),
    RequestPage(usize),
    Pick(usize),
    Camera(Camera),
    Copy(String),
    Capture(window::Screenshot),
    Sample,
    More,
    Back,
    Inspect,
    ViewFolder(String),
    Child,
    Filter(String),
}
struct App {
    list: Vec<Value>,
    invalid_works: Vec<String>,
    state_reader: reader::Reader,
    state_at: Instant,
    saved_waits: std::collections::HashMap<String, waits::Draft>,
    paused: bool,
    cur: Option<Work>,
    mission: Value,
    mission_at: Option<Instant>,
    extension: Option<missions::Extension>,
    retry_ops: std::collections::HashMap<String, String>,
    form_options: Option<operations::FormOptions>,
    events: Vec<Value>,
    activity: Value,
    previous_activity: Option<Value>,
    live_reader: reader::Reader,
    history_reader: reader::Reader,
    board_reader: reader::Reader,
    board_at: Option<Instant>,
    more_events: bool,
    notes: Vec<Value>,
    ops: operations::Panel,
    scene: Scene,
    cam: Camera,
    pick: Option<usize>,
    detail_text: String,
    cursor: i64,
    last: i64,
    page: usize,
    tab: usize,
    mode: &'static str,
    project: String,
    model: String,
    input: text_editor::Content,
    profile: text_editor::Content,
    profiles: Vec<profiles::Entry>,
    profile_error: Option<String>,
    picked_profile: Option<profiles::Entry>,
    notice: String,
    shot: Option<Instant>,
    parent: String,
    filter: String,
    changes: Vec<Value>,
    round_changes: Value,
    call_filter: usize,
    call_page: usize,
    request_page: usize,
    drafts: std::collections::HashMap<String, String>,
    draft_tokens: std::collections::HashMap<String, DraftToken>,
}
fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.into()
    }
}
fn label<'a>(s: impl Into<String>, size: u32, c: Color) -> iced::widget::Text<'a> {
    text(s.into()).size(size).color(c)
}
fn panel(c: Color) -> container::Style {
    container::Style {
        background: Some(c.into()),
        ..Default::default()
    }
}
fn btn<'a>(s: impl Into<String>, m: Msg, fill: Color, ink: Color) -> iced::widget::Button<'a, Msg> {
    button(label(s, 14, ink))
        .padding([8, 13])
        .on_press(m)
        .style(move |_, state| {
            let mut c = fill;
            if matches!(state, button::Status::Hovered | button::Status::Pressed) {
                c.r = (c.r * 0.80 + 0.10).min(1.);
                c.g = c.g * 0.8 + 0.11;
                c.b = c.b * 0.8 + 0.16;
            }
            button::Style {
                background: Some(c.into()),
                border: Border::default().rounded(6),
                ..Default::default()
            }
        })
}
fn action<'a>(s: &str, m: Msg) -> iced::widget::Button<'a, Msg> {
    btn(s, m, BLUE, PAPER)
}
fn secondary<'a>(s: &str, m: Msg) -> iced::widget::Button<'a, Msg> {
    btn(s, m, BG, INK)
}
fn candidate_path(path: &str) -> &str {
    if std::env::var_os("NEXT_FORGE_CAPTURE").is_some() {
        "截图已隐藏本机目录"
    } else {
        path
    }
}
fn mode_name(s: &str) -> &'static str {
    match s {
        "lab" => "隔离演练",
        "copy" => "副本施工",
        _ => "原项目只读",
    }
}
fn status(s: &str) -> &'static str {
    match s {
        "queued" => "等待派发",
        "starting" => "启动中",
        "running" => "执行中",
        "done" => "轮次完成",
        "failed" => "失败",
        "stopped" => "已中断",
        "stopping" => "中断中",
        "sealing" | "publishing" => "封存中",
        "review" => "待验收",
        "released" => "已封存",
        _ => "待核查",
    }
}
fn color_for(s: &str) -> Color {
    match s {
        "failed" | "unknown" => RED,
        "running" | "starting" => BLUE,
        "released" | "done" => TEAL,
        _ => MUTED,
    }
}
fn event_label(v: &Value) -> String {
    let k = field(v, "kind");
    let a = &v["data"];
    let p = &a["payload"];
    if k.starts_with("core.") {
        let detail = ["tool", "outcome", "decision", "transport", "state"]
            .iter()
            .map(|key| field(a, key))
            .find(|s| !s.is_empty())
            .unwrap_or("");
        let n = a["source"]
            .as_u64()
            .map(|n| format!(" · {n}"))
            .unwrap_or_default();
        return format!("{}{}  {}", evidence::phase(k), n, detail);
    }
    let s = match k {
        "plan.published" => "施工者公开计划",
        "context.read" => "读取本轮材料",
        "work.created" => "收到新工作",
        "instance.claimed" => "执行器接单",
        "process.started" => "Codex 进程启动",
        "context.prepared" => "指令与权限装配",
        "thread.bound" => "线程绑定",
        "turn.dispatch" => "登记派发",
        "storage.warning" => "可用磁盘空间低于预警值",
        "storage.normal" => "磁盘空间已恢复",
        "scope.bound" => "已绑定改动范围与初始清单",
        "copy.bound" => "已绑定副本初始清单",
        "files.checked" => "本机已核查副本",
        "guard.armed" => "执行控制已接通",
        "guard.request" => "检查工具准入",
        "guard.voted" => "主控已决定",
        "guard.decision" => "执行端准入决定",
        "lab.reclaimed" => "已回收演练临时程序",
        "deployment.started" => "原项目生效操作开始",
        "deployment.finished" => "生效操作已有回执",
        "dispatch.policy" => "派发策略已登记",
        "turn.recovered" => "已由核心找回轮次",
        "turn.unbound" => "轮次无法唯一核对",
        "control.sending" => "准备发送本轮补充",
        "control.expired" => "补充依据已过期",
        "process.limit" => "执行达到时限",
        "release.staged" => "已生成候选版本，等待验收",
        "release.revoked" => "已撤销验收许可",
        "release.combined" => "已另存合并成果",
        "turn.accepted" => "轮次已受理",
        "turn/started" => "开始执行",
        "turn/completed" => "核心返回终态",
        "turn/diff/updated" => "工作区补丁",
        "work.end" => "完成核对",
        "files.watch_start" => "启动副本目录监听",
        "files.watch_end" => "副本目录监听结束",
        "files.activity" => "副本目录变化",
        "files.watch_gap" => "目录通知出现缺口",
        "files.measured" => "文件清单核对",
        "files.unavailable" => "文件清单不可用",
        "item/completed" | "item/started" => {
            let ty = match field(p, "type") {
                "userMessage" => "用户输入",
                "agentMessage" => "公开回复",
                "fileChange" => "文件修改",
                "commandExecution" => "命令执行",
                "mcpToolCall" => "MCP 调用",
                "plan" => "公开计划",
                "contextCompaction" => "历史压缩",
                s => s,
            };
            return format!(
                "{} · {}",
                ty,
                if k == "item/started" {
                    "开始"
                } else {
                    "结束"
                }
            );
        }
        "item/agentMessage/delta" => "回复片段",
        "item/commandExecution/outputDelta" => "命令输出",
        "turn/plan/updated" => "更新计划",
        "thread/tokenUsage/updated" => "用量更新",
        "request.observed" => "本地模型端收到请求",
        "work.error" => "异常",
        "work.follow" => "追加下一轮",
        "control.queued" => "控制操作入队",
        "control.receipt" => "控制操作回执",
        "control.unconfirmed" => "控制操作未确认",
        "advice.received" => "收到复审文档",
        "advice.decided" => "主控处理意见",
        "release.ready" => "成果已封存",
        "release.requested" => "开始封存",
        "request.denied" => "请求被拒绝",
        "work.checked" => "人工核查",
        s => s,
    };
    s.into()
}
fn lane(k: &str, p: &Value) -> usize {
    if k.starts_with("core.") {
        return match k {
            "core.request_encoded"
            | "core.stream_returned"
            | "core.included"
            | "core.response"
            | "core.proposal"
            | "core.context_index"
            | "core.request_shape" => 2,
            "core.patch_started" | "core.patch_returned" | "core.patch_effect" => 4,
            "core.hello" | "core.report" | "core.gap" | "core.turn_started" | "core.turn_ended" => {
                0
            }
            _ => 3,
        };
    }
    if k.starts_with("files.") || k.starts_with("release.") || k.contains("diff") {
        4
    } else if k.contains("commandExecution")
        || k.contains("fileChange")
        || matches!(
            field(p, "type"),
            "fileChange" | "commandExecution" | "mcpToolCall" | "dynamicToolCall"
        )
    {
        3
    } else if k.starts_with("control.")
        || k.starts_with("work.f")
        || k.starts_with("advice")
        || k.starts_with("context")
        || field(p, "type") == "userMessage"
    {
        1
    } else if k == "plan.published"
        || k.starts_with("request.")
        || k.starts_with("item/")
        || k.contains("plan/")
        || k.contains("tokenUsage")
    {
        2
    } else {
        0
    }
}
fn empty() -> text_editor::Content {
    text_editor::Content::new()
}
impl App {
    fn initial() -> Self {
        Self {
            list: vec![],
            invalid_works: Vec::new(),
            state_reader: Default::default(),
            state_at: Instant::now(),
            saved_waits: Default::default(),
            paused: false,
            cur: None,
            mission: Value::Null,
            mission_at: None,
            extension: None,
            retry_ops: Default::default(),
            form_options: None,
            events: vec![],
            activity: Value::Null,
            previous_activity: None,
            live_reader: Default::default(),
            history_reader: Default::default(),
            board_reader: Default::default(),
            board_at: None,
            more_events: false,
            notes: vec![],
            ops: Default::default(),
            scene: Scene::default(),
            cam: Camera::fit(),
            pick: None,
            detail_text: String::new(),
            cursor: 0,
            last: -1,
            page: 0,
            tab: 0,
            mode: "lab",
            project: String::new(),
            model: String::new(),
            input: empty(),
            profile: empty(),
            profiles: Vec::new(),
            profile_error: None,
            picked_profile: None,
            notice: String::new(),
            shot: std::env::var_os("NEXT_FORGE_CAPTURE")
                .map(|_| Instant::now() + Duration::from_millis(2300)),
            parent: String::new(),
            filter: String::new(),
            changes: vec![],
            round_changes: Value::Null,
            call_filter: 0,
            call_page: 0,
            request_page: 0,
            drafts: Default::default(),
            draft_tokens: Default::default(),
        }
    }
    fn boot() -> Self {
        let mut s = Self::initial();
        s.load_profiles(false);
        if let Err(e) = s.refresh().and_then(|_| {
            if let Some(v) = s.list.first() {
                s.select(field(v, "id").to_string())?;
                if std::env::var("NEXT_FORGE_CAPTURE").as_deref() == Ok("calls") {
                    s.tab = 4;
                } else if std::env::var("NEXT_FORGE_CAPTURE").as_deref() == Ok("board") {
                    s.tab = 5;
                }
            }
            Ok(())
        }) {
            s.notice = e.to_string();
        }
        s
    }
    fn load_profiles(&mut self, refresh: bool) {
        // Keep the chosen revision on refresh. A changed or removed entry
        // must be explicitly reselected, never replaced by a manual draft.
        let result = if refresh {
            profiles::refresh()
        } else {
            profiles::list()
        };
        match result {
            Ok(entries) => {
                self.profiles = entries;
                self.profile_error = None;
                if refresh {
                    self.notice = format!(
                        "方案库已刷新，{} 个普通方案。已创建的工作沿用原版。",
                        self.profiles.len()
                    );
                }
            }
            Err(e) => {
                let state = if self.profiles.is_empty() {
                    "方案库不可用"
                } else {
                    "更新失败，保留上次加载的方案"
                };
                self.profile_error = Some(format!("{state} · {e:#}"));
            }
        }
    }
    fn has_profile(&self) -> bool {
        self.picked_profile.is_some() || !self.profile.text().trim().is_empty()
    }
    fn refresh(&mut self) -> anyhow::Result<()> {
        self.refresh_mission();
        if let Some(v) = self.live_reader.poll()
            && self
                .cur
                .as_ref()
                .is_some_and(|w| v["id"] == w.id && v["rev"] == w.rev)
        {
            if let Some(e) = v["readError"].as_str() {
                self.notice = e.to_owned();
            }
            self.activity = v;
        }
        if let Some(v) = self.history_reader.poll()
            && self
                .previous_activity
                .as_ref()
                .is_some_and(|p| p["rev"] == v["rev"] && p["id"] == v["id"])
        {
            self.previous_activity = Some(v);
        }
        // Files and mission records can change without advancing the event
        // cursor. Recheck off the UI thread even after the engine goes idle.
        if let Some(board) = self.board_reader.poll() {
            if let Some(e) = board["readError"].as_str() {
                self.notice = e.to_owned();
            }
            self.ops.board = board;
            self.board_at = Some(Instant::now());
        }
        let st = call(&json!({"cmd":"state","known":self.last}))?;
        let cursor = st["cursor"].as_i64().unwrap();
        let list_changed = self.refresh_list(&st, cursor);
        let retry = self
            .board_at
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(5))
            && (self.ops.board["readError"].is_string()
                || self.ops.board["queue"]
                    .as_array()
                    .is_some_and(|queue| queue.iter().any(waits::needs_refresh)));
        if self.last != cursor || list_changed || self.paused != (st["paused"] == true) || retry {
            self.board_reader.request_board();
            self.board_at = None;
        }
        self.paused = st["paused"] == true;
        if self.last == cursor && !list_changed && !self.more_events {
            if self.list.iter().any(|w| {
                matches!(
                    field(w, "status"),
                    "starting" | "running" | "stopping" | "publishing" | "sealing"
                ) || (!self.paused
                    && w["status"] == "queued"
                    && self.ops.board["queue"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|e| e["blocked"] == "")))
            }) {
                next_forge::engine::ensure_running()?;
            }
            return Ok(());
        }
        self.last = cursor;
        if let Some(w) = &self.cur {
            let sid = w.id.clone();
            let work = match Self::read_work(&sid) {
                Ok(work) => work,
                Err(error) => {
                    // The record can disappear between state and get.
                    self.detach_work();
                    return Err(error.context("工作读取失败，草稿已保留，请重新读取列表"));
                }
            };
            let chunk = call(
                &json!({"cmd":"events","id":sid,"after":self.cursor,"limit":4096,"compact":true,"track":true}),
            )?;
            let rows = chunk["events"].as_array().unwrap();
            for v in rows {
                let k = field(v, "kind");
                let p = &v["data"]["payload"];
                let key = if matches!(k, "item/started" | "item/completed") {
                    format!("{}:{}", v["rev"], field(p, "id"))
                } else if matches!(k, "core.dispatched" | "core.result") {
                    format!("core:{}:{}", v["data"]["instance"], v["data"]["span"])
                } else {
                    String::new()
                };
                self.scene.push(
                    lane(k, p),
                    &key,
                    matches!(k, "item/started" | "core.dispatched"),
                );
                self.events.push(v.clone());
            }
            self.more_events = chunk["more"] == true;
            self.cursor = chunk["cursor"].as_i64().unwrap();
            if self.activity.is_null()
                || w.rev != work.rev
                || w.status != work.status
                || rows.iter().any(|r| {
                    let k = field(r, "kind");
                    k.starts_with("advice.")
                        || (self
                            .notes
                            .iter()
                            .any(|v| v["state"] == "open" && v["observation"].is_object())
                            && (k.starts_with("guard.")
                                || k.starts_with("core.")
                                || k.starts_with("files.")
                                || k == "item/completed"))
                        || k.starts_with("control.")
                        || k.starts_with("plan.")
                        || k == "turn/plan/updated"
                        || k == "files.measured"
                        || r["data"]["payload"]["type"] == "plan"
                })
            {
                self.notes = call(&json!({"cmd":"notes","id":sid}))?
                    .as_array()
                    .unwrap()
                    .clone();
            }
            if self.activity["rev"] != work.rev
                || rows.iter().any(|v| {
                    matches!(
                        field(v, "kind"),
                        "files.measured" | "files.unavailable" | "work.end" | "work.error"
                    )
                })
            {
                self.changes = call(&json!({"cmd":"changes","id":sid}))?
                    .as_array()
                    .unwrap()
                    .clone();
                self.round_changes =
                    call(&json!({"cmd":"changes","id":sid,"scope":"round","rev":work.rev}))?;
            }
            if self.activity["rev"] != work.rev
                || rows.iter().any(|r| {
                    let kind = field(r, "kind");
                    kind.starts_with("core.")
                        || kind.starts_with("files.")
                        || matches!(
                            kind,
                            "request.observed"
                                | "item/completed"
                                | "item/started"
                                | "item/commandExecution/outputDelta"
                                | "thread/tokenUsage/updated"
                                | "control.sending"
                                | "files.measured"
                                | "work.end"
                                | "work.error"
                        )
                })
            {
                if self.activity["rev"] != work.rev {
                    self.live_reader.reset();
                    self.history_reader.reset();
                    self.previous_activity = None;
                    self.activity = json!({"id":sid,"rev":work.rev,"loading":true});
                }
                self.live_reader.request(&sid, work.rev);
            }
            if w.status != work.status
                || w.approval_seq != work.approval_seq
                || w.candidate_seq != work.candidate_seq
                || rows.iter().any(|r| field(r, "kind").starts_with("advice."))
            {
                self.ops.candidate = Value::Null;
                self.ops.findings.clear();
                self.ops.deployment = Value::Null;
            }
            if w.rev != work.rev {
                self.ops.reset_for(&work.mission);
            }
            if work.mode == "copy" {
                self.ops.deployments = call(&json!({"cmd":"deployments","id":sid}))?
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
            // Guard decisions must not wait for the asynchronous board scan.
            self.ops.pending = if work.status == "running" {
                call(&json!({"cmd":"pending","id":sid}))?
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                vec![]
            };
            self.cur = Some(work);
        }
        Ok(())
    }
    fn draft_key(&self) -> String {
        self.cur.as_ref().map(|w| w.id.clone()).unwrap_or_default()
    }
    fn stale_draft(&self, w: &Work) -> bool {
        self.draft_tokens
            .get(&w.id)
            .is_some_and(|saved| *saved != DraftToken::new(w, &self.mission))
    }
    fn select(&mut self, sid: String) -> anyhow::Result<()> {
        // A stale review link must not clear the current work or draft.
        anyhow::ensure!(
            sid.is_empty() || !self.invalid_works.contains(&sid),
            "工作记录损坏，恢复后请重新读取列表"
        );
        let next = if sid.is_empty() {
            self.load_profiles(false);
            None
        } else {
            Some(Self::read_work(&sid)?)
        };
        self.switch_work(next);
        self.refresh()
    }
    fn switch_work(&mut self, next: Option<Work>) {
        self.mission = Value::Null;
        self.mission_at = None;
        self.extension = None;
        if self.cur.is_none() {
            self.form_options = self.ops.form_options();
        }
        self.drafts.insert(self.draft_key(), self.input.text());
        self.cur = next;
        let sid = self.draft_key();
        self.input = self
            .drafts
            .get(&sid)
            .map(|s| text_editor::Content::with_text(s))
            .unwrap_or_else(empty);
        self.ops
            .reset_for(self.cur.as_ref().map_or("", |w| &w.mission));
        self.scene = Scene::default();
        self.events.clear();
        self.notes.clear();
        self.changes.clear();
        self.round_changes = Value::Null;
        self.detail_text.clear();
        self.live_reader.reset();
        self.history_reader.reset();
        self.more_events = false;
        self.activity = Value::Null;
        self.call_filter = 0;
        self.call_page = 0;
        self.request_page = 0;
        self.previous_activity = None;
        self.cursor = 0;
        self.last = -1;
        self.pick = None;
        self.page = 0;
        self.tab = 0;
        self.cam = Camera::fit();
        self.filter.clear();
        self.parent.clear();
        self.notice.clear();
        if let Some(w) = &self.cur
            && let Some(draft) = self.saved_waits.remove(&w.id)
            && w.mission.is_empty()
            && draft.request(w).is_ok()
        {
            self.ops.waits = Some(draft);
            self.notice = "已恢复本轮的前置草稿，保存前请核对。".into();
        }
        if self.cur.is_none()
            && let Some(options) = self.form_options.take()
        {
            self.ops.restore_form(options);
            self.notice = "已恢复未提交的工作设置。原始命令归档须重新选择。".into();
        }
    }
    // A committed launch may still return an error while waking the engine.
    // A repeat click on the exact same request must retrieve that receipt.
    fn pin_operation(&mut self, q: &mut Value) -> String {
        q["op"] = Value::Null;
        let fingerprint = next_forge::hash(q.to_string());
        let op = self.retry_ops.entry(fingerprint.clone()).or_insert_with(id);
        q["op"] = json!(op.as_str());
        fingerprint
    }
    fn operator_call(&mut self, mut q: Value) -> anyhow::Result<Value> {
        let fingerprint = self.pin_operation(&mut q);
        let answer = call(&q)?;
        self.retry_ops.remove(&fingerprint);
        Ok(answer)
    }
    fn dispatch(&mut self, m: &str, extra: Value) -> anyhow::Result<()> {
        let mut q = json!({"cmd":m,"op":id()});
        if let Some(w) = &self.cur {
            q["id"] = json!(w.id);
            q["rev"] = json!(w.rev);
            q["turn"] = json!(w.turn);
            q["decision"] = json!(w.decision);
            if matches!(m, "note" | "follow" | "steer" | "resolve") {
                q["reviewToken"] = json!(
                    self.draft_tokens
                        .get(&w.id)
                        .map(|saved| saved.work.clone())
                        .unwrap_or_else(|| w.review_token())
                );
            }
            q["digest"] = json!(w.digest);
        }
        if let Some(map) = extra.as_object() {
            q.as_object_mut().unwrap().extend(map.clone());
        }
        if matches!(m, "new" | "mission_new")
            && let Some(draft) = &self.ops.waits
            && !draft.selected.is_empty()
        {
            anyhow::ensure!(m == "new", "请用普通工作提交前置，或先清空前置");
            q["waits"] = json!(draft.selected);
        }
        if matches!(m, "new" | "mission_new")
            && self.mode != "read"
            && !self.ops.scope_input.trim().is_empty()
        {
            let mut trees = Vec::new();
            let mut files = Vec::new();
            for raw in self.ops.scope_input.split([';', '；']) {
                let name = raw.trim();
                anyhow::ensure!(!name.is_empty(), "可改范围中含有空条目");
                if let Some(dir) = name.strip_suffix('/') {
                    trees.push(dir);
                } else {
                    files.push(name);
                }
            }
            q["changeScope"] = json!({"trees":trees,"files":files});
        }
        if matches!(m, "new" | "mission_new")
            && self.mode != "read"
            && !self.ops.criteria.trim().is_empty()
        {
            let criteria = self
                .ops
                .criteria
                .split([';', '；'])
                .map(str::trim)
                .collect::<Vec<_>>();
            q["releaseRules"] = json!({"criteria":criteria,"structured":true});
        }
        if m == "mission_new" {
            anyhow::ensure!(
                self.mode == "copy" && self.parent.is_empty() && self.cur.is_none(),
                "请在新建工作的副本施工页发起自主委托"
            );
            anyhow::ensure!(
                q["releaseRules"].is_object(),
                "真实自主委托需要至少一项验收条件"
            );
            anyhow::ensure!(
                !self.has_profile() && !self.ops.archive,
                "自主委托使用受管指令。请取消所选方案、清空开发者指令并关闭原始命令归档，或启动普通工作。"
            );
            self.ops.structure.configure(&mut q)?;
        }
        if matches!(m, "accept" | "combine") && self.ops.strict {
            let proof = &self.ops.proof;
            anyhow::ensure!(
                proof["token"].is_string()
                    && proof["id"] == q["id"]
                    && proof["rev"] == q["rev"]
                    && proof["digest"] == q["digest"],
                "请在调配页完成本次交付的证据核验"
            );
            q["evidenceToken"] = proof["token"].clone();
        }
        let res = self.operator_call(q)?;
        self.last = -1;
        if matches!(
            m,
            "new" | "mission_new" | "follow" | "steer" | "note" | "resolve"
        ) {
            self.draft_tokens.remove(&self.draft_key());
            self.input = empty();
        }
        if matches!(m, "new" | "mission_new") {
            // Submitted settings must not become defaults for a new job.
            self.ops.reset();
            self.picked_profile = None;
        }
        if m == "new" {
            self.select(field(&res, "id").to_owned())?;
        } else if m == "mission_new" {
            self.select(field(&res, "lead").to_owned())?;
        } else {
            self.refresh()?;
        }
        self.notice = match m {
            "mission_new" => "已授权真实自主委托，独立复核，最多返工两次，不写回原项目。",
            "note" => "文档已封存，等待主控处理",
            "decide" => "已记录决定，请查看投递回执",
            "cancel" => "已登记中断，等待停止确认",
            "accept" => "开始重新核对副本内容",
            "combine" => "正在复核两边的文件并另存",
            "schedule" => "调度设置已保存",
            "steer" => "补充已登记，等待本轮回执",
            "follow" => "追问已登记",
            "pause" => "暂停接单，正在运行的工作继续",
            "resume" => "已恢复接单",
            _ => "已登记",
        }
        .into();
        Ok(())
    }
    fn handle(&mut self, msg: Msg) -> anyhow::Result<Task<Msg>> {
        match msg {
            Msg::ReloadWorks => {
                self.last = -1;
                self.reset_board();
                self.refresh()?;
            }
            Msg::Tick => {
                self.refresh()?;
                if self.shot.is_some_and(|t| Instant::now() > t) {
                    self.shot = None;
                    return Ok(window::oldest()
                        .and_then(window::screenshot)
                        .map(Msg::Capture));
                }
            }
            Msg::Capture(s) => {
                let out = fs::File::create(root().join("workbench.png"))?;
                let mut enc = png::Encoder::new(out, s.size.width, s.size.height);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut writer = enc.write_header()?;
                writer.write_image_data(&s.rgba)?;
                writer.finish()?;
                return Ok(iced::exit());
            }
            Msg::Edit(a) => {
                self.input.perform(a);
                if let Some(w) = &self.cur {
                    if self.input.text().trim().is_empty() {
                        self.draft_tokens.remove(&w.id);
                    } else {
                        self.draft_tokens
                            .entry(w.id.clone())
                            .or_insert_with(|| DraftToken::new(w, &self.mission));
                    }
                }
            }
            Msg::RecheckDraft(token) => {
                if let Some(w) = &self.cur
                    && token == DraftToken::new(w, &self.mission)
                    && (w.mission.is_empty() || self.mission["id"] == w.mission)
                    && self.draft_tokens.contains_key(&w.id)
                {
                    self.draft_tokens.insert(w.id.clone(), token);
                    self.notice = if w.mission.is_empty() {
                        "草稿已关联当前工作版本，尚未发送"
                    } else {
                        "草稿已关联当前委托和求助状态，尚未发送"
                    }
                    .to_owned();
                }
            }
            Msg::Profile(a) => self.profile.perform(a),
            Msg::RefreshProfiles => self.load_profiles(true),
            Msg::PickProfile(choice) => self.picked_profile = choice,
            Msg::New => self.select(String::new())?,
            Msg::PickStructure(choice) => {
                if self.cur.is_none() && self.parent.is_empty() {
                    self.ops.structure = choice;
                }
            }
            Msg::MissionLab => {
                if self.cur.is_none() && self.mode == "lab" && self.parent.is_empty() {
                    anyhow::ensure!(
                        !self.ops.has_limits() && !self.has_profile(),
                        "内置演练仅适用于默认设置。已指定限制时，请用下方普通演练。"
                    );
                    let mut request = json!({"cmd":"mission_new","mode":"lab"});
                    self.ops.structure.configure(&mut request)?;
                    let res = self.operator_call(request)?;
                    self.ops.reset();
                    self.select(field(&res, "lead").to_owned())?;
                    self.notice =
                        "已启动内置自主委托演练。使用固定本地响应，不消耗真实模型额度。".into();
                }
            }
            Msg::MissionAction(key, epoch, "advise") => {
                let request = self.advice_request(&key, epoch)?;
                return Ok(self.background_files(request));
            }
            Msg::MissionAction(key, epoch, action) => {
                if let Some(request) = self.mission_action(key, epoch, action)? {
                    return Ok(self.background_files(request));
                }
            }
            Msg::PickExtension(choice) => {
                if let Some(item) = &choice {
                    item.check(&self.mission)?;
                }
                self.extension = choice;
            }
            Msg::ConfirmExtension(choice) => {
                anyhow::ensure!(
                    !self.ops.waiting
                        && self.extension.as_ref() == Some(&choice)
                        && self.cur.as_ref().is_some_and(|w| w.mission == choice.key),
                    "委托或选定的次数已变化，请重新核对"
                );
                let request = choice.request(&self.mission)?;
                self.extension = None;
                return Ok(self.background_files(request));
            }
            Msg::Pickup(key, epoch, seq) => {
                if self.cur.as_ref().is_some_and(|w| w.mission == key)
                    && self.mission["id"] == key
                    && self.mission["epoch"] == epoch
                    && self.mission["candidate"]["seq"] == seq
                {
                    return Ok(
                        self.background_files(json!({"cmd":"mission","action":"pickup","id":key}))
                    );
                }
            }
            Msg::Select(id) => self.select(id)?,
            Msg::Child => {
                if let Some(w) = self.cur.clone() {
                    self.select(String::new())?;
                    self.parent = w.id;
                    self.project = if w.mode == "lab" {
                        String::new()
                    } else {
                        w.project
                    };
                    self.mode = if w.mode == "lab" { "lab" } else { "read" };
                }
            }
            Msg::Project(s) => self.project = s,
            Msg::Model(s) => self.model = s,
            Msg::Mode(m) => self.mode = m,
            Msg::Filter(q) => {
                self.filter = q;
                self.page = 0;
            }
            Msg::Tab(t) => {
                self.tab = t;
                self.previous_activity = None;
            }
            Msg::CallPage(n) => {
                self.call_page = n;
                self.pick = None;
            }
            Msg::RequestPage(n) => {
                self.request_page = n;
                self.pick = None;
            }
            Msg::CallFilter(n) => {
                self.tab = 4;
                self.call_page = 0;
                self.request_page = 0;
                self.call_filter = n;
                self.pick = None;
            }
            Msg::ShowRound(rev) => {
                self.call_page = 0;
                self.request_page = 0;
                if let Some(w) = &self.cur {
                    self.previous_activity = if rev < w.rev {
                        self.history_reader.reset();
                        self.history_reader.request(&w.id, rev);
                        Some(json!({"id":w.id,"rev":rev,"loading":true}))
                    } else {
                        None
                    };
                    self.pick = None;
                }
            }
            Msg::Pick(i) => {
                if let (Some(e), Some(w)) = (self.events.get(i), &self.cur) {
                    let body = call(&json!({"cmd":"evidence","id":w.id,"seq":e["seq"]}))?;
                    self.detail_text = serde_json::to_string_pretty(&body)?;
                    self.pick = Some(i);
                    if self.tab != 4 {
                        self.tab = 1;
                    }
                }
            }
            Msg::Drop(p) => {
                if self.cur.is_none() && p.is_dir() {
                    self.project = p.display().to_string();
                    if self.mode == "lab" {
                        self.mode = "read"
                    }
                }
            }
            Msg::Inspect => self.pick = None,
            Msg::Camera(c) => self.cam = c,
            Msg::More => self.page += 1,
            Msg::Back => self.page = self.page.saturating_sub(1),
            Msg::Copy(s) => {
                self.notice = "已复制".into();
                return Ok(clipboard::write(s));
            }
            Msg::ViewFolder(p) => {
                let path = std::path::Path::new(&p);
                anyhow::ensure!(path.is_absolute() && path.is_dir(), "目录不可用");
                std::process::Command::new("explorer.exe")
                    .arg(path)
                    .spawn()?;
            }
            Msg::Sample => {
                self.mode = "lab";
                self.input = text_editor::Content::with_text(
                    "从桌面程序随时演示精彩对局。先核对联机挂起是否真有必要。",
                )
            }
            Msg::Decide(n, choice) => {
                let deliver =
                    choice == "adopt" && self.cur.as_ref().is_some_and(|w| w.status == "running");
                self.dispatch(
                    "decide",
                    json!({"note":n,"choice":choice,"deliver":deliver}),
                )?;
            }
            Msg::ToggleReview => self.ops.review_all = !self.ops.review_all,
            Msg::Limit(v) => self.ops.limit = v,
            Msg::ScopeInput(value) => self.ops.scope_input = value,
            Msg::Criteria(value) => self.ops.criteria = value,
            Msg::Finding(i, value) => {
                if let Some(t) = self.ops.findings.get_mut(i) {
                    t.actual = value;
                }
            }
            Msg::FindingStatus(i, value) => {
                if let Some(t) = self.ops.findings.get_mut(i) {
                    t.status = value;
                }
            }
            Msg::FindingEvidence(i, value) => {
                if let Some(t) = self.ops.findings.get_mut(i) {
                    t.evidence = value;
                }
            }
            Msg::SaveFindings(basis) => {
                if let Some(w) = &self.cur
                    && self.ops.can_return()
                    && w.status == "review"
                    && self.ops.candidate["reviewBasis"] == basis
                    && self.ops.candidate["seq"] == w.candidate_seq
                {
                    // Preserve this review without consuming an unrelated composer draft.
                    let record = json!({"id":w.id,"rev":w.rev,"candidate":w.candidate_seq,
                        "reviewBasis":basis,"digest":self.ops.candidate["digest"],"checks":self.ops.checks()});
                    let body = format!(
                        "# 待复核的验收记录\n\n{}",
                        serde_json::to_string_pretty(&record)?
                    );
                    call(&json!({"cmd":"note","op":id(),"id":w.id,"rev":w.rev,
                        "decision":w.decision,"reviewToken":w.review_token(),
                        "source":"工作台逐项验收","body":body}))?;
                    self.last = -1;
                    self.ops.candidate = Value::Null;
                    self.ops.findings.clear();
                    self.refresh()?;
                    self.notice = "已保存验收记录，请在复审中处理。当前候选尚未放行。".into();
                }
            }
            Msg::ReviewCandidate => {
                if let Some(w) = &self.cur
                    && matches!(w.status.as_str(), "review" | "released")
                    && !self.ops.waiting
                {
                    self.ops.candidate = Value::Null;
                    self.ops.findings.clear();
                    return Ok(self.background_files(
                        json!({"cmd":"release_review","id":w.id,"rev":w.rev,"seq":w.candidate_seq}),
                    ));
                }
            }
            Msg::ApproveCandidate(basis) => {
                if let Some(w) = &self.cur
                    && self.ops.candidate["reviewBasis"] == basis
                    && w.status == "review"
                    && self.ops.candidate["seq"] == w.candidate_seq
                    && let Some(policy) = &w.release_rules
                    && self
                        .ops
                        .can_approve(policy.structured, policy.criteria.len())
                {
                    let mut q = json!({"cmd":"approve_release","id":w.id,"rev":w.rev,
                        "seq":w.candidate_seq,"reviewBasis":basis,"confirm":true,"op":id()});
                    if policy.structured {
                        q["checks"] = json!(self.ops.checks());
                    } else {
                        q["findings"] = json!(
                            self.ops
                                .findings
                                .iter()
                                .map(|r| &r.actual)
                                .collect::<Vec<_>>()
                        );
                    }
                    if !w.mission.is_empty() {
                        anyhow::ensure!(
                            self.mission["id"] == w.mission
                                && self.mission["phase"] == "ready"
                                && self.mission["candidate"]["seq"] == w.candidate_seq,
                            "请先刷新并核对待验收委托"
                        );
                        q = json!({"cmd":"mission","action":"approve","op":id(),"id":w.mission,
                            "epoch":self.mission["epoch"],"seq":w.candidate_seq,"confirm":true,
                            "checks":self.ops.checks()});
                    }
                    return Ok(self.background_files(q));
                }
            }
            Msg::Withdraw(n) => {
                if let Some(w) = &self.cur
                    && w.approval_seq == n
                    && n > 0
                {
                    self.dispatch("withdraw_release",json!({"approval":n,"confirm":true,"reason":"主控在工作台撤销验收，重新核查"}))?;
                    self.notice = "验收许可已撤销。已写入内容如需恢复，请另行撤回。".into();
                }
            }
            Msg::BlockPatch(n, span) => {
                self.dispatch(
                    "decide",
                    json!({"note":n,"choice":"adopt","deliver":true,"blockSpan":span}),
                )?;
            }
            Msg::ToggleArchive => self.ops.archive = !self.ops.archive,
            Msg::VerifyArchive(rev, seq) => {
                if let Some(w) = &self.cur
                    && self.ops.checking_archive.is_none()
                {
                    let id = w.id.clone();
                    let q = json!({"cmd":"archive_verify","id":id,"rev":rev,"seq":seq});
                    let (tx, rx) = iced::futures::channel::oneshot::channel();
                    std::thread::Builder::new()
                        .name("forge-archive-verify".to_owned())
                        .spawn(move || {
                            let result =
                                call(&q).unwrap_or_else(|e| json!({"error":e.to_string()}));
                            let _ = tx.send(result);
                        })?;
                    self.ops.checking_archive = Some(seq);
                    self.ops.archive_result = None;
                    return Ok(Task::perform(
                        async move { rx.await.unwrap_or_else(|_| json!({"error":"核验未完成"})) },
                        move |result| Msg::ArchiveChecked(id.clone(), seq, Box::new(result)),
                    ));
                }
            }
            Msg::ArchiveChecked(owner, seq, value) => {
                if self.ops.checking_archive == Some(seq) {
                    self.ops.checking_archive = None;
                    if self.cur.as_ref().is_some_and(|w| w.id == owner) {
                        let (message, complete) = if let Some(error) = value["error"].as_str() {
                            (format!("上次核验失败 · {error}"), false)
                        } else if value["complete"] == true
                            && value["verified"] == "all_stored_bytes"
                        {
                            (
                                format!("上次核验通过 · 全部 {} 字节与源流一致", value["bytes"]),
                                true,
                            )
                        } else {
                            (
                                format!(
                                    "上次仅核验已存前缀 · {} / {} 字节，源流完整性未确认",
                                    value["bytes"], value["sourceBytes"]
                                ),
                                false,
                            )
                        };
                        self.ops.archive_result = Some((seq, message, complete));
                    }
                }
            }
            Msg::InspectTool(id) => {
                self.select(id)?;
                self.tab = 5;
            }
            Msg::Permit(req) => {
                if self.cur.as_ref().is_some_and(|w| {
                    req["id"] == w.id && req["rev"] == w.rev && req["instance"] == w.instance
                }) {
                    self.dispatch("grant", *req)?;
                    self.notice = "决定已记录，请在调用记录中核对实际结果".into();
                }
            }
            Msg::ToggleHold => self.ops.hold = !self.ops.hold,
            Msg::Schedule(held, priority) => {
                self.dispatch("schedule", json!({"held":held,"priority":priority}))?
            }
            Msg::Waits(edit) => self.edit_waits(edit)?,
            Msg::Review(id) => {
                self.select(id)?;
                self.tab = 3;
            }
            Msg::Carry(n) => {
                if !self.ops.carry.remove(&n) {
                    self.ops.carry.insert(n);
                }
            }
            Msg::ChangePage(n) => self.ops.page = n,
            Msg::Compare => {
                self.ops.page = 0;
                self.ops.choices.clear();
                return Ok(self.check_files(None));
            }
            Msg::RecheckChoices => return Ok(self.check_files(None)),
            Msg::DeployPage(n) => self.ops.deploy_page = n,
            Msg::PreviewFile(i) => {
                let report = &self.ops.comparison;
                let item = &report["changes"][i];
                if item["path"].is_string() {
                    let q = json!({"cmd":"inspect_change","id":report["id"],"rev":report["rev"],"path":item["path"],"original":item["original"],"copy":item["copy"]});
                    self.ops.file_view = Value::Null;
                    return Ok(self.background_files(q));
                }
            }
            Msg::Verify(n) => return Ok(self.check_files(Some(n))),
            Msg::ResolveFile(path, side) => {
                if !self.ops.waiting && self.ops.comparison["changes"].is_array() {
                    self.ops.choices.insert(path, side.to_string());
                    self.ops.comparison["token"] = Value::Null;
                }
            }
            Msg::DeployPreview(mode, seq, key) => {
                if let Some(w) = &self.cur {
                    let req = json!({"cmd":"deploy_preview","mode":mode,"id":w.id,"rev":w.rev,"seq":seq,"deployment":key});
                    return Ok(self.background_files(req));
                }
            }
            Msg::DismissPreview => self.ops.deployment = Value::Null,
            Msg::DeployConfirm(token) => {
                let preview = &self.ops.deployment;
                if !token.is_empty()
                    && preview["token"] == token
                    && self
                        .cur
                        .as_ref()
                        .is_some_and(|w| preview["id"] == w.id && preview["rev"] == w.rev)
                {
                    let req = json!({"cmd":"deploy","op":id(),"mode":preview["mode"],"id":preview["id"],"rev":preview["rev"],"token":token,"confirm":true,"seq":preview["seq"],"deployment":preview["deployment"]});
                    return Ok(self.background_files(req));
                }
            }
            Msg::CheckRelease => {
                if let Some(w) = &self.cur
                    && !self.ops.waiting
                {
                    self.ops.strict = true;
                    self.ops.proof = Value::Null;
                    return Ok(
                        self.background_files(json!({"cmd":"release_check","id":w.id,"rev":w.rev}))
                    );
                }
            }
            Msg::ClearProof => {
                if !self.ops.waiting {
                    self.ops.strict = false;
                    self.ops.proof = Value::Null;
                    self.notice = "本次交付不再绑定施工证据".into();
                }
            }
            Msg::Checked(g, result) => {
                if self.ops.extending.is_some() {
                    self.finish_extension(g, &result)?;
                } else if self.ops.waiting && self.ops.generation == g {
                    self.ops.waiting = false;
                    if let Some(e) = result["error"].as_str() {
                        self.mission_at = None;
                        self.notice = e.to_owned();
                    } else if result["candidate"]["verified"] == true {
                        anyhow::ensure!(
                            result["id"] == self.mission["id"]
                                && result["epoch"] == self.mission["epoch"]
                                && result["candidate"]["seq"] == self.mission["candidate"]["seq"]
                                && result["candidate"]["path"] == self.mission["candidate"]["path"],
                            "取件期间委托已变化，请重新核对"
                        );
                        let path = field(&result["candidate"], "path").to_owned();
                        self.notice = "已核对当前候选文件、封存记录及约定的附件。".into();
                        return self.handle(Msg::ViewFolder(path));
                    } else if result["reviewBasis"].is_string() {
                        if self.cur.as_ref().is_some_and(|w| {
                            result["id"] == w.id
                                && result["rev"] == w.rev
                                && result["seq"] == w.candidate_seq
                                && result["status"] == w.status
                                && result["approval"] == w.approval_seq
                                && matches!(w.status.as_str(), "review" | "released")
                        }) {
                            self.ops.findings =
                                vec![
                                    operations::Finding::default();
                                    result["criteria"].as_array().map_or(0, Vec::len)
                                ];
                            self.notice = if result["status"] == "released" {
                                "已重新核对候选文件及逐项验收收据"
                            } else {
                                "请在调配页逐项核对候选版本"
                            }
                            .into();
                            self.ops.candidate = *result;
                        }
                    } else if result["cmd"] == "approve_release" || result["phase"] == "delivered" {
                        self.mission_at = None;
                        self.last = -1;
                        self.ops.candidate = Value::Null;
                        self.ops.findings.clear();
                        self.notice = if result["phase"] == "delivered" {
                            "已签认并交还候选，未写回原项目。"
                        } else {
                            "验收许可已登记。原项目写回仍需预览和确认。"
                        }
                        .into();
                    } else if result["inputsSha256"].is_string() && result["token"].is_string() {
                        self.ops.proof = *result;
                        self.notice = "证据核验通过，封存和合并前会再次复核".into();
                    } else if result["mode"].is_string() && result["token"].is_string() {
                        self.ops.deploy_page = 0;
                        self.ops.deployment = *result;
                        self.notice = "仅预览。确认前请逐项核对目录和版本。".into();
                    } else if result["state"].is_string() && result["deployment"].is_string() {
                        self.last = -1;
                        self.notice = match field(&result, "state") {
                            "applied" => "原项目已按选定版本生效，校验通过",
                            "restored" => "原项目文件内容已恢复，校验通过",
                            _ => "生效未完成，请核查文件",
                        }
                        .into();
                    } else if result["line"].is_number() && result["path"].is_string() {
                        self.ops.file_view = *result;
                        self.notice.clear();
                    } else if let Some(v) = result["valid"].as_bool() {
                        self.notice = if v {
                            "已复核，交付文件与封存版本相符"
                        } else {
                            "复核失败，文件或清单已变化"
                        }
                        .into();
                    } else {
                        self.notice.clear();
                        self.ops.comparison = *result;
                    }
                }
            }
            Msg::Combine => {
                let m = &self.ops.comparison;
                if m["token"].is_string() && !self.ops.waiting {
                    let extra = json!({"token":m["token"],"resolutions":m["resolutions"]});
                    self.dispatch("combine", extra)?;
                    self.ops.comparison = Value::Null;
                }
            }
            Msg::ConfirmExecution(expected, execution) => {
                let extra = self.execution_request(&expected, execution)?;
                self.mission_at = None;
                self.dispatch("resolve", extra)?;
                self.notice = "已记录本轮核查结论，未派工。请重新查看委托状态。".into();
            }
            Msg::Run(m) => {
                let prompt = self.input.text();
                let extra = match m {
                    "new" | "mission_new" => {
                        if self.cur.is_some() {
                            return Ok(Task::none());
                        }
                        let generation_limit = if self.ops.limit.trim().is_empty() {
                            0u64
                        } else {
                            self.ops
                                .limit
                                .trim()
                                .parse::<u64>()
                                .map_err(|_| anyhow::anyhow!("生成上限应为非负整数"))?
                        };
                        let mut request = json!({"archiveMiB":if self.ops.archive{256}else{0},"retainRaw":self.ops.archive,"guard":{"reviewAll":self.ops.review_all,"generationLimit":generation_limit},"mode":self.mode,"project":self.project.trim().trim_matches('"'),"parent":self.parent,
                            "model":self.model,"confirm":true,"held":self.ops.hold,
                            "prompt":if self.mode=="lab"&&prompt.trim().is_empty(){"从桌面随时演示精彩对局"}else{&prompt}});
                        if m == "new" {
                            if let Some(entry) = &self.picked_profile {
                                anyhow::ensure!(
                                    self.profiles.contains(entry),
                                    "所选方案已变更或不可用，请刷新后重新选择。"
                                );
                                request["profileId"] = json!(entry.id);
                                request["profileDigest"] = json!(entry.digest);
                            } else {
                                request["profile"] = json!(self.profile.text());
                            }
                        }
                        request
                    }
                    "follow" => {
                        json!({"prompt":prompt,"confirm":true,"includeNotes":self.ops.carry})
                    }
                    "note" => json!({"body":prompt,"source":"桌面复审"}),
                    "resolve" => json!({"confirmed":true,"reason":prompt}),
                    _ => json!({"prompt":prompt,"confirm":true}),
                };
                self.dispatch(m, extra)?;
            }
        }
        Ok(Task::none())
    }
    fn update(&mut self, msg: Msg) -> Task<Msg> {
        self.handle(msg).unwrap_or_else(|e| {
            self.notice = format!("操作未完成 · {e:#}");
            Task::none()
        })
    }

    fn sidebar(&self) -> El<'_> {
        let mut list = column![].spacing(5);
        if !self.invalid_works.is_empty() {
            list = list.push(label(
                format!("{} 项记录损坏，恢复后请重新读取", self.invalid_works.len()),
                13,
                color!(0xffb5aa),
            ));
            for id in &self.invalid_works {
                list = list.push(btn(
                    format!("复制编号  {}", short(id, 13)),
                    Msg::Copy(id.clone()),
                    color!(0x25435e),
                    PAPER,
                ));
            }
        }
        for v in &self.list {
            let id = field(v, "id");
            let active = self.cur.as_ref().is_some_and(|w| w.id == id);
            let fg = if active { PAPER } else { color!(0xcadbea) };
            let line = column![
                label(
                    if self.ops.board["pending"]
                        .as_array()
                        .is_some_and(|items| items.iter().any(|e| e["id"] == id))
                    {
                        format!("待决定 · {}", short(field(v, "title"), 9))
                    } else {
                        short(field(v, "title"), 13)
                    },
                    14,
                    fg
                ),
                label(
                    format!(
                        "{}   /   {}   ·   R{}",
                        mode_name(field(v, "mode")),
                        status(field(v, "status")),
                        v["rev"]
                    ),
                    11,
                    if active {
                        color!(0xa6e6fa)
                    } else {
                        color!(0x90a7bf)
                    }
                )
            ]
            .spacing(5);
            list = list.push(
                button(line)
                    .width(Fill)
                    .padding([10, 11])
                    .on_press(Msg::Select(id.into()))
                    .style(move |_, s| button::Style {
                        background: Some(
                            if active {
                                color!(0x27558b)
                            } else if s == button::Status::Hovered {
                                color!(0x263f59)
                            } else {
                                INK
                            }
                            .into(),
                        ),
                        border: Border::default().rounded(6),
                        ..Default::default()
                    }),
            );
        }
        let running = self
            .list
            .iter()
            .filter(|w| matches!(field(w, "status"), "running" | "starting" | "stopping"))
            .count();
        let pause = if self.paused {
            btn("恢复派发", Msg::Run("resume"), TEAL, PAPER)
        } else {
            btn("暂停派发", Msg::Run("pause"), color!(0x25435e), PAPER)
        };
        container(
            column![
                label("NEXT  /  Forge", 23, PAPER),
                label(
                    format!("{} 项工作     {} 项执行中", self.list.len(), running),
                    13,
                    color!(0x9fbdd3)
                ),
                btn("＋   新建工作", Msg::New, color!(0x3876e5), PAPER).width(Fill),
                scrollable(list).spacing(12).height(Fill),
                row![
                    label(
                        if self.paused {
                            "已暂停派发"
                        } else {
                            "本机工作队列"
                        },
                        13,
                        color!(0xa6c7dc)
                    ),
                    space().width(Fill),
                    btn("重新读取", Msg::ReloadWorks, color!(0x25435e), PAPER)
                ]
                .align_y(Center),
                pause.width(Fill)
            ]
            .spacing(17),
        )
        .padding(19)
        .width(238)
        .height(Fill)
        .style(|_| panel(INK))
        .into()
    }
    fn composer(&self) -> El<'_> {
        let lab = self.mode == "lab";
        let mut tabs = row![].spacing(6);
        for m in ["lab", "read", "copy"] {
            let n = mode_name(m);
            tabs = tabs.push(if self.mode == m {
                btn(n, Msg::Mode(m), INK, PAPER)
            } else {
                secondary(n, Msg::Mode(m))
            });
        }
        let mut form = column![
            label(
                if self.parent.is_empty() {
                    "新建工作"
                } else {
                    "新建关联工作 · 独立线程"
                },
                26,
                INK
            ),
            tabs
        ]
        .spacing(14);
        if lab {
            form=form.push(label("使用本机 Codex 与固定的本地模型响应，实际执行一次补丁。输入用于验证指令传递，不会由真实模型作答。",14,TEAL));
            if self.parent.is_empty() && !self.ops.has_limits() && !self.has_profile() {
                form = form
                    .push(self.ops.structure.picker())
                    .push(action("一键演练自主委托 · 离线", Msg::MissionLab))
                    .push(label(
                        "按所选分工演练固定案例，不使用下方普通工作表单。",
                        13,
                        MUTED,
                    ));
            } else if self.parent.is_empty() {
                form = form.push(label(
                    "已填写工作设置。内置自主演练已禁用，可用下方按钮按指定条件演练。",
                    13,
                    MUTED,
                ));
            }
        } else {
            form=form.push(label(if self.mode=="copy"{"将项目文件复制到独立工作目录，所有交付另存。请仅选择可信项目，检查敏感文件。"}else{"在指定项目中使用只读沙箱，不允许交互提权。只读不代表模型无法读取文件。"},14,RED))
                .push(text_input("拖入本地项目文件夹或填写绝对路径",&self.project).on_input(Msg::Project).padding(11))
                .push(text_input("可选模型 ID，留空沿用本机配置",&self.model).on_input(Msg::Model).padding(11));
        }
        form = form
            .push(
                row![
                    label("任务正文", 15, INK),
                    space().width(Fill),
                    secondary("填入演练示例", Msg::Sample)
                ]
                .align_y(Center),
            )
            .push(
                text_editor(&self.input)
                    .placeholder(if lab {
                        "留空运行桌面演示案例"
                    } else {
                        "希望完成什么？"
                    })
                    .on_action(Msg::Edit)
                    .height(136)
                    .padding(12),
            )
            .push(label("普通工作提示词  ·  可选，绑定本工作", 14, INK));
        let mut choices = row![
            iced::widget::pick_list(
                self.profiles.as_slice(),
                self.picked_profile.as_ref(),
                |entry| Msg::PickProfile(Some(entry)),
            )
            .placeholder("从 PromptHelper 方案库选择")
            .width(Fill)
            .padding(8),
            secondary("刷新方案库", Msg::RefreshProfiles)
        ]
        .spacing(8)
        .align_y(Center);
        if self.picked_profile.is_some() {
            choices = choices.push(secondary("改为手填", Msg::PickProfile(None)));
        }
        form = form.push(choices);
        if let Some(error) = &self.profile_error {
            form = form.push(label(error, 13, RED));
        } else if self.profiles.is_empty() {
            form = form.push(label("方案库中暂无可用方案。", 13, MUTED));
        }
        if let Some(entry) = &self.picked_profile {
            form = form.push(if self.profiles.contains(entry) {
                label(
                    "只使用所选方案，不附加手填内容。自主委托使用独立的受管指令。",
                    13,
                    MUTED,
                )
            } else {
                label("所选方案已变更或不可用，请重新选择。", 13, RED)
            });
        } else {
            form = form.push(
                text_editor(&self.profile)
                    .placeholder("手填开发者指令，留空沿用默认设置…")
                    .on_action(Msg::Profile)
                    .height(98)
                    .padding(12),
            );
        }
        form = form
            .push(label(
                if lab {
                    "独立演练目录，记录保留在本机，不使用真实账号额度。"
                } else {
                    "提交将使用本机 Codex 配置及额度，工作内容和项目资料可能发送给模型。"
                },
                13,
                MUTED,
            ))
            .push(
                row![
                    secondary(
                        if self.ops.review_all {
                            "已启用逐次确认 · 关闭"
                        } else {
                            "启用工具逐次确认"
                        },
                        Msg::ToggleReview
                    ),
                    text_input("每轮生成次数上限，留空不限制", &self.ops.limit)
                        .on_input(Msg::Limit)
                        .padding(9)
                ]
                .spacing(10)
                .align_y(Center),
            );
        if self.mode != "read" {
            form = form.push(
                text_input(
                    "可改范围可留空，目录以 / 结尾，分号分隔，如 src/；tests/；README.md",
                    &self.ops.scope_input,
                )
                .on_input(Msg::ScopeInput)
                .padding(9),
            );
            form = form.push(
                text_input(
                    "逐项验收（可选）· 输入必需条件，多条用分号分隔",
                    &self.ops.criteria,
                )
                .on_input(Msg::Criteria)
                .padding(9),
            );
            if !self.ops.criteria.trim().is_empty() {
                form = form.push(label(
                    "已启用逐项验收。封存后在调配页填写结果与依据，全部通过才能交付。新增复审会撤销许可。",
                    13,
                    BLUE,
                ));
            }
            if !self.ops.scope_input.trim().is_empty() {
                form = form.push(label(
                    "限制直接补丁与最终交付。终端命令仍可能修改副本中的其他文件，请另行核查。",
                    13,
                    RED,
                ));
            }
        }
        form = form.push(self.wait_editor(None));
        form=form.push(secondary(if self.ops.archive {"本轮将保留未脱敏命令输出 · 256 MiB · 点此关闭"} else {"本轮另存未脱敏命令输出 · 当前关闭"},Msg::ToggleArchive))
            .push(label("逐次确认时请在「调配」处理工具请求，120 秒未答复将拒绝。生成次数不等同于账单金额。",13,MUTED))
            .push(secondary(
                if self.ops.hold {
                    "已设为单项暂缓 · 改为立即排队"
                } else {
                    "提交后立即排队 · 改为暂缓"
                },
                Msg::ToggleHold,
            ))
            .push(action(
                if self.ops.hold && lab {
                    "暂缓演练"
                } else if self.ops.hold {
                    "授权真实工作并暂缓"
                } else if lab {
                    "启动本地演练"
                } else {
                    "授权并启动真实工作"
                },
                Msg::Run("new"),
            ));
        if self.mode == "copy"
            && self.parent.is_empty()
            && self
                .ops
                .waits
                .as_ref()
                .is_none_or(|draft| draft.selected.is_empty())
        {
            form=form.push(label("自主委托 · 可选",17,INK))
                .push(self.ops.structure.picker())
                .push(label("使用上方项目、任务正文、模型、范围、单项暂缓及验收条件。请至少填写一条验收条件。自主委托不支持外部方案、手填开发者指令和原始命令归档。",13,MUTED))
                .push(label("工具逐次确认和生成上限按各角色的轮次分别计算。暂缓时须另行启动。",13,MUTED))
                .push(label("授权 Codex 在副本施工、独立复核并自动返工最多 2 次。会使用真实模型额度。通过后自动交还候选，不写回原项目。",14,RED))
                .push(btn(if self.ops.hold {"授权真实自主委托并暂缓"} else {"授权并启动真实自主委托"}, Msg::Run("mission_new"),TEAL,PAPER));
        }
        scrollable(container(form.max_width(820)).padding([22, 28]).width(Fill))
            .height(Fill)
            .into()
    }
    fn timeline(&self) -> El<'_> {
        let mut list = column![].spacing(3);
        let query = self.filter.as_str();
        let rows: Vec<_> = self
            .events
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, v)| {
                query.is_empty() || event_label(v).contains(query) || v.to_string().contains(query)
            })
            .collect();
        let page = rows.len().saturating_sub(1) / 32;
        let p = self.page.min(page);
        for (i, e) in rows.iter().skip(p * 32).take(32) {
            let seq = e["seq"].as_i64().unwrap_or(0);
            let since =
                (e["at"].as_i64().unwrap_or(0) - self.cur.as_ref().unwrap().created) as f64 / 1000.;
            let s = format!(
                "#{seq}    R{}    {:>5.1}s    {}",
                e["rev"],
                since,
                event_label(e)
            );
            let chosen = self.pick == Some(*i);
            list = list.push(
                btn(
                    s,
                    Msg::Pick(*i),
                    if chosen { color!(0xddeafa) } else { PAPER },
                    if chosen { BLUE } else { INK },
                )
                .width(Fill),
            );
        }
        if rows.is_empty() {
            list = list.push(label("尚无匹配记录", 14, MUTED));
        }
        column![
            row![
                text_input("筛选事件或摘要", query)
                    .on_input(Msg::Filter)
                    .padding(7)
                    .width(Fill),
                secondary("上一页", Msg::Back),
                label(format!("{} / {}", p + 1, page + 1), 12, MUTED),
                secondary("下一页", Msg::More)
            ]
            .spacing(7)
            .align_y(Center),
            scrollable(list).spacing(12).height(Fill)
        ]
        .spacing(8)
        .into()
    }
    fn notes_view(&self, w: &Work) -> El<'_> {
        let mut list=column![label("在下方填写意见，存为可核对版本的复审文档。采纳时若该轮仍在执行，仅向当前轮投递文档地址。",14,MUTED)].spacing(10);
        for n in self.notes.iter().rev() {
            let current = n["current"] == true
                && n["decision"] == w.decision
                && n["rev"] == w.rev
                && n["valid"] == true;
            let open = n["state"] == "open";
            let state = if !open {
                if n["state"] == "adopt" {
                    "已采纳"
                } else {
                    "已搁置"
                }
            } else if current {
                "待处理"
            } else {
                "依据已变更"
            };
            let mut buttons =
                row![secondary("复制路径", Msg::Copy(field(n, "path").into()))].spacing(6);
            if n["state"] == "adopt" && n["valid"] == true {
                let key = field(n, "note").to_string();
                buttons = buttons.push(secondary(
                    if self.ops.carry.contains(&key) {
                        "取消下轮附带"
                    } else {
                        "下轮附带此文档"
                    },
                    Msg::Carry(key),
                ));
            }
            if open {
                buttons = buttons.push(secondary(
                    "搁置",
                    Msg::Decide(field(n, "note").into(), "dismiss"),
                ));
                if current {
                    buttons = buttons.push(action(
                        if w.status == "running" {
                            "采纳并投递"
                        } else {
                            "记录采纳"
                        },
                        Msg::Decide(field(n, "note").into(), "adopt"),
                    ));
                }
            }
            if let Some(seq) = n["observation"]["signal"]["seq"].as_i64() {
                list = list.push(label(format!("复审依据    事件 #{seq}"), 13, MUTED));
                if current && open && w.status == "running" {
                    for entry in n["observation"]["pending"].as_array().into_iter().flatten() {
                        if entry["tool"] == "apply_patch"
                            && let Some(span) = entry["span"].as_u64()
                            && self
                                .ops
                                .pending
                                .iter()
                                .any(|p| p["span"] == span && p["sha256"] == entry["sha256"])
                        {
                            list = list.push(secondary(
                                &format!("采纳并投递，同时拒绝补丁 #{span}"),
                                Msg::BlockPatch(field(n, "note").to_owned(), span),
                            ));
                        }
                    }
                }
            }
            if let Some(s) = n["delivery"]["state"].as_str() {
                list = list.push(label(
                    match s {
                        "ack" => "本轮补充已获接口确认，阅读情况需另查",
                        "pending" | "sending" => "正在投递文档地址",
                        "rejected" => "接收方拒绝补充",
                        "expired" => "尚未投递便已失效",
                        _ => "未取得确认",
                    },
                    13,
                    if s == "ack" { TEAL } else { RED },
                ));
            }
            list = list
                .push(label(
                    format!("R{}  ·  {}  ·  {}", n["rev"], field(n, "source"), state),
                    14,
                    TEAL,
                ))
                .push(label(field(n, "body"), 14, INK))
                .push(buttons);
        }
        scrollable(list).spacing(12).height(Fill).into()
    }
    fn inspector(&self, w: &Work) -> El<'_> {
        let mut boxx = column![].spacing(11);
        if let Some(e) = self.pick.and_then(|i| self.events.get(i)) {
            let body = &self.detail_text;
            boxx = boxx
                .push(
                    row![
                        label(format!("证据 #{}", e["seq"]), 17, INK),
                        space().width(Fill),
                        secondary("回到概览", Msg::Inspect)
                    ]
                    .align_y(Center),
                )
                .push(label(event_label(e), 14, TEAL))
                .push(secondary("复制记录", Msg::Copy(body.clone())))
                .push(
                    scrollable(
                        label(clip(body, 10000), 13, INK)
                            .wrapping(iced::widget::text::Wrapping::Glyph),
                    )
                    .height(Fill),
                );
        } else {
            let sample = std::env::var_os("NEXT_FORGE_CAPTURE").is_some();
            let mut b = column![
                label("工作依据", 17, INK),
                label(&w.goal, 14, INK).wrapping(iced::widget::text::Wrapping::Glyph),
                label("实际目录", 13, MUTED),
                label(
                    if sample {
                        "截图已隐藏本机目录"
                    } else {
                        &w.path
                    },
                    13,
                    INK
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
                secondary("打开目录", Msg::ViewFolder(w.path.clone())),
                label("Codex 线程", 13, MUTED),
                label(
                    if sample {
                        "截图已隐藏线程编号"
                    } else if w.thread.is_empty() {
                        "等待绑定"
                    } else {
                        &w.thread
                    },
                    13,
                    INK
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
                label(
                    if sample {
                        "截图已隐藏工作编号".to_string()
                    } else {
                        format!("工作编号   {}", w.id)
                    },
                    12,
                    MUTED
                )
                .wrapping(iced::widget::text::Wrapping::Glyph),
                secondary("复制工作编号", Msg::Copy(w.id.clone()))
            ]
            .spacing(11);
            if !w.parent.is_empty() {
                b = b.push(secondary("查看上级工作", Msg::Select(w.parent.clone())));
            }
            if !w.published.is_empty() && w.mission.is_empty() {
                b = b.push(action(
                    "打开已封存成果",
                    Msg::ViewFolder(w.published.clone()),
                ));
            }
            if !w.error.is_empty() {
                b = b.push(label(&w.error, 13, RED));
            }
            b = b.push(label("原始方案", 13, MUTED)).push(label(
                if w.profile.is_empty() {
                    "默认工作指令"
                } else {
                    &w.profile
                },
                13,
                INK,
            ));
            boxx = boxx.push(scrollable(b).spacing(12).height(Fill));
        }
        container(boxx)
            .padding(17)
            .style(|_| panel(BG))
            .width(285)
            .height(Fill)
            .into()
    }
    fn detail(&self, w: &Work) -> El<'_> {
        let title = row![
            label(short(&w.title, 24), 21, INK),
            space().width(Fill),
            label(
                format!(
                    "{}   R{}   {}",
                    mode_name(&w.mode),
                    w.rev,
                    status(&w.status)
                ),
                14,
                color_for(&w.status)
            ),
            secondary("关联工作", Msg::Child)
        ]
        .align_y(Center)
        .spacing(14);
        let axis = LANES.iter().fold(column![].width(54), |col, l| {
            col.push(container(label(*l, 12, MUTED)).center_y(27))
        });
        let chart = row![
            axis,
            shader(Track {
                scene: &self.scene,
                chosen: self.pick,
                camera: self.cam
            })
            .width(Fill)
            .height(135)
        ]
        .align_y(Center);
        let hint = row![
            label(
                format!(
                    "{} 条事件{}    按接收顺序排列    滚轮缩放，拖动平移，点选证据",
                    self.events.len(),
                    if self.more_events {
                        " · 正在加载后续事件"
                    } else {
                        ""
                    }
                ),
                12,
                MUTED
            ),
            space().width(Fill),
            secondary("全景", Msg::Camera(Camera::fit()))
        ]
        .align_y(Center);
        let mut tabs = row![].spacing(5);
        let count = self.notes.iter().filter(|n| n["state"] == "open").count();
        for (i, name) in [
            "进展".into(),
            "事件".into(),
            format!("文件 {}", self.changes.len()),
            format!("复审 {count}"),
            format!(
                "调用 {}",
                self.activity["calls"].as_array().map_or(0, Vec::len)
            ),
            if self.ops.pending.is_empty() {
                "调配".into()
            } else {
                format!("待决定 {}", self.ops.pending.len())
            },
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.push(if i == 5 && !self.ops.pending.is_empty() {
                btn(name, Msg::Tab(i), RED, PAPER)
            } else if i == self.tab {
                btn(name, Msg::Tab(i), INK, PAPER)
            } else {
                secondary(&name, Msg::Tab(i))
            });
        }
        let body: El = match self.tab {
            1 => self.timeline(),
            2 => {
                let mut out = column![label(
                    if w.writable() {
                        "相对初始副本的累计变化，轮次结束后核对。"
                    } else {
                        "只读通道没有施工副本。"
                    },
                    13,
                    MUTED
                )]
                .spacing(9);
                if !w.digest.is_empty() {
                    out = out.push(label(format!("内容版本  {}", &w.digest[..16]), 13, TEAL));
                }
                if let Some(status) = self.activity["directory"]["status"].as_str() {
                    let label_state = match status {
                        "active" => "监听中",
                        "stopped" => "监听已结束",
                        "interrupted" => "监听中断",
                        "gap" => "通知有缺口",
                        _ => "监听不可用",
                    };
                    out = out.push(label(
                        format!(
                            "目录通知    {label_state}    {} 条",
                            self.activity["directory"]["observations"]
                                .as_u64()
                                .unwrap_or(0)
                        ),
                        15,
                        INK,
                    ));
                    for f in self.activity["recentFiles"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .rev()
                        .take(8)
                    {
                        let action = match field(f, "action") {
                            "created" => "创建",
                            "removed" => "移除",
                            "renamed_from" => "原名称",
                            "renamed_to" => "新名称",
                            _ => "系统变更通知",
                        };
                        out = out.push(label(
                            format!("{}    {action}    {}", f["n"], field(f, "path")),
                            13,
                            MUTED,
                        ));
                    }
                    out = out.push(label(
                        "通知可能仅涉及元数据。内容请核对清单，写入者仍未知。",
                        12,
                        MUTED,
                    ));
                }
                if w.mission.is_empty()
                    && w.mode == "copy"
                    && w.status == "done"
                    && !w.digest.is_empty()
                {
                    out = out.push(self.comparison());
                }
                if w.mission.is_empty()
                    && w.mode == "copy"
                    && matches!(
                        w.status.as_str(),
                        "released" | "review" | "done" | "stopped" | "failed"
                    )
                {
                    out = out.push(self.deployments(w));
                }
                if let Some(round) = self.round_changes.as_array() {
                    out = out.push(label(format!("本轮净变化    {} 项", round.len()), 15, INK));
                    for v in round.iter().take(150) {
                        let tag = if v["patchObserved"] == true {
                            "见补丁记录"
                        } else {
                            "无匹配补丁"
                        };
                        out = out.push(label(
                            format!("{}   {}    {}", field(v, "action"), field(v, "path"), tag),
                            14,
                            if v["patchObserved"] == true {
                                INK
                            } else {
                                BLUE
                            },
                        ));
                    }
                    if round.len() > 150 {
                        out = out.push(label("更多条目见 changes 的 round 查询", 12, MUTED));
                    }
                    out = out.push(label("相对初始副本的累计变化", 15, INK));
                }
                for v in self.changes.iter().take(500) {
                    out = out.push(label(
                        format!(
                            "{}{}    {}",
                            if v["inScope"] == false {
                                "[超范围] "
                            } else {
                                ""
                            },
                            v["action"].as_str().unwrap(),
                            field(v, "path")
                        ),
                        14,
                        INK,
                    ));
                }
                if self.changes.len() > 500 {
                    out = out.push(label("更多路径请通过 changes 查询", 12, MUTED));
                }
                scrollable(out).spacing(12).height(Fill).into()
            }
            3 => self.notes_view(w),
            4 => self.calls_view(),
            5 => self.operations(w),
            _ => {
                let mut out = column![].spacing(9);
                if !w.mission.is_empty() {
                    out = out.push(self.mission_panel(w));
                }
                let failed = self.activity["calls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| c["needsReview"] == true)
                    .count();
                if let Some(n) = self.activity["round"]["withoutPatch"]
                    .as_u64()
                    .filter(|n| *n > 0)
                {
                    out = out.push(btn(
                        format!("本轮有 {n} 项文件变化未匹配到补丁，查看文件"),
                        Msg::Tab(2),
                        BG,
                        BLUE,
                    ));
                }
                if failed > 0 {
                    out = out.push(btn(
                        format!("有 {failed} 次调用需要核查，查看执行证据"),
                        Msg::Tab(4),
                        BG,
                        RED,
                    ));
                }
                if matches!(
                    field(&self.activity["source"], "state"),
                    "gap" | "partial" | "unbound" | "unavailable"
                ) {
                    out = out.push(btn("核心凭证不完整，查看监听范围", Msg::Tab(4), BG, RED));
                }
                if !w.error.is_empty() {
                    out = out.push(label(&w.error, 14, RED));
                }
                if !w.reply.is_empty() {
                    out = out
                        .push(label(&w.reply, 15, INK))
                        .push(secondary("复制回复", Msg::Copy(w.reply.clone())));
                }
                if !w.plan.is_empty() {
                    out = out.push(label(
                        format!("公开计划    {}", clip(&w.plan, 1000)),
                        14,
                        TEAL,
                    ));
                }
                if w.status == "running" && w.reply.is_empty() {
                    let pieces = self
                        .events
                        .iter()
                        .rev()
                        .filter(|v| v["rev"] == w.rev && v["kind"] == "item/agentMessage/delta")
                        .take(90)
                        .map(|v| field(&v["data"]["payload"], "delta"))
                        .collect::<Vec<_>>();
                    if !pieces.is_empty() {
                        out =
                            out.push(label(pieces.into_iter().rev().collect::<String>(), 14, INK));
                    }
                }
                out = out.push(label("最近事件", 13, MUTED));
                for (i, e) in self.events.iter().enumerate().rev().take(8) {
                    out = out.push(
                        btn(
                            format!("#{}   {}", e["seq"], event_label(e)),
                            Msg::Pick(i),
                            BG,
                            INK,
                        )
                        .width(Fill),
                    );
                }
                scrollable(out).spacing(12).height(Fill).into()
            }
        };
        let mut controls = row![].spacing(7).align_y(Center);
        let running = w.status == "running";
        if !self.ops.carry.is_empty() && !running {
            controls = controls.push(label(
                format!("下轮附 {} 份", self.ops.carry.len()),
                12,
                TEAL,
            ));
        }
        if self.stale_draft(w) {
            let warning = if w.mission.is_empty() {
                "工作已变化，草稿未发"
            } else {
                "工作或求助已变化，草稿未发"
            };
            controls = controls.push(label(warning, 13, RED));
            if w.mission.is_empty() || self.mission["id"] == w.mission {
                controls = controls.push(secondary(
                    "已核对，沿用草稿",
                    Msg::RecheckDraft(DraftToken::new(w, &self.mission)),
                ));
            }
        } else if !w.mission.is_empty() {
            let state = field(&self.mission, "phase");
            if self.tab != 0 {
                controls = controls.push(secondary("委托进展", Msg::Tab(0)));
            }
            if self.mission["id"] == w.mission && !matches!(state, "delivered" | "cancelled") {
                let lead = &self.mission["lead"];
                let lead_state = field(lead, "status");
                let pending = lead_state == "unknown" || lead["execution"] == "unconfirmed";
                if w.id == lead["id"] && pending {
                    let target = DraftToken::new(w, &self.mission);
                    if lead["execution"] == "unconfirmed" {
                        controls = controls.push(btn(
                            "确认未开工",
                            Msg::ConfirmExecution(target.clone(), "not_started"),
                            RED,
                            PAPER,
                        ));
                    }
                    controls = controls.push(btn(
                        "确认已开工并停止",
                        Msg::ConfirmExecution(target, "started"),
                        RED,
                        PAPER,
                    ));
                } else if w.status == "unknown" {
                    controls = controls.push(btn("记录核查结论", Msg::Run("resolve"), RED, PAPER));
                } else if pending {
                    controls = controls.push(secondary(
                        "核查负责人工作",
                        Msg::Select(field(lead, "id").to_owned()),
                    ));
                } else {
                    if self.mission["needsAnswer"] == true {
                        if self.mission["help"]["kind"] == "review"
                            && self.mission["help"]["canAnswer"] == true
                            && !self.ops.waiting
                        {
                            controls = controls
                                .push(action("答复并返工一次", self.mission_button(w, "advise")));
                        } else if self.can_answer_lead() && !self.ops.waiting {
                            controls = controls
                                .push(action("答复并继续", self.mission_button(w, "answer")));
                        } else if self.can_queue_answer() && !self.ops.waiting {
                            controls = controls.push(action(
                                "提前答复，检查通过后继续",
                                self.mission_button(w, "queue-answer"),
                            ));
                        }
                    } else if matches!(state, "blocked" | "ready")
                        && self.mission["supervision"]["stage"] != "blocked"
                        && !self.mission["reworkBlocker"].is_object()
                        && !self.ops.waiting
                        && self.mission["fixes"].as_u64() < self.mission["maxFixes"].as_u64()
                    {
                        controls = controls
                            .push(action("按输入退修一次", self.mission_button(w, "rework")));
                    }
                    controls = controls.push(secondary("仅留言", self.mission_button(w, "post")));
                }
            }
        } else if self.tab == 3 {
            controls = controls.push(action("保存复审文档", Msg::Run("note")));
        } else if running {
            controls = controls.push(action("补充到本轮", Msg::Run("steer")));
        } else if matches!(
            &*w.status,
            "failed" | "stopped" | "released" | "review" | "done"
        ) {
            if w.status == "review" {
                controls = controls.push(action("前往验收", Msg::Tab(5)));
            }
            controls = controls.push(action(
                if w.mode == "lab" {
                    "演练追问"
                } else {
                    "授权真实追问"
                },
                Msg::Run("follow"),
            ));
            if w.writable() && w.status == "done" && !w.digest.is_empty() {
                controls = controls.push(btn(
                    if self.ops.strict {
                        "带证据封存"
                    } else {
                        "封存此版本"
                    },
                    Msg::Run("accept"),
                    TEAL,
                    PAPER,
                ));
            }
        } else if w.status == "unknown" {
            controls = controls.push(btn("记录核查结论", Msg::Run("resolve"), RED, PAPER));
        }
        if w.mission.is_empty() && matches!(&*w.status, "queued" | "starting" | "running") {
            controls = controls.push(btn("中断此项", Msg::Run("cancel"), color!(0xffeeeb), RED));
        }
        let ph = if w.duty == "lead"
            && (w.status == "unknown" || self.mission["lead"]["execution"] == "unconfirmed")
        {
            "写明开工与停止的核查依据。无法确认时请保持停止，不提交结论。"
        } else if !w.mission.is_empty() && w.status == "unknown" {
            "先核查工作目录和记录，再在此写下核查结论"
        } else if !w.mission.is_empty() {
            "输入答复、退修要求或留言，再选择对应操作。留言不直接改变执行指令。"
        } else if self.tab == 3 {
            "复审内容，保存后按文档地址交接"
        } else if w.status == "unknown" {
            "先核查原目录和记录，再在此写下核查结论"
        } else if running {
            "补充给当前活动轮次…"
        } else {
            "输入下一轮追问…"
        };
        let main = column![
            tabs,
            body,
            text_editor(&self.input)
                .placeholder(ph)
                .on_action(Msg::Edit)
                .padding(10)
                .height(78),
            controls
        ]
        .height(Fill)
        .width(Fill)
        .spacing(10);
        column![
            title,
            chart,
            hint,
            row![main, self.inspector(w)].spacing(18).height(Fill)
        ]
        .spacing(9)
        .into()
    }
    fn view(&self) -> El<'_> {
        let page = if let Some(w) = &self.cur {
            self.detail(w)
        } else {
            self.composer()
        };
        let msg = if self.notice.is_empty() {
            "NEXT Forge    /    本机独立工作台"
        } else {
            &self.notice
        };
        let main = column![
            page,
            label(
                short(msg, 96),
                12,
                if msg.starts_with("操作未完成") {
                    RED
                } else {
                    MUTED
                }
            )
        ]
        .spacing(12)
        .height(Fill);
        row![
            self.sidebar(),
            container(main)
                .style(|_| panel(PAPER))
                .width(Fill)
                .height(Fill)
                .padding([18, 23])
        ]
        .into()
    }
}
pub fn open() -> iced::Result {
    iced::application(App::boot, App::update, App::view)
        .title("NEXT Forge   ·   工作台")
        .theme(|_: &App| Theme::Light)
        .default_font(Font::with_name("Microsoft YaHei UI"))
        .window(window::Settings {
            size: Size::new(1240., 820.),
            min_size: Some(Size::new(1040., 680.)),
            position: window::Position::Centered,
            ..Default::default()
        })
        .subscription(|_: &App| {
            Subscription::batch([
                iced::time::every(Duration::from_millis(350)).map(|_| Msg::Tick),
                window::events().filter_map(|(_, event)| match event {
                    window::Event::FileDropped(path) => Some(Msg::Drop(path)),
                    _ => None,
                }),
            ])
        })
        .run()
}

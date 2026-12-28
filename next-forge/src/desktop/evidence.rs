use super::*;
use iced::widget::column;

pub(super) fn phase(k: &str) -> &'static str {
    match k {
        "core.hello" => "核心监听接通",
        "core.turn_started" => "核心开轮",
        "core.turn_ended" => "核心结束本轮",
        "core.proposal" => "模型返回工具请求",
        "core.dispatched" => "核心分派调用",
        "core.cell_opened" => "启动代码单元",
        "core.cell_member" => "关联单元内调用",
        "core.cell_observed" => "取得单元结果",
        "core.poll_session" => "续取命令会话",
        "core.patch_effect" => "补丁引擎记录内容摘要",
        "core.request_shape" => "编码输入与前序响应",
        "core.response" => "模型服务响应",
        "core.tool_decision" => "核心核对准入决定",
        "core.generation_slot" => "生成次数检查",
        "core.admitted" => "取得调度位",
        "core.handler_entered" => "进入处理器",
        "core.handler_exited" => "处理器返回",
        "core.policy" => "执行策略",
        "core.attempt_started" => "进入执行器",
        "core.attempt_returned" => "执行器返回",
        "core.process_opened" => "取得命令会话",
        "core.command_output" => "收取命令输出",
        "core.stream_opened" => "开始核对命令流",
        "core.stream_measured" => "核对输出来源和发送量",
        "core.patch_started" => "调用补丁引擎",
        "core.patch_returned" => "补丁引擎返回",
        "core.result" => "调度结果",
        "core.history_returned" => "历史接口返回",
        "core.context_index" => "本地输入摘要",
        "core.request_encoded" => "请求已编码",
        "core.included" => "请求含工具结果",
        "core.stream_returned" => "响应流接口返回",
        "core.report" => "核对核心记录",
        "core.gap" => "核心记录有缺口",
        _ => "核心事件",
    }
}
fn state(v: &Value) -> (&'static str, Color) {
    match field(v, "state") {
        "continuous" => ("核心序号连续", TEAL),
        "live" => ("核心监听中", BLUE),
        "waiting" => ("等待核心开轮", MUTED),
        "partial" => ("缺少开轮或结束记录", RED),
        "unbound" => ("未绑定到轮次", RED),
        "gap" => ("核心记录存在缺口", RED),
        _ => ("无核心凭证，仅有平台记录", MUTED),
    }
}
fn outcome(v: &Value) -> (&'static str, Color) {
    if v["ambiguous"] == true {
        return ("标识冲突", RED);
    }
    if v["gate"]["allowed"] == false {
        return ("平台未放行", RED);
    }
    if v["exitConflict"] == true {
        return ("退出码不一致", RED);
    }
    if v["nonzeroExit"] == true {
        return ("非零退出", RED);
    }
    if v["policies"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x == "patch_rejected" || x == "forbidden"))
    {
        return ("策略拒绝", RED);
    }
    match field(v, "outcome") {
        "success" if v["needsReview"] == true => ("需核查执行结果", RED),
        "success" => ("工具报告成功", TEAL),
        "failure" => ("工具报告失败", RED),
        "error" => ("调用出错", RED),
        "rejected" => ("调度拒绝", RED),
        "aborted" => ("已中止", RED),
        "dropped" => ("任务提前释放", RED),
        _ => ("未见返回", MUTED),
    }
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
const PAGE: usize = 24;
fn pager(which: &str, page: usize, count: usize, message: fn(usize) -> Msg) -> El<'static> {
    let mut bar = row![
        label(
            format!(
                "{}    第 {} / {} 页    共 {} 项",
                which,
                page + 1,
                count.div_ceil(PAGE),
                count
            ),
            13,
            MUTED
        ),
        space().width(Fill)
    ]
    .spacing(6)
    .align_y(Center);
    if page > 0 {
        bar = bar.push(secondary("较新", message(page - 1)));
    }
    if (page + 1) * PAGE < count {
        bar = bar.push(secondary("较早", message(page + 1)));
    }
    bar.into()
}
impl App {
    pub(super) fn calls_view(&self) -> El<'_> {
        let data = self.previous_activity.as_ref().unwrap_or(&self.activity);
        if data["loading"] == true {
            return label("正在后台核对调用与输出记录…", 14, MUTED).into();
        }
        if let Some(msg) = data["readError"].as_str() {
            return label(msg, 14, RED).into();
        }
        let health = &data["source"];
        let (status, ink) = state(health);
        let calls = array(&data["calls"]);
        let requests = array(&data["requests"]);
        let matched = requests
            .iter()
            .filter(|r| !array(&r["matchingReceipts"]).is_empty())
            .count();
        let confirmed = health["confirmed"].as_u64().unwrap_or(0);
        let summary = format!(
            "{}    已核对至 {}    ·    {} 次调用    {} 次编码",
            status,
            confirmed,
            calls.len(),
            requests.len()
        );
        let mut listing = column![].spacing(8);
        if let Some(first) = array(&data["unavailableBlocks"]).first() {
            listing = listing.push(label(
                format!("有输出块缺失或受损，首处为 #{first}，其余记录仍可查看。"),
                14,
                RED,
            ));
        }
        let rev = data["rev"].as_u64().unwrap_or(1);
        let latest = self.activity["rev"].as_u64().unwrap_or(rev);
        if latest > 1 {
            let mut rounds = row![
                label(format!("证据轮次   R{rev} / R{latest}"), 13, INK),
                space().width(Fill)
            ]
            .align_y(Center)
            .spacing(5);
            if rev > 1 {
                rounds = rounds.push(secondary("上一轮", Msg::ShowRound(rev - 1)));
            }
            if rev < latest {
                rounds = rounds
                    .push(secondary("下一轮", Msg::ShowRound(rev + 1)))
                    .push(secondary("回到当前", Msg::ShowRound(latest)));
            }
            listing = listing.push(rounds);
        }
        let mut filters = row![].spacing(6);
        for (n, title) in ["执行动作", "全部调用", "需核查", "模型请求"]
            .into_iter()
            .enumerate()
        {
            let selected = self.call_filter == n;
            filters = filters.push(
                btn(
                    title,
                    Msg::CallFilter(n),
                    if selected { BLUE } else { BG },
                    if selected { PAPER } else { INK },
                )
                .padding([5, 9]),
            );
        }
        listing = listing.push(label(summary, 14, ink)).push(filters);
        if data["round"]["withoutPatch"]
            .as_u64()
            .is_some_and(|n| n > 0)
        {
            listing = listing.push(label(
                format!(
                    "本轮 {} 项净变化，其中 {} 项没有匹配补丁。",
                    data["round"]["changed"], data["round"]["withoutPatch"]
                ),
                13,
                BLUE,
            ));
        }
        if let Some(issue) = health["issue"].as_str() {
            listing = listing.push(label(issue, 13, RED));
        }
        if data["issues"].as_u64().unwrap_or_default() > 0 {
            listing = listing.push(label(
                "标识关联、请求解析或回执核对异常，请核查原始事件。",
                13,
                RED,
            ));
        }
        let unmatched = data["unlinkedPublic"].as_object().map_or(0, |m| m.len());
        let proposals = array(&data["proposals"])
            .iter()
            .filter(|v| v["span"].is_null())
            .count();
        if unmatched > 0 || proposals > 0 {
            listing = listing.push(label(
                format!("尚未关联    公开工具 {unmatched}    模型提议 {proposals}"),
                13,
                MUTED,
            ));
        }
        if calls.is_empty() {
            listing = listing.push(label("本轮尚无来自核心的工具调用记录。", 14, MUTED));
        }
        let shown = calls
            .iter()
            .rev()
            .filter(|c| match self.call_filter {
                1 => true,
                2 => c["needsReview"] == true,
                3 => false,
                _ => {
                    (array(&c["members"]).is_empty() && c["poll"]["owner"].is_null())
                        || (c["needsReview"] == true && !c["poll"]["owner"].is_number())
                }
            })
            .collect::<Vec<_>>();
        if self.call_filter == 2 && shown.is_empty() {
            listing = listing.push(label("本轮当前没有标记为需核查的调用。", 14, MUTED));
        }
        let page = self.call_page.min(shown.len().saturating_sub(1) / PAGE);
        if shown.len() > PAGE {
            listing = listing.push(pager("调用", page, shown.len(), Msg::CallPage));
        }
        for &c in shown.iter().skip(page * PAGE).take(PAGE) {
            let (result, tint) = outcome(c);
            let elapsed = c["elapsedUs"]
                .as_u64()
                .map(|n| format!("{:.1} ms", n as f64 / 1000.))
                .unwrap_or_default();
            let mut item = column![
                row![
                    label(
                        format!("{}   {}", c["span"], short(field(c, "tool"), 28)),
                        16,
                        INK
                    ),
                    space().width(Fill),
                    label(elapsed, 12, MUTED),
                    label(result, 14, tint)
                ]
                .spacing(10)
                .align_y(Center)
            ]
            .spacing(7);
            let mut notes = vec![];
            if let Some(request) = c["proposal"]["request"].as_u64() {
                notes.push(format!("源自请求 {request}"));
            }
            if let Some(owner) = c["cellOwner"].as_u64() {
                notes.push(format!("外层调用 {owner}"));
            }
            if let Some(owner) = c["poll"]["owner"].as_u64() {
                notes.push(format!("续取命令 {owner}"));
            }
            if !array(&c["members"]).is_empty() {
                notes.push(format!(
                    "嵌套调用 {}",
                    array(&c["members"])
                        .iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join("、")
                ));
            }
            if c["attempts"] != 0 {
                notes.push(format!("执行尝试 {} 次", c["attempts"]));
            }
            for p in array(&c["patch"]) {
                notes.push(format!(
                    "补丁{} · {} 项变更{}",
                    if p["ok"] == true { "成功" } else { "失败" },
                    p["changes"],
                    if p["exact"] == true {
                        ""
                    } else {
                        "（部分可核）"
                    }
                ));
            }
            let session = &c["sessionSummary"];
            for (key, description) in [
                ("incomplete", "核心或公开回执缺少最终退出信息"),
                ("missingDeltas", "公开回执有正文，未见实时输出片段"),
                ("missingText", "核心有输出，未见公开回执正文"),
                ("irregularOrder", "完成回执重复或其后仍有输出"),
            ] {
                if session[key] == true {
                    notes.push(description.to_owned());
                }
            }
            if session["receiptBytesMatch"] == false {
                notes.push("核心与公开回执字节数不同".to_owned());
            }
            if session["reads"].as_u64().is_some_and(|n| n > 1) {
                notes.push(format!(
                    "分 {} 次取回 {} 字节 · {} · 省略 {}",
                    session["reads"],
                    session["bytes"],
                    if let Some(n) = session["exitCode"].as_i64() {
                        format!("退出码 {n}")
                    } else {
                        "未核对退出码".into()
                    },
                    session["omitted"]
                ));
            } else {
                for e in array(&c["command"]) {
                    notes.push(format!(
                        "{} · {} 字节 · 省略 {}",
                        if e["pending"] == true {
                            "会话可续".into()
                        } else if e["exitCode"].is_i64() {
                            format!("退出码 {}", e["exitCode"])
                        } else {
                            "退出码未知".into()
                        },
                        e["bytes"],
                        e["omitted"]
                    ));
                }
            }
            for e in array(&c["effects"]).iter().take(3) {
                let state = match field(e, "verification") {
                    "matched" => "文件核对一致",
                    "different" => "最终文件与补丁不一致",
                    "superseded" => "后续补丁已覆盖",
                    _ => "文件待核对",
                };
                notes.push(format!("{}  {}", short(field(e, "file"), 28), state));
            }
            if let Some(status) = c["streamStatus"].as_str() {
                let caption = match status {
                    "matched" => "采集、发出与本地留存的字节摘要相符",
                    "subscriber_gap" => "订阅阶段存在缺口",
                    "delta_limit" => "达到公开输出片数上限",
                    "emit_gap" => "进入发送前已缺少内容",
                    "utf8_loss" => "转换为 UTF-8 时发生替换",
                    "public_gap" => "已发片段与接收记录不符",
                    "record_gap" => "本地留存内容有缺口",
                    "redacted" => "公开接收量相符，留存文本已脱敏",
                    "counts_only" => "多个输出通道已核对总量，无法确定交错顺序",
                    "pending" => "正在收集输出",
                    _ => "输出完整性待核查",
                };
                notes.push(caption.to_owned());
                for s in array(&c["streams"])
                    .iter()
                    .filter(|s| s["measured"].is_number())
                {
                    notes.push(format!(
                        "{}   采集 {}   订阅 {}   发出 {} 字节",
                        field(s, "channel"),
                        s["collected"]["bytes"],
                        s["received"]["bytes"],
                        s["emitted"]["bytes"]
                    ));
                    if let Some(state) = s["archive"]["state"].as_str() {
                        let caption = match state {
                            "sealed" => "原始流已封存",
                            "budget" => "超出预算，仅存前缀",
                            "interrupted" => "命令流未关闭，仅存前缀",
                            _ => "写入归档失败",
                        };
                        notes.push(format!(
                            "{caption}   {} 字节   归档事件 #{}",
                            s["archive"]["bytes"], s["measured"]
                        ));
                    }
                }
            }
            if c["output"]["receipt"]["aggregateClipped"] == true {
                notes.push("完成回执在本地已截短，不能据此判定片段缺失".into());
            } else if let Some(equal) = c["output"]["samePublicText"].as_bool() {
                notes.push(if equal {
                    format!("{} 段公开输出与回执相符", c["output"]["chunks"])
                } else {
                    if c["output"]["terminalControlsOnly"] == true {
                        format!(
                            "回执另含 {} 字节终端控制序列",
                            c["output"]["receiptPrefixBytes"]
                        )
                    } else {
                        "输出片段与回执不同".to_owned()
                    }
                });
            }
            if c["history"].is_number() {
                notes.push("历史接口已返回".into());
            }
            let refs = array(&c["requests"]);
            if c["origin"] == "code_mode" {
                let wrapped = array(&c["parentOutputs"])
                    .iter()
                    .flat_map(|e| array(&e["requests"]))
                    .map(|r| r.to_string())
                    .collect::<Vec<_>>();
                notes.push(if wrapped.is_empty() {
                    "未见外层结果回传".into()
                } else {
                    format!("外层结果进入请求 {}", wrapped.join("、"))
                });
            } else if !refs.is_empty() {
                notes.push(format!("{} 次请求含结果", refs.len()));
            } else if c["outcome"].is_string() {
                notes.push("未见后续请求含结果".into());
            }
            item = item.push(label(notes.join("    "), 13, MUTED));
            for s in array(&c["streams"]) {
                if let Some(seq) = s["measured"].as_i64()
                    && matches!(
                        s["archive"]["state"].as_str(),
                        Some("sealed" | "budget" | "interrupted")
                    )
                {
                    match self.ops.checking_archive {
                        Some(n) if n == seq => {
                            item = item.push(label("正在逐页核验归档…", 13, MUTED))
                        }
                        None => {
                            item = item.push(secondary(
                                &format!("核验归档 #{seq}"),
                                Msg::VerifyArchive(rev, seq),
                            ))
                        }
                        _ => {}
                    }
                    if let Some((n, result, ok)) = &self.ops.archive_result
                        && *n == seq
                    {
                        item =
                            item.push(label(result.to_owned(), 13, if *ok { TEAL } else { RED }));
                    }
                }
            }
            let mut links = row![].spacing(5);
            let stages = array(&c["stages"]);
            for (key, title) in [
                ("dispatched", "分派"),
                ("handler_entered", "处理"),
                ("policy", "策略"),
                ("attempt_started", "执行"),
                ("result", "结果"),
                ("history_returned", "历史"),
                ("included", "请求"),
            ] {
                let Some(stage) = stages.iter().find(|v| v["phase"] == key) else {
                    continue;
                };
                let Some(index) = self.index_of(&stage["seq"]) else {
                    continue;
                };
                let selected = self.pick == Some(index);
                links = links.push(
                    btn(
                        title,
                        Msg::Pick(index),
                        if selected { BLUE } else { PAPER },
                        if selected { PAPER } else { BLUE },
                    )
                    .padding([5, 8]),
                );
            }
            if let Some(i) = array(&c["public"])
                .iter()
                .rev()
                .find(|v| v["kind"] == "item/completed")
                .and_then(|v| self.index_of(&v["seq"]))
            {
                links = links.push(
                    btn(
                        "回执",
                        Msg::Pick(i),
                        if self.pick == Some(i) { TEAL } else { PAPER },
                        if self.pick == Some(i) { PAPER } else { TEAL },
                    )
                    .padding([5, 8]),
                );
            }
            item = item.push(links);
            let mut evidence = row![].spacing(5);
            let mut any = false;
            for (title, seq) in [
                ("准入决定", &c["gate"]["seq"]),
                ("模型提议", &c["proposal"]["seq"]),
                ("外层返回", &c["parentOutputs"][0]["observationEvent"]),
                ("命令输出", &c["command"][0]["seq"]),
                ("文件摘要", &c["effects"][0]["seq"]),
                (
                    "文件核对",
                    if c["effects"][0].is_object() {
                        &data["measurementEvent"]
                    } else {
                        &Value::Null
                    },
                ),
            ] {
                if let Some(i) = self.index_of(seq) {
                    any = true;
                    evidence = evidence.push(
                        btn(
                            title,
                            Msg::Pick(i),
                            if self.pick == Some(i) { TEAL } else { PAPER },
                            if self.pick == Some(i) { PAPER } else { TEAL },
                        )
                        .padding([4, 8]),
                    );
                }
            }
            if any {
                item = item.push(evidence);
            }
            listing = listing.push(container(item).width(Fill).padding(11).style(|_| panel(BG)));
        }
        if shown.len() > PAGE {
            listing = listing.push(pager("调用", page, shown.len(), Msg::CallPage));
        }
        if !requests.is_empty() && self.call_filter != 2 {
            listing = listing.push(label(
                if matched > 0 {
                    format!("请求编码    本地接收端匹配 {matched} / {}", requests.len())
                } else {
                    format!(
                        "请求编码    {}/{} 次收到完成事件    无远端请求体回执",
                        requests
                            .iter()
                            .filter(|r| r["response"] == "completed")
                            .count(),
                        requests.len()
                    )
                },
                14,
                INK,
            ));
        }
        let reqs = requests
            .iter()
            .rev()
            .filter(|r| self.call_filter != 2 || r["needsReview"] == true)
            .collect::<Vec<_>>();
        let page = self.request_page.min(reqs.len().saturating_sub(1) / PAGE);
        if reqs.len() > PAGE {
            listing = listing.push(pager("请求", page, reqs.len(), Msg::RequestPage));
        }
        for &r in reqs.iter().skip(page * PAGE).take(PAGE) {
            if let Some(i) = self.index_of(&r["seq"]) {
                let s = format!(
                    "{}   {}   {} B   {}    {}",
                    r["source"],
                    field(r, "transport"),
                    r["bytes"],
                    short(field(r, "sha256"), 14),
                    match field(r, "response") {
                        "completed" => "响应完成",
                        "failed" => "响应失败",
                        "created" => "响应开始",
                        "dropped" => "未见完成",
                        _ => match r["streamOpened"].as_bool() {
                            Some(true) => "响应流已开",
                            Some(false) => "打开失败",
                            None => "未见返回",
                        },
                    }
                );
                let mut line = row![btn(s, Msg::Pick(i), PAPER, INK).width(Fill)].align_y(Center);
                if let Some(i) = self.index_of(&r["responseEvent"]) {
                    line = line.push(secondary("响应", Msg::Pick(i)));
                }
                if let Some(i) = array(&r["matchingReceipts"])
                    .first()
                    .and_then(|seq| self.index_of(seq))
                {
                    line = line.push(secondary("查回执", Msg::Pick(i)));
                }
                listing = listing.push(line);
                if self.call_filter == 3 {
                    let mut lines = vec![];
                    for part in array(&r["context"]["items"]) {
                        let name = match field(part, "kind") {
                            "profile" => "方案",
                            "task" => "任务",
                            "goal" => "Goal 基础指令",
                            _ => "补充",
                        };
                        let state = match field(part, "state") {
                            "encoded" => format!("正文匹配 {}", part["positions"]),
                            "referenced" => format!("前序引用 #{}", part["prior"]),
                            "not_found" => "未匹配".into(),
                            "duplicate" => "重复装配".into(),
                            "not_first" => "未位于首条文字".into(),
                            "pending" => "尚未观察到".into(),
                            "role_mismatch" => "角色不符".into(),
                            _ => "未知".into(),
                        };
                        lines.push(format!("{name} {state}"));
                    }
                    if !lines.is_empty() {
                        let mut info = row![
                            label(
                                lines.join("    "),
                                13,
                                if r["needsReview"] == true { RED } else { MUTED }
                            )
                            .width(Fill)
                        ]
                        .align_y(Center);
                        if let Some(i) = self.index_of(&r["context"]["events"][0]) {
                            info = info.push(secondary("输入位置", Msg::Pick(i)));
                        }
                        listing = listing.push(info);
                    }
                }
            }
        }
        if reqs.len() > PAGE {
            listing = listing.push(pager("请求", page, reqs.len(), Msg::RequestPage));
        }
        scrollable(listing).spacing(10).height(Fill).into()
    }
    fn index_of(&self, seq: &Value) -> Option<usize> {
        let n = seq.as_i64()?;
        self.events
            .binary_search_by_key(&n, |e| e["seq"].as_i64().unwrap_or(0))
            .ok()
    }
}

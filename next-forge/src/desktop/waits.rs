//! Draft edits never modify a live ticket until the whole list is saved.
use super::*;
use iced::widget::column;

#[derive(Debug, Clone)]
pub enum Edit {
    Open,
    Cancel,
    Search(String),
    More,
    Add(String, u64),
    Remove(String),
    Clear,
    Save,
}

#[derive(Clone, Default)]
pub(super) struct Draft {
    owner: String,
    rev: u64,
    original: Value,
    pub selected: Vec<Value>,
    search: String,
    extra: usize,
}

impl Draft {
    fn open(work: Option<&Work>) -> Self {
        let Some(w) = work else {
            return Self::default();
        };
        let original = w.schedule.targets();
        Self {
            owner: w.id.clone(),
            rev: w.rev,
            selected: original.as_array().unwrap().clone(),
            original,
            search: String::new(),
            extra: 0,
        }
    }

    fn add(&mut self, id: String, rev: u64) {
        if id != self.owner && !self.selected.iter().any(|t| t["id"] == id) {
            self.selected.push(json!({"id":id,"rev":rev}));
        }
    }

    pub(super) fn request(&self, w: &Work) -> anyhow::Result<Value> {
        anyhow::ensure!(
            self.owner == w.id
                && self.rev == w.rev
                && w.status == "queued"
                && self.original == w.schedule.targets(),
            "排队工作或前置已变化，请取消编辑后重新选择"
        );
        Ok(json!({"waits":self.selected,"expectedWaits":self.original}))
    }
}

pub(super) fn needs_refresh(entry: &Value) -> bool {
    entry["managed"] == true
        || matches!(
            field(entry, "blocked"),
            "invalid_release" | "invalid_mission" | "invalid_work"
        )
        || entry["inputs"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["managed"] == true
                    || matches!(
                        field(item, "detail"),
                        "approved"
                            | "invalid_work"
                            | "missing"
                            | "invalid_mission"
                            | "invalid_files"
                            | "unstable_files"
                            | "invalid_approval"
                            | "invalid_attachment"
                    )
            })
        })
}

fn description(input: &Value) -> String {
    match field(input, "detail") {
        "completed" => "已完成".into(),
        "approved" => "已批准，封存核验通过".into(),
        "missing" => "工作不存在或记录损坏".into(),
        "invalid_work" => "前置工作记录损坏，恢复后将重新核对".into(),
        "stale" => format!("已换到 R{}，请重新选择", input["currentRev"]),
        "awaiting_approval" => "等待封存或重新批准".into(),
        "invalid_mission" => "委托记录缺失或损坏，等待恢复后复查".into(),
        "invalid_approval" => "批准、验收依据或委托交付无效".into(),
        "invalid_files" => "封存文件、复审原件或证据核验失败".into(),
        "unstable_files" => "核验期间文件持续变化，等待稳定后复查".into(),
        "invalid_attachment" => "外部成果核验失败，请检查登记原件、封存附件和 PEER.json".into(),
        "missing_lead" => "委托负责人身份缺失".into(),
        "blocked" | "waiting" => format!("未满足 · {}", status(field(input, "status"))),
        _ => "正在核对".into(),
    }
}

impl App {
    pub(super) fn edit_waits(&mut self, edit: Edit) -> anyhow::Result<()> {
        let w = self.cur.as_ref();
        anyhow::ensure!(
            w.is_none_or(|w| w.status == "queued" && w.mission.is_empty()),
            "只能为新工作或普通排队工作编辑前置"
        );
        match edit {
            Edit::Open => self.ops.waits = Some(Draft::open(w)),
            Edit::Cancel => self.ops.waits = None,
            Edit::Save => {
                if let (Some(w), Some(draft)) = (w, &self.ops.waits) {
                    let request = draft.request(w)?;
                    self.dispatch("schedule", request)?;
                    self.ops.waits = None;
                }
            }
            change => {
                if let Some(draft) = &mut self.ops.waits {
                    match change {
                        Edit::Search(s) => {
                            draft.search = s;
                            draft.extra = 0;
                        }
                        Edit::More => draft.extra += 6,
                        Edit::Add(id, rev) => draft.add(id, rev),
                        Edit::Remove(id) => draft.selected.retain(|target| target["id"] != id),
                        Edit::Clear => draft.selected.clear(),
                        _ => unreachable!(),
                    }
                }
            }
        }
        Ok(())
    }

    fn input_name(&self, item: &Value) -> String {
        let id = field(item, "id");
        let title = self
            .list
            .iter()
            .find(|v| v["id"] == id)
            .map_or("", |v| field(v, "title"));
        format!("R{}   {}   ·   {}", item["rev"], short(title, 24), id)
    }

    pub(super) fn wait_editor(&self, work: Option<&Work>) -> El<'_> {
        let mut out = column![label("前置工作", 16, INK)].spacing(7);
        if let Some(w) = work {
            let row = self.ops.board["queue"].as_array().and_then(|queue| {
                queue.iter().find(|e| {
                    e["id"] == w.id && e["rev"] == w.rev && e["schedule"] == json!(w.schedule)
                })
            });
            for (index, item) in w.schedule.targets().as_array().unwrap().iter().enumerate() {
                let state = row.map_or(&Value::Null, |v| &v["inputs"][index]);
                let ink = if state["ready"] == true { TEAL } else { RED };
                out = out.push(label(self.input_name(item), 14, INK)).push(label(
                    description(state),
                    13,
                    ink,
                ));
            }
        }
        let Some(draft) = &self.ops.waits else {
            return out
                .push(secondary(
                    if work.is_some() {
                        "调整前置"
                    } else {
                        "选择前置工作"
                    },
                    Msg::Waits(Edit::Open),
                ))
                .into();
        };
        let tip = if work.is_some() {
            "下方为草稿，保存前仍按原设置派发。如需阻止开工，请先暂缓本项。"
        } else {
            "普通工作随提交一起保存。所有指定轮次均满足后才会派发。"
        };
        out = out.push(label(tip, 13, BLUE)).push(
            row![
                label(format!("已选 {} 项", draft.selected.len()), 14, INK),
                space().width(Fill),
                secondary("清空", Msg::Waits(Edit::Clear))
            ]
            .align_y(Center),
        );
        for item in &draft.selected {
            let id = field(item, "id");
            let current = self.list.iter().find(|v| v["id"] == id);
            out = out.push(
                row![
                    label(self.input_name(item), 13, INK).width(Fill),
                    secondary("移除", Msg::Waits(Edit::Remove(id.to_owned())))
                ]
                .spacing(6)
                .align_y(Center),
            );
            if self.invalid_works.iter().any(|key| key == id) {
                out = out.push(label("前置工作记录损坏，恢复后请重新核对", 13, RED));
            } else if current.is_none_or(|v| v["rev"] != item["rev"]) {
                out = out.push(label("已换轮或工作不存在，请移除后重新选择", 13, RED));
            }
        }
        out = out.push(
            text_input("按标题或工作编号筛选，点击加入当前轮次", &draft.search)
                .on_input(|s| Msg::Waits(Edit::Search(s)))
                .padding(8),
        );
        let query = draft.search.trim().to_lowercase();
        let mut count = 0;
        for item in &self.list {
            let id = field(item, "id");
            if id == draft.owner
                || draft.selected.iter().any(|v| v["id"] == id)
                || !(id.contains(&query) || field(item, "title").to_lowercase().contains(&query))
            {
                continue;
            }
            let Some(rev) = item["rev"].as_u64() else {
                continue;
            };
            count += 1;
            if count > 6 + draft.extra {
                out = out.push(secondary("显示更多工作", Msg::Waits(Edit::More)));
                break;
            }
            out = out.push(
                btn(
                    format!(
                        "＋  {}   {}",
                        status(field(item, "status")),
                        self.input_name(item)
                    ),
                    Msg::Waits(Edit::Add(id.into(), rev)),
                    BG,
                    INK,
                )
                .width(Fill),
            );
        }
        if count == 0 {
            out = out.push(label("没有其他匹配的工作", 13, MUTED));
        }
        if work.is_some() {
            out = out.push(
                row![
                    action("保存前置", Msg::Waits(Edit::Save)),
                    secondary("取消编辑", Msg::Waits(Edit::Cancel))
                ]
                .spacing(8),
            );
        } else {
            out = out.push(secondary("取消选择并收起", Msg::Waits(Edit::Cancel)));
        }
        out.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_editor_preserves_pins_detects_concurrent_edits_and_can_clear() {
        let mut w = Work {
            id: "join".into(),
            status: "queued".into(),
            rev: 1,
            ..Work::default()
        };
        w.schedule.wait_for = "backend".into();
        w.schedule.wait_rev = 3;
        let mut draft = Draft::open(Some(&w));
        draft.add("join".into(), 1);
        draft.add("backend".into(), 4);
        draft.add("ui".into(), 2);
        let save = draft.request(&w).unwrap();
        assert_eq!(save["expectedWaits"], json!([{"id":"backend","rev":3}]));
        assert_eq!(
            save["waits"],
            json!([{"id":"backend","rev":3},{"id":"ui","rev":2}])
        );
        w.schedule.priority = 2;
        draft.selected.clear();
        assert_eq!(draft.request(&w).unwrap()["waits"], json!([]));
        w.schedule.wait_rev = 4;
        assert!(draft.request(&w).is_err());
    }

    #[test]
    fn damaged_work_is_distinct_from_a_new_revision_even_on_hold() {
        let row = json!({"blocked":"held","inputs":[
            {"ready":true,"detail":"completed"},
            {"ready":false,"currentRev":null,"detail":"invalid_work"}
        ]});
        assert!(needs_refresh(&row));
        assert!(needs_refresh(&json!({"blocked":"invalid_work"})));
        assert_eq!(description(&row["inputs"][0]), "已完成");
        assert!(description(&row["inputs"][1]).contains("工作记录损坏"));
    }

    #[test]
    fn mission_record_loss_and_recovery_are_visible_without_an_event() {
        let mut row = json!({"blocked":"held","inputs":[
            {"ready":true,"detail":"completed"},
            {"ready":false,"managed":true,"status":"queued","detail":"waiting"}
        ]});
        assert!(needs_refresh(&row));
        let waiting = description(&row["inputs"][1]);
        row["inputs"][1]["detail"] = json!("invalid_mission");
        assert!(needs_refresh(&row));
        assert_eq!(description(&row["inputs"][0]), "已完成");
        let error = description(&row["inputs"][1]);
        assert!(error.contains("委托记录缺失或损坏"));
        assert_ne!(error, waiting);
        row["inputs"][1]["detail"] = json!("waiting");
        assert_eq!(description(&row["inputs"][1]), waiting);
        assert!(needs_refresh(&json!({"managed":true,"blocked":"mission"})));
        assert!(needs_refresh(&json!({"blocked":"invalid_mission"})));
        assert!(!needs_refresh(&json!({"inputs":[{"detail":"waiting"}]})));
    }

    #[test]
    fn unstable_second_input_stays_visible_and_refreshes_while_held() {
        let row = json!({"blocked":"held","inputs":[
            {"ready":true,"detail":"completed"},
            {"ready":false,"detail":"unstable_files"}
        ]});
        assert!(needs_refresh(&row));
        assert!(description(&row["inputs"][1]).contains("持续变化"));
    }

    #[test]
    fn second_attachment_failure_stays_visible_and_refreshes_while_held() {
        let row = json!({"blocked":"held","inputs":[
            {"ready":true,"detail":"completed"},
            {"ready":false,"detail":"invalid_attachment"}
        ]});
        assert!(needs_refresh(&row));
        let text = description(&row["inputs"][1]);
        for part in ["登记原件", "封存附件", "PEER.json"] {
            assert!(text.contains(part));
        }
        assert_ne!(text, description(&json!({"detail":"approved"})));
    }

    #[test]
    fn new_work_draft_and_background_refresh_include_later_inputs() {
        let mut draft = Draft::open(None);
        draft.add("backend".into(), 1);
        draft.add("ui".into(), 4);
        let mut panel = operations::Panel {
            waits: Some(draft),
            ..Default::default()
        };
        let settings = panel.form_options().unwrap();
        panel.reset();
        assert!(panel.waits.is_none());
        panel.restore_form(settings);
        assert_eq!(panel.waits.unwrap().selected[1], json!({"id":"ui","rev":4}));
        let row =
            json!({"blocked":"held","inputs":[{"detail":"waiting"},{"detail":"invalid_files"}]});
        assert!(needs_refresh(&row));
        assert_ne!(
            description(&row["inputs"][1]),
            description(&row["inputs"][0])
        );
    }
}

//! Restoring a works row does not necessarily add an event. Keep cursor
//! polling cheap and occasionally re-read the full list off the UI thread.
use super::*;

impl App {
    pub(super) fn read_work(sid: &str) -> anyhow::Result<Work> {
        let work: Work = serde_json::from_value(call(&json!({"cmd":"get","id":sid}))?)?;
        anyhow::ensure!(work.id == sid && work.rev > 0, "工作编号或轮次不符");
        Ok(work)
    }

    pub(super) fn reset_board(&mut self) {
        self.board_reader.reset();
        self.ops.board = Value::Null;
        self.board_at = None;
    }

    pub(super) fn detach_work(&mut self) {
        if let Some(work) = &self.cur {
            if let Some(draft) = self.ops.waits.take() {
                self.saved_waits.insert(work.id.clone(), draft);
            }
            self.switch_work(None);
            self.notice = "原工作暂不可读，已保留草稿。恢复后请重新选择该工作。".into();
        }
    }

    fn apply_snapshot(&mut self, state: &Value, cursor: i64) -> bool {
        // A cache hit carries works:[] but no invalidWorks. It must not
        // replace either list. Ignore a delayed background snapshot too.
        let (Some(works), Some(invalid)) =
            (state["works"].as_array(), state["invalidWorks"].as_array())
        else {
            return false;
        };
        if state["cursor"] != cursor {
            return false;
        }
        let bad: Vec<String> = invalid
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let damage_changed = self.invalid_works != bad;
        let changed = damage_changed || &self.list != works;
        if damage_changed {
            self.invalid_works = bad;
            self.reset_board();
        }
        if changed {
            self.list.clone_from(works);
        }
        if let Some(w) = &self.cur
            && !works.iter().any(|entry| entry["id"] == w.id)
        {
            self.detach_work();
            return true;
        }
        changed
    }

    pub(super) fn refresh_list(&mut self, state: &Value, cursor: i64) -> bool {
        if cursor != self.last {
            self.state_reader.reset();
            self.state_at = Instant::now();
            return self.apply_snapshot(state, cursor);
        }
        if let Some(snapshot) = self.state_reader.poll() {
            self.state_at = Instant::now();
            if let Some(error) = snapshot["readError"].as_str() {
                self.notice = format!("工作列表读取失败，稍后重试。{error}");
            }
            return self.apply_snapshot(&snapshot, cursor);
        }
        if self.state_at.elapsed() >= Duration::from_secs(5)
            && (!self.list.is_empty() || !self.invalid_works.is_empty())
        {
            self.state_at = Instant::now();
            self.state_reader.request_state();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued() -> Work {
        Work {
            id: "B".into(),
            status: "queued".into(),
            rev: 1,
            ..Work::default()
        }
    }

    #[test]
    fn cache_hits_and_old_snapshots_preserve_both_lists_until_repair() {
        let mut app = App::initial();
        let broken = json!({"cursor":8,"works":[{"id":"A"}],"invalidWorks":["B"]});
        assert!(app.apply_snapshot(&broken, 8));
        assert!(!app.apply_snapshot(&json!({"cursor":8,"works":[]}), 8));
        assert!(!app.apply_snapshot(&json!({"cursor":7,"works":[],"invalidWorks":[]}), 8));
        assert_eq!(app.list[0]["id"], "A");
        assert_eq!(app.invalid_works, ["B"]);
        app.ops.board = json!({"queue":[{"blocked":"invalid_work"}]});
        let repaired = json!({"cursor":8,"works":[{"id":"B"},{"id":"A"}],"invalidWorks":[]});
        assert!(app.apply_snapshot(&repaired, 8));
        assert_eq!(app.list.len(), 2);
        assert!(app.invalid_works.is_empty() && app.ops.board.is_null());
    }

    #[test]
    fn unavailable_selection_does_not_replace_current_work() {
        let mut app = App::initial();
        app.cur = Some(queued());
        app.mission = json!({"id":"original"});
        app.input = text_editor::Content::with_text("未发送的内容");
        app.invalid_works.push("bad".into());
        assert!(app.select("bad".into()).is_err());
        assert_eq!(app.cur.as_ref().unwrap().id, "B");
        assert_eq!(app.mission["id"], "original");
        assert_eq!(app.input.text().trim(), "未发送的内容");
    }

    #[test]
    fn damaged_selection_keeps_its_own_drafts_and_drops_old_permissions() {
        let mut app = App::initial();
        app.input = text_editor::Content::with_text("新建草稿");
        app.ops.limit = "3".into();
        app.switch_work(Some(queued()));
        app.input = text_editor::Content::with_text("只属于 B");
        app.edit_waits(waits::Edit::Open).unwrap();
        app.edit_waits(waits::Edit::Add("A".into(), 2)).unwrap();
        app.ops.pending.push(json!({"id":"B"}));
        app.ops.candidate = json!({"ready":true});
        app.ops.board = json!({"queue":[{"id":"B","blocked":""}]});
        let broken = json!({"cursor":7,"works":[{"id":"A"}],"invalidWorks":["B"]});
        assert!(app.apply_snapshot(&broken, 7));
        assert!(app.cur.is_none());
        assert_eq!(app.input.text().trim(), "新建草稿");
        assert_eq!(app.ops.limit, "3");
        assert!(app.ops.pending.is_empty() && app.ops.candidate.is_null());
        assert!(app.ops.board.is_null() && app.ops.waits.is_none());
        let repaired = json!({"cursor":7,"works":[{"id":"A"},queued().brief()],"invalidWorks":[]});
        assert!(app.apply_snapshot(&repaired, 7));
        app.switch_work(Some(queued()));
        assert_eq!(app.input.text().trim(), "只属于 B");
        assert_eq!(app.ops.waits.as_ref().unwrap().selected[0]["id"], "A");
        app.detach_work();
        app.switch_work(Some(Work { rev: 2, ..queued() }));
        assert!(app.ops.waits.is_none());
    }
}

use super::*;
mod behavior;
mod field;
mod isolation;

struct Run {
    home: PathBuf,
}
impl Run {
    fn new() -> Self {
        let home = std::env::temp_dir().join(
            format!(
                "NEXT原生-{}-{}-{:?}",
                std::process::id(),
                now(),
                std::thread::current().id()
            )
            .replace(['(', ')'], ""),
        );
        init(&home, None).unwrap();
        let r = Self { home };
        r.do_it(json!({"op":"identity","id":"worker","version":"v1","prompt":"不可变身份"}));
        for s in ["A", "B", "C", "D"] {
            r.do_it(json!({"op":"create_session","id":s,"identity":"worker"}));
            r.do_it(json!({"op":"activate","session":s}));
        }
        for scope in ["game", "other"] {
            r.do_it(json!({"op":"scope","id":scope,"goal":"桌面回放","constraints":"离线","ceiling":RIGHTS,
                "files":[format!("{scope}.txt")],"tests":[{"path":format!("{scope}.txt"),"check":"contains","value":"checked"}]}));
            for s in ["A", "B", "C", "D"] {
                r.do_it(
                    json!({"op":"assign","session":s,"scope":scope,"brief":format!("{s}-{scope}")}),
                );
                if s != "D" {
                    r.do_it(json!({"op":"grant","id":format!("{s}-{scope}"),"session":s,"scope":scope,"rights":RIGHTS}));
                }
            }
        }
        r
    }
    fn board(&self) -> Board {
        load(&self.home).unwrap()
    }
    fn do_it(&self, cmd: V) -> V {
        batch(&self.home, USER, &[cmd]).unwrap().remove(0)["result"].clone()
    }
    fn fail(&self, cmd: V) {
        let seq = self.board().seq();
        assert!(batch(&self.home, USER, &[cmd]).is_err());
        assert_eq!(self.board().seq(), seq)
    }
    fn post(&self, id: &str, kind: &str) -> V {
        self.do_it(json!({"op":"post","session":"A","scope":"game","kind":kind,"id":id,"text":format!("材料-{id}")}))
    }
    fn context(&self, s: &str) -> V {
        self.board()
            .assemble(&self.home, s, "game", 8192, &[])
            .unwrap()
    }
    fn link(&self) {
        self.do_it(json!({"op":"connect","scope":"game","from":"A","to":"B","id":"ab","kinds":["fact","plan"],"history":true,"wake":true,"mode":"now"}));
    }
    fn start(&self, id: &str, s: &str) {
        self.do_it(json!({"op":"start","id":id,"session":s,"scope":"game"}));
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if self.home.parent() == Some(std::env::temp_dir().as_path())
            && self
                .home
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("NEXT原生-")
        {
            let _ = fs::remove_dir_all(&self.home);
        }
    }
}
fn ids(c: &V) -> Vec<String> {
    c["included"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().into())
        .collect()
}
#[test]
fn late_join_identity_and_wake() {
    let r = Run::new();
    r.post("one", "plan");
    r.post("hidden", "question");
    r.do_it(json!({"op":"suspend","session":"B"}));
    r.link();
    assert!(r.board().sessions["B"].active);
    assert_eq!(ids(&r.context("B")), ["one"]);
    r.fail(json!({"op":"identity","id":"worker","prompt":"改写","version":"v2"}));
    r.fail(json!({"op":"create_session","id":"B","identity":"worker"}));
    assert_eq!(r.context("B")["instructions"], "不可变身份");
}
#[test]
fn handoff_is_local_and_preserves_selected_inputs() {
    let r = Run::new();
    r.post("research", "fact");
    r.post("draft", "plan");
    r.start("f", "A");
    r.do_it(json!({"op":"handoff","scope":"game","from":"A","to":"B","items":["research"]}));
    assert!(r.board().active_ticket("f").is_err());
    assert_eq!(ids(&r.context("B")), ["research"]);
    assert!(r.board().right("A", "other", "request").is_ok());
    assert!(r.board().right("A", "game", "request").is_err());
    r.fail(json!({"op":"start","id":"unsafe","session":"A","scope":"game"}));
    r.do_it(json!({"op":"finish","ticket":"f","id":"late","text":"旧计划不再有效，索引可用"}));
    assert!(!ids(&r.context("B")).contains(&"late".into()));
    r.do_it(json!({"op":"salvage","from":"late","id":"reused","session":"B","sha256":hash("旧计划不再有效，索引可用"),"excerpt":"索引可用"}));
    assert_eq!(
        r.board().read_item(&r.home, "B", "game", "reused").unwrap()["text"],
        "索引可用"
    );
}
#[test]
fn join_two_sources_without_cross_read() {
    let r = Run::new();
    r.post("from-a", "fact");
    r.do_it(json!({"op":"post","id":"from-b","session":"B","scope":"game","kind":"fact","text":"独立结论"}));
    for s in ["A", "B"] {
        r.do_it(json!({"op":"subscribe","id":s,"from":s,"to":"C","scope":"game","kinds":["fact"],"history":true}));
    }
    assert_eq!(ids(&r.context("C")).len(), 2);
    assert_eq!(ids(&r.context("B")), ["from-b"]);
    assert_eq!(ids(&r.context("A")), ["from-a"]);
}
#[test]
fn scoped_context_and_explicit_pull() {
    let r = Run::new();
    r.post("game-only", "fact");
    r.do_it(json!({"op":"post","scope":"other","session":"A","kind":"source","id":"p","text":"项目样本".repeat(230)}));
    let b = r.board();
    assert_eq!(ids(&r.context("A")), ["game-only"]);
    let c = b.assemble(&r.home, "A", "other", 8192, &[]).unwrap();
    assert_eq!(c["references"][0]["id"], "p");
    assert_eq!(
        ids(&b
            .assemble(&r.home, "A", "other", 8192, &["p".into()])
            .unwrap()),
        ["p"]
    );
    assert!(
        b.assemble(&r.home, "A", "other", 256, &["p".into()])
            .is_err()
    );
}
#[test]
fn false_alarm_and_redirect_do_not_stop_other_modules() {
    let r = Run::new();
    r.start("old", "A");
    r.do_it(json!({"op":"post","kind":"risk","id":"risk","scope":"game","session":"B","text":"可能越界"}));
    r.fail(json!({"op":"start","action":"write","scope":"game","session":"A","id":"blocked"}));
    r.do_it(json!({"op":"start","action":"inspect","scope":"game","session":"A","id":"check"}));
    r.do_it(json!({"op":"start","action":"write","scope":"other","session":"A","id":"ok"}));
    r.do_it(json!({"op":"restrict","gate":"open","scope":"game","revision":2}));
    r.start("new", "A");
    assert!(r.board().active_ticket("old").is_err());
    assert!(r.board().active_ticket("ok").is_ok());
    r.fail(json!({"op":"redirect","scope":"game","revision":2,"constraints":"错误修订"}));
    r.do_it(json!({"op":"redirect","scope":"game","revision":3,"constraints":"仅处理录像"}));
    assert_eq!(r.context("A")["header"]["constraints"], "离线");
    assert_eq!(r.context("A")["header"]["directive"], "仅处理录像");
}
#[test]
fn revoke_removes_derived_material_and_inflight_permission() {
    let r = Run::new();
    r.link();
    r.post("doc", "fact");
    r.do_it(json!({"op":"compress","scope":"game","session":"B","id":"summary","deps":["doc"]}));
    r.start("old", "B");
    assert_eq!(ids(&r.context("B")).len(), 2);
    r.do_it(json!({"op":"disconnect","id":"ab"}));
    let b = r.board();
    assert!(b.active_ticket("old").is_err());
    assert!(ids(&r.context("B")).is_empty());
    assert!(!b.valid_item("summary"));
    assert!(b.read_item(&r.home, "B", "game", "doc").is_err());
    assert!(r.do_it(json!({"op":"finish","ticket":"old","id":"old-result","text":"不应再送达"}))["late"].as_bool().unwrap());
    assert!(ids(&r.context("B")).is_empty());
}
#[test]
fn mailbox_claim_is_durable_and_at_most_once() {
    let r = Run::new();
    r.link();
    r.do_it(json!({"op":"watch","id":"ab","limit":1,"prompt":"check"}));
    r.post("initial", "plan");
    let job = r.board().due()[0].clone();
    let mid = job["trigger"].as_str();
    transaction(&r.home, |b| {
        b.reserve(
            &r.home,
            Request {
                ticket: "f",
                who: "B",
                scope: "game",
                budget: 8192,
                pull: &["initial".into()],
                prompt: "check",
                trigger: mid,
            },
        )
    })
    .unwrap();
    assert!(
        transaction(&r.home, |b| b.reserve(
            &r.home,
            Request {
                ticket: "g",
                who: "B",
                scope: "game",
                budget: 8192,
                pull: &[],
                prompt: "check",
                trigger: mid
            }
        ))
        .is_err()
    );
    r.do_it(json!({"op":"recover","id":"f"}));
    r.post("second", "plan");
    let b = r.board();
    assert!(b.due().is_empty());
    assert_eq!(b.flights["f"].status, "unknown");
    assert_eq!(b.mail.len(), 2);
    assert_eq!(b.sessions["B"].identity, "worker");
    assert!(b.grant_ok("B-game"));
}
#[test]
fn revoke_parent_revokes_every_descendant() {
    let r = Run::new();
    let command = json!({"op":"delegate","scope":"game","session":"D","id":"delegated","parent":"A-game","rights":["read","request","delegate"]});
    batch(&r.home, "A", &[command]).unwrap();
    let child = json!({"op":"delegate","scope":"game","session":"C","id":"child","parent":"delegated","rights":["write"]});
    assert!(batch(&r.home, "D", std::slice::from_ref(&child)).is_err());
    let mut good = child;
    good["rights"] = json!(["read"]);
    batch(&r.home, "D", &[good]).unwrap();
    r.do_it(json!({"op":"revoke","id":"A-game"}));
    let b = r.board();
    assert!(!b.grant_ok("delegated") && !b.grant_ok("child") && b.grant_ok("C-game"));
}
#[test]
fn replay_and_atomic_rollback() {
    let r = Run::new();
    let op = json!({"op":"suspend","session":"B","key":"repeat"});
    let x = r.do_it(op.clone());
    let n = r.board().seq();
    assert_eq!(r.do_it(op), x);
    assert_eq!(r.board().seq(), n);
    r.fail(json!({"op":"suspend","session":"C","key":"repeat"}));
    assert!(
        batch(
            &r.home,
            USER,
            &[
                json!({"op":"resume","session":"B"}),
                json!({"op":"invalid"})
            ]
        )
        .is_err()
    );
    assert!(!r.board().sessions["B"].active);
}
#[test]
fn damaged_snapshot_does_not_silently_restart() {
    let r = Run::new();
    let path = r.home.join("board.nx");
    let mut data = fs::read(&path).unwrap();
    data.pop();
    fs::write(&path, &data).unwrap();
    assert!(load(&r.home).is_err());
}
#[test]
fn independent_writers_cannot_overwrite_each_other() {
    let r = Run::new();
    std::thread::scope(|s| {
        for i in 0..16 {
            let r = &r;
            s.spawn(move || r.post(&format!("parallel{i}"), "fact"));
        }
    });
    assert_eq!(r.board().items.len(), 16);
}

use super::*;
fn split(r: &Run) {
    let b = r.board();
    let state = serde_json::to_vec(&b).unwrap();
    pages::publish(&r.home, b, None, false).unwrap();
    assert_eq!(serde_json::to_vec(&r.board()).unwrap(), state);
}
fn req<'a>(ticket: &'a str) -> Request<'a> {
    Request {
        ticket,
        scope: "game",
        who: "A",
        budget: 16384,
        pull: &[],
        prompt: "继续",
        trigger: None,
    }
}
#[test]
fn pages_are_selective_checked_and_crash_consistent() {
    let r = Run::new();
    r.post("past", "fact");
    split(&r);
    let before = r.board().state();
    let path = r.home.join("pages.nx");
    File::options()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"uncommitted")
        .unwrap();
    assert_eq!(r.board().state(), before);
    r.post("more", "fact");
    let b = r.board();
    assert_eq!(
        context(&r.home, "A", "game", 8192, &[]).unwrap(),
        r.context("A")
    );
    checkpoint(&r.home).unwrap();
    assert_eq!(r.board().state(), b.state());
    let p = fs::read_dir(&r.home)
        .unwrap()
        .flatten()
        .map(|x| x.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pages-")
        })
        .unwrap();
    let mut raw = fs::read(&p).unwrap();
    *raw.last_mut().unwrap() ^= 1;
    fs::write(p, raw).unwrap();
    assert!(load(&r.home).is_err());
    assert!(context(&r.home, "A", "other", 8192, &[]).is_err());
    assert!(context(&r.home, "A", "game", 8192, &[]).is_ok());
    assert!(checkpoint(&r.home).is_err());
}
#[test]
fn connected_pages_and_revocations_are_visible_together() {
    let r = Run::new();
    split(&r);
    r.do_it(json!({"op":"connect","id":"bridge","from":"A","to":"B","scope":"game","dest":"other","kinds":["fact"],"history":true}));
    r.post("shared", "fact");
    let get = || context(&r.home, "B", "other", 8192, &[]).unwrap();
    assert_eq!(ids(&get()), ["shared"]);
    r.do_it(json!({"op":"start","session":"B","scope":"other","id":"running"}));
    r.do_it(json!({"op":"disconnect","id":"bridge"}));
    assert!(ids(&get()).is_empty());
    let late=commit_reply(&r.home,"other","running",&json!({"text":"stale","calls":[{"id":"old","command":{"op":"post","kind":"fact","id":"bad","text":"should not escape"}}]})).unwrap();
    assert_eq!(late["late"], true);
    assert!(!r.board().items.contains_key("bad"));
}
#[test]
fn snapshot_replacement_and_cross_scope_uniqueness() {
    let r = Run::new();
    r.post("one", "fact");
    r.start("global", "A");
    split(&r);
    r.fail(json!({"op":"post","session":"A","scope":"other","kind":"fact","id":"one","text":"unrelated"}));
    r.fail(json!({"op":"start","session":"B","scope":"other","id":"global"}));
    let path = r.home.join("board.nx");
    let prior = fs::read(&path).unwrap();
    r.post("two", "fact");
    let replacement = r.home.join("external");
    fs::write(&replacement, prior).unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(!r.board().items.contains_key("two"));
    let mut bytes = fs::read(&path).unwrap();
    bytes[9] ^= 1;
    fs::write(path, bytes).unwrap();
    assert!(load(&r.home).is_err());
}
#[test]
fn failure_states_cannot_spend_twice_or_replay() {
    let r = Run::new();
    split(&r);
    let seq = r.board().seq;
    assert!(reserve_checked::<()>(&r.home, req("bad"), |_| bail!("wire budget")).is_err());
    assert_eq!(r.board().seq, seq);
    for (k, phase, quota) in [
        ("first", "connect_failed", 0),
        ("next", "not_sent", 0),
        ("unsure", "unknown", 1),
        ("tail", "received_unapplied", 2),
    ] {
        reserve_checked(&r.home, req(k), Ok).unwrap();
        transport_failure(&r.home, "game", k, phase, 2).unwrap();
        let b = r.board();
        assert_eq!(b.areas["game"].used, quota);
        assert_eq!(b.flights[k].status, phase);
        assert!(transport_failure(&r.home, "game", k, phase, 2).is_err());
        assert!(commit_reply(&r.home, "game", k, &json!({"text":"again","calls":[]})).is_err());
    }
}
#[test]
fn large_reads_reach_the_next_request_with_pinned_versions() {
    let r = Run::new();
    let data = "文🦀".repeat(3200);
    r.do_it(json!({"op":"propose","scope":"game","session":"A","id":"big","path":"game.txt","base":"new","text":data}));
    split(&r);
    reserve_checked(&r.home, req("a"), Ok).unwrap();
    let calls = (0..3)
        .map(|i| json!({"id":i.to_string(),"command":{"op":"read_item","id":"big"}}))
        .collect::<Vec<_>>();
    let done = commit_reply(&r.home, "game", "a", &json!({"text":"","calls":calls})).unwrap();
    let page = &done["tools"][0]["result"];
    assert_eq!(
        r.board().flights["a"].manifest["toolsAccess"]["read"],
        json!(["big"])
    );
    assert!(page["nextOffset"].as_u64().unwrap() <= 2730);
    let next = reserve_checked(&r.home, req("b"), Ok).unwrap();
    let carry = next["included"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "result-a")
        .unwrap();
    let answer: V = serde_json::from_str(carry["text"].as_str().unwrap()).unwrap();
    assert_eq!(answer["tools"], done["tools"]);
    let cmd =
        json!({"op":"read_item","id":"big","offset":page["nextOffset"],"sha256":page["sha256"]});
    let again = r.board().invoke(&r.home, "b", cmd).unwrap();
    assert_eq!(again["offset"], page["nextOffset"]);
}
#[test]
fn catalog_is_authorized_and_previous_receipts_are_recoverable() {
    let r = Run::new();
    for n in 0..5 {
        let key = format!("q{n}");
        reserve_checked(&r.home, req(&key), Ok).unwrap();
        let reply = json!({"text":"","calls":[{"id":"call","command":{"op":"propose","id":format!("v{n}"),"path":"game.txt","base":"new","text":"checked"}}]});
        commit_reply(&r.home, "game", &key, &reply).unwrap();
    }
    let packet = reserve_checked(&r.home, req("pending"), Ok).unwrap();
    assert_eq!(packet["olderVersions"]["count"], 1);
    let mut pinned = r.board();
    let only = vec!["v0".to_string()];
    pinned
        .execute(&r.home, USER, &json!({"op":"abort","id":"pending"}))
        .unwrap();
    let selected = pinned
        .reserve(
            &r.home,
            Request {
                pull: &only,
                ..req("pinned")
            },
        )
        .unwrap();
    assert!(ids(&selected).contains(&"v0".to_owned()));
    assert_eq!(ids(&packet), ["result-q4"]);
    assert_eq!(packet["priorProposals"].as_array().unwrap().len(), 4);
    let mut b = r.board();
    assert!(b.read_item(&r.home, "A", "game", "result-q0").is_ok());
    let page = b
        .invoke(&r.home, "pending", json!({"op":"catalog","bytes":250}))
        .unwrap();
    assert_eq!(page["after"], "v0");
    assert_eq!(
        b.flights["pending"].manifest["toolsAccess"]["catalog"],
        json!(["v0"])
    );
    let page2 = b
        .invoke(
            &r.home,
            "pending",
            json!({"op":"catalog","after":page["after"],"through":page["through"]}),
        )
        .unwrap();
    assert_eq!(page2["entries"].as_array().unwrap().len(), 4);
    r.start("b", "B");
    let list = || {
        r.board()
            .invoke(&r.home, "b", json!({"op":"catalog"}))
            .unwrap()["entries"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(list(), 0);
    r.do_it(json!({"op":"connect","scope":"game","from":"A","to":"B","id":"ab","kinds":["artifact"],"history":true}));
    assert_eq!(list(), 5);
    r.do_it(json!({"op":"disconnect","id":"ab"}));
    assert_eq!(list(), 0);
}

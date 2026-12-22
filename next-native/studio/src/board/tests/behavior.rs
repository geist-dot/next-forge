use super::*;
#[test]
fn file_catalog_cannot_reopen_a_revoked_route() {
    let r = Run::new();
    r.do_it(json!({"op":"propose","id":"file","session":"A","scope":"game","text":"checked","path":"game.txt","base":"new"}));
    r.do_it(
        json!({"op":"adopt","session":"A","scope":"game","id":"file","sha256":hash("checked")}),
    );
    r.do_it(
        json!({"op":"share_context","id":"ab","from":"A","to":"B","scope":"game","items":["file"]}),
    );
    r.start("f", "B");
    let output=transaction(&r.home,|b|b.record(&r.home,"f",&json!({"text":"","calls":[{"id":"read","command":{"op":"read_file","path":"game.txt"}}]}))).unwrap();
    assert_eq!(output["tools"][0]["result"]["text"], "checked");
    r.do_it(json!({"op":"disconnect","id":"ab"}));
    let b = r.board();
    let packet = b.packet(&r.home, "B", "game", 8192, &[]).unwrap();
    for key in ["fileCatalog", "priorProposals", "included", "references"] {
        assert_eq!(packet[key], json!([]));
    }
    r.start("g", "B");
    assert!(
        r.board()
            .invoke(&r.home, "g", json!({"op":"read_file","path":"game.txt"}))
            .is_err()
    );
}

#[test]
fn grant_refresh_does_not_reactivate_an_old_link() {
    let r = Run::new();
    r.link();
    r.post("doc", "fact");
    r.start("f", "B");
    r.do_it(json!({"op":"revoke","id":"B-game"}));
    r.do_it(json!({"op":"grant","id":"brandnew","scope":"game","session":"B","rights":RIGHTS}));
    assert!(r.board().active_ticket("f").is_err());
    assert!(ids(&r.context("B")).is_empty());
    assert!(!r.board().links["ab"].enabled);
}
#[test]
fn failed_batch_records_a_repairable_receipt_and_no_effect() {
    let r = Run::new();
    r.start("f", "A");
    let answer = json!({"text":"","calls":[
        {"id":"a","command":{"op":"propose","path":"game.txt","base":"new","id":"p","text":"checked"}},
        {"id":"b","command":{"op":"revoke","id":"A-other"}}]});
    let out = transaction(&r.home, |b| b.record(&r.home, "f", &answer)).unwrap();
    assert_eq!(out["tools"][0]["rolledBack"], true);
    assert!(r.board().grant_ok("A-other"));
    assert!(!r.board().items.contains_key("p"));
    assert_eq!(r.board().flights["f"].status, "completed");
    assert!(
        r.context("A")["included"][0]["text"]
            .as_str()
            .unwrap()
            .contains("rolledBack")
    );
}
#[test]
fn only_late_evidence_can_be_reused_after_redirect() {
    let r = Run::new();
    r.start("f", "A");
    r.do_it(json!({"op":"redirect","scope":"game","constraints":"优先本地"}));
    let answer = json!({"text":"","calls":[
        {"id":"a","command":{"op":"propose","path":"game.txt","base":"new","id":"p","text":"discard first line; keep this index"}}]});
    let out = transaction(&r.home, |b| b.record(&r.home, "f", &answer)).unwrap();
    assert_eq!(out["late"], true);
    assert!(!r.board().items.contains_key("p"));
    assert!(ids(&r.context("A")).is_empty());
    let evidence = r.board().quarantined(&r.home, "result-f").unwrap();
    r.do_it(json!({"op":"salvage","id":"reused","from":"result-f","sha256":evidence["sha256"],"excerpt":"keep this index","session":"B"}));
    assert_eq!(ids(&r.context("B")), ["reused"]);
    r.fail(json!({"op":"salvage","id":"bad","from":"result-f","sha256":evidence["sha256"],"excerpt":"a new claim","session":"B"}));
}
#[test]
fn direct_receipts_require_authorized_evidence() {
    let r = Run::new();
    r.link();
    r.post("d", "fact");
    let execute = json!({"op":"ack","message":"ab/d","stage":"executed","evidence":"proof"});
    r.fail(execute.clone());
    for stage in ["read", "understood", "adopted"] {
        batch(
            &r.home,
            "B",
            &[json!({"op":"ack","message":"ab/d","stage":stage})],
        )
        .unwrap();
    }
    r.fail(execute.clone());
    r.do_it(json!({"op":"post","scope":"game","session":"B","id":"proof","text":"已复核","kind":"fact","deps":["d"]}));
    batch(&r.home, "B", &[execute]).unwrap();
    assert!(r.board().mail["ab/d"].states.contains_key("executed"));
}
#[test]
fn conflicts_are_visible_and_priority_does_not_grant_control() {
    let r = Run::new();
    for (author, rank) in [("A", 5), ("B", 1)] {
        r.do_it(json!({"op":"post","kind":"decision","id":author,"topic":"design","session":author,"scope":"game","text":author}));
        r.do_it(json!({"op":"connect","from":author,"to":"C","kinds":["decision"],"id":author,"history":true,"priority":rank,"scope":"game"}));
    }
    let packet = r.context("C");
    assert_eq!(packet["decisionConflicts"]["design"], json!(["A", "B"]));
    assert_eq!(ids(&packet), ["A", "B"]);
    r.do_it(json!({"op":"disconnect","id":"A"}));
    assert_eq!(r.context("C")["decisionConflicts"], json!({}));
}
#[test]
fn case_and_directory_aliases_are_rejected() {
    let r = Run::new();
    for paths in [
        json!(["A.txt", "a.txt"]),
        json!(["b", "b/c"]),
        json!(["GAME.TXT"]),
        json!(["../file"]),
    ] {
        r.fail(json!({"op":"scope","id":"extra","goal":"check","files":paths,"ceiling":RIGHTS}));
    }
}
#[test]
fn repeated_payload_is_not_sent_twice() {
    let r = Run::new();
    for id in ["f1", "f2"] {
        r.do_it(json!({"op":"post","kind":"fact","id":id,"scope":"game","session":"A","text":"shared bytes"}));
    }
    let packet = r.context("A");
    assert_eq!(ids(&packet), ["f2"]);
    assert_eq!(packet["omitted"][0]["why"], "duplicate");
    assert_eq!(r.board().items["f1"].data, r.board().items["f2"].data);
}

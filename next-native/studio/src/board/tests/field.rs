use super::*;

#[test]
fn pins_fail_closed_when_revoked_or_too_large() {
    let r = Run::new();
    r.post("api", "fact");
    r.link();
    r.do_it(
        json!({"op":"assign","scope":"game","session":"B","brief":"implement","required":["api"]}),
    );
    assert_eq!(ids(&r.context("B")), ["api"]);
    assert!(r.board().assemble(&r.home, "B", "game", 550, &[]).is_err());
    r.start("f", "B");
    r.do_it(json!({"op":"disconnect","id":"ab"}));
    let b = r.board();
    assert!(b.active_ticket("f").is_err());
    assert!(b.assemble(&r.home, "B", "game", 8192, &[]).is_err());
    r.fail(json!({"op":"start","id":"bad","session":"B","scope":"game"}));
    assert_eq!(r.board().areas["game"].used, 1);
    assert!(
        batch(
            &r.home,
            "B",
            &[json!({"op":"assign","scope":"game","session":"B","brief":"bypass","required":[]})]
        )
        .is_err()
    );
    r.do_it(json!({"op":"assign","scope":"game","session":"B","brief":"new task","required":[]}));
    assert!(ids(&r.context("B")).is_empty());
}
#[test]
fn current_prompt_is_once_and_history_is_queryable() {
    let r = Run::new();
    for ticket in ["f", "g"] {
        let pkt = transaction(&r.home, |b| {
            b.reserve(
                &r.home,
                Request {
                    ticket,
                    who: "A",
                    scope: "game",
                    budget: 8192,
                    pull: &[],
                    prompt: "check once",
                    trigger: None,
                },
            )
        })
        .unwrap();
        assert_eq!(pkt["user"], "check once");
        assert!(!ids(&pkt).contains(&"input-f".to_string()));
        if ticket == "g" {
            assert_eq!(
                r.board().flights["g"].manifest["omitted"][0]["why"],
                "current_prompt"
            )
        }
        r.do_it(json!({"op":"finish","ticket":ticket,"id":format!("result-{ticket}"),"text":"ok"}));
    }
    assert_eq!(
        r.board()
            .read_item(&r.home, "A", "game", "input-f")
            .unwrap()["text"],
        "check once"
    );
}
#[test]
fn batch_observer_bounds_retry_and_partial_records() {
    let r = Run::new();
    let mut h = crate::observe::Observer::default();
    let frame = |k: &str, n: u64| {
        let mut b = vec![8 + k.len() as u8];
        b.extend(n.to_le_bytes());
        b.extend(k.as_bytes());
        b
    };
    fs::write(r.home.join("t-a.nxl"), vec![1; 33]).unwrap();
    fs::write(r.home.join("t-b.nxl"), vec![2; 9000]).unwrap();
    let input = [frame("t-a", 0), frame("t-b", 0)].concat();
    let a = h.pages(&r.home, &input).unwrap();
    assert_eq!(a.len(), 4 + 32 + 4 + 8192);
    assert_eq!(h.pages(&r.home, &input).unwrap(), a);
    assert_eq!(h.pages(&r.home, &frame("t-a", 1)).unwrap(), [0; 4]);
    assert!(h.pages(&r.home, &frame("t-../x", 0)).is_err());
    assert!(
        h.pages(&r.home, &[frame("t-b", 0), frame("t-b", 1)].concat())
            .is_err()
    );
    assert!(h.pages(&r.home, &frame("t-b", u64::MAX)).is_err());
    assert!(h.pages(&r.home, &[0]).is_err());
}

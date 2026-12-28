//! Same transaction paths as local JSON Lines, without the engine wake-up.
use super::tests::{assert_unclaimed, database, job};
use super::*;

mod approvals;
mod churn;
mod evidence;

pub(super) use churn::{after_scan, during_scan};

fn isolated_store() -> Result<Connection> {
    let dir = env::temp_dir().join(id());
    TEST_ROOT.set(Some(dir));
    init()?;
    store::db()
}

fn configure_join(c: &Connection, child: &str, a: &Work, b: &Work) -> Result<()> {
    let mut w = job(child, 0, 2);
    configure(
        c,
        &mut w,
        &json!({"waits":[{"id":a.id,"rev":a.rev},{"id":b.id,"rev":b.rev}]}),
        true,
    )?;
    store::save(c, &mut w)
}

fn entry(c: &Connection, id: &str) -> Result<Value> {
    Ok(board(c)?["queue"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == id)
        .unwrap()
        .clone())
}

#[test]
fn protocol_edits_are_atomic_and_detect_a_cycle_off_the_first_branch() -> Result<()> {
    let c = isolated_store()?;
    for key in ["common", "left", "right", "join"] {
        store::save(&c, &mut job(key, 1, 0))?;
    }
    let a = json!({"id":"left","rev":1});
    let b = json!({"id":"right","rev":1});
    let base = json!({"id":"common","rev":1});
    let joined = json!({"id":"join","rev":1});
    for name in ["left", "right"] {
        store::apply(
            &json!({"cmd":"schedule","id":name,"rev":1,"op":id(),"waitFor":"common","waitRev":1}),
        )?;
    }
    let edit = json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waits":[a,b]});
    let receipt = store::apply(&edit)?;
    assert_eq!(store::apply(&edit)?, receipt);
    store::apply(
        &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"held":true,"group":"x","priority":2}),
    )?;
    let before = store::load(&c, "join")?;
    assert_eq!(before.schedule.targets(), edit["waits"]);
    let child = store::apply(&json!({"cmd":"new","mode":"lab","prompt":"leaf","op":id(),
        "waits":[base,joined]}))?;
    let seq = || c.query_row("SELECT max(seq) FROM events", [], |r| r.get::<_, i64>(0));
    let previous_seq = seq()?;
    for bad in [
        json!({"waits":null}),
        json!({"waits":{}}),
        json!({"waits":[a,a]}),
        json!({"waits":[a,joined]}),
        json!({"waits":[a,{"id":"missing","rev":1}]}),
        json!({"waits":[a,{"id":"right","rev":2}]}),
        json!({"waits":[a,{"id":"right","rev":0}]}),
        json!({"waits":[a,{"id":"right","rev":"1"}]}),
        json!({"waits":[a,{"id":"right"}]}),
        json!({"waits":[a,{"id":"","rev":1}]}),
        json!({"waits":[["right",1]]}),
        json!({"waits":[a,{"id":"right","rev":1,"requiresRelease":false}]}),
        json!({"waits":[a,b],"waitFor":"left","waitRev":1}),
        json!({"waitRev":1}),
        json!({"expectedWaits":[a],"waits":[]}),
    ] {
        let mut q =
            json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"held":false,"priority":-2});
        q.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert!(store::apply(&q).is_err(), "{q}");
        assert!(call(&json!({"cmd":"receipt","op":q["op"]})).is_err());
        assert_eq!(json!(store::load(&c, "join")?), json!(before));
        assert_eq!(seq()?, previous_seq);
    }
    // right -> leaf -> join -> right uses the second branch at each level.
    let cycle = json!({"cmd":"schedule","id":"right","rev":1,"op":id(),
        "waits":[base,{"id":child["id"],"rev":1}]});
    assert!(
        store::apply(&cycle)
            .unwrap_err()
            .to_string()
            .contains("循环")
    );
    assert_eq!(seq()?, previous_seq);
    store::apply(&json!({"cmd":"schedule","id":"join","rev":1,"op":id(),
        "waits":[b,base],"expectedWaits":[a,b]}))?;
    assert_eq!(
        store::load(&c, "join")?.schedule.targets(),
        json!([b, base])
    );
    store::apply(&json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waits":[]}))?;
    assert_eq!(store::load(&c, "join")?.schedule.targets(), json!([]));
    for key in ["left", ""] {
        store::apply(
            &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waitFor":key,"waitRev":1}),
        )?;
        assert_eq!(store::load(&c, "join")?.schedule.wait_for, key);
    }
    assert_eq!(
        store::load(&c, "join")?.schedule.ticket,
        before.schedule.ticket
    );
    let count = store::all(&c)?.len();
    let bad_new = json!({"cmd":"new","mode":"lab","prompt":"reject","op":id(),
        "releaseRules":{"criteria":["check"]},"waits":[a,{"id":"missing","rev":1}]});
    assert!(store::apply(&bad_new).is_err());
    assert_eq!(store::all(&c)?.len(), count);
    assert_eq!(
        c.query_row("SELECT count(*) FROM release_contracts", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn queued_inputs_in_either_order_and_a_stale_second_revision() -> Result<()> {
    for first in 0..2 {
        let mut c = database()?;
        let mut upstream = [job("api", 1, 0), job("ui", 2, 0)];
        upstream[1].rev = 4;
        for w in &mut upstream {
            w.schedule.held = true;
            store::save(&c, w)?;
        }
        configure_join(&c, "join", &upstream[0], &upstream[1])?;
        assert!(engine::next_on(&mut c)?.is_none());
        upstream[first].status = "done".into();
        store::save(&c, &mut upstream[first])?;
        let view = entry(&c, "join")?;
        assert_eq!(view["inputs"][first]["ready"], true);
        assert_eq!(view["inputs"][1 - first]["detail"], "waiting");
        assert!(engine::next_on(&mut c)?.is_none());
        upstream[1 - first].status = "released".into();
        store::save(&c, &mut upstream[1 - first])?;
        let selection = preflight(&c)?.unwrap();
        upstream[1].rev += 1;
        store::save(&c, &mut upstream[1])?;
        assert!(store::tx_on(&mut c, |db| selection.confirm(db))?.is_none());
        let view = entry(&c, "join")?;
        assert_eq!(view["inputs"][1]["detail"], "stale");
        assert_eq!(view["inputs"][1]["rev"], 4);
        assert_eq!(view["inputs"][1]["currentRev"], 5);
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, "join")?;
        store::apply_inside(
            &c,
            &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),
            "waits":[{"id":"api","rev":1},{"id":"ui","rev":5}]}),
            None,
            None,
        )?;
        let claimed = engine::next_on(&mut c)?.unwrap();
        assert_eq!(claimed.id, "join");
        assert!(claimed.approved_inputs.is_empty());
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn legacy_replacement_cannot_drop_waits_but_explicit_single_and_clear_work() -> Result<()> {
    let mut c = isolated_store()?;
    let mut a = job("a", 1, 0);
    let mut b = job("b", 2, 0);
    a.schedule.held = true;
    b.schedule.held = true;
    store::save(&c, &mut a)?;
    store::save(&c, &mut b)?;
    configure_join(&c, "join", &a, &b)?;
    let original = store::load(&c, "join")?;
    for status in ["queued", "starting"] {
        let mut legacy = original.clone();
        legacy.schedule.waits.clear();
        legacy.status = status.into();
        let result = store::tx_on(&mut c, |db| {
            if status == "queued" {
                store::record(db, &legacy, "dispatch.policy", json!(legacy.schedule))?;
            } else {
                store::record(db, &legacy, "instance.claimed", json!({}))?;
            }
            store::save(db, &mut legacy)
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("multiple prerequisites")
        );
        assert_eq!(json!(store::load(&c, "join")?), json!(original));
        assert_unclaimed(&c, "join")?;
    }
    store::apply(
        &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waitFor":"a","waitRev":1}),
    )?;
    assert_eq!(store::load(&c, "join")?.schedule.wait_for, "a");
    store::apply(
        &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waits":original.schedule.targets()}),
    )?;
    store::apply(&json!({"cmd":"schedule","id":"join","rev":1,"op":id(),"waits":[]}))?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join");
    Ok(())
}

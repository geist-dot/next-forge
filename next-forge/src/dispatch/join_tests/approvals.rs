use super::*;
use crate::dispatch::tests::{sign, signed_parent, stage};

fn signed_pair(c: &Connection) -> Result<(Work, Work, PathBuf)> {
    let (a, _, _) = signed_parent(c)?;
    let mut b = job("ui", 2, 0);
    b.release_rules = a.release_rules.clone();
    b.merge_token = hash("combined");
    let dir = stage(c, &mut b)?;
    sign(c, &mut b)?;
    Ok((a, b, dir))
}

#[test]
fn second_approval_must_match_and_claim_history_survives_reopen_and_follow() -> Result<()> {
    let mut c = isolated_store()?;
    let (a, mut b, dir) = signed_pair(&c)?;
    let q = json!({"cmd":"new","mode":"lab","prompt":"join","op":id(),
        "waits":[{"id":a.id,"rev":a.rev},{"id":b.id,"rev":b.rev}]});
    let result = store::apply(&q)?;
    let child = text(&result, "id");
    let selected = preflight(&c)?.unwrap();
    let old = b.approval_seq;
    clearance::revoke(&c, &mut b, "withdrawn")?;
    store::save(&c, &mut b)?;
    let view = call(&json!({"cmd":"board"}))?;
    assert_eq!(view["queue"][0]["inputs"][0]["detail"], "approved");
    assert_eq!(view["queue"][0]["inputs"][1]["detail"], "awaiting_approval");
    assert!(engine::next_on(&mut c)?.is_none());
    sign(&c, &mut b)?;
    assert_ne!(old, b.approval_seq);
    assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
    assert_unclaimed(&c, child)?;
    let selected = preflight(&c)?.unwrap();
    let mut edit = q["waits"].clone();
    edit.as_array_mut().unwrap().reverse();
    store::apply(&json!({"cmd":"schedule","id":child,"rev":1,"op":id(),"waits":edit}))?;
    assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
    let claimed = engine::next_on(&mut c)?.unwrap();
    assert_eq!(claimed.id, child);
    assert!(!claimed.instance.is_empty());
    let manifest: Value = serde_json::from_slice(&fs::read(dir.join("MANIFEST.json"))?)?;
    assert_ne!(manifest["digest"], b.digest);
    let expected = json!([
        {"id":b.id,"rev":b.rev,"approval":b.approval_seq,"digest":manifest["digest"]},
        {"id":a.id,"rev":a.rev,"approval":a.approval_seq,"digest":a.digest}
    ]);
    assert_eq!(json!(claimed.approved_inputs), expected);
    clearance::revoke(&c, &mut b, "later")?;
    store::save(&c, &mut b)?;
    drop(c);
    init()?;
    let mut reopened = store::db()?;
    assert!(engine::next_on(&mut reopened)?.is_none());
    assert_eq!(
        call(&json!({"cmd":"get","id":child}))?["approvedInputs"],
        expected
    );
    let mut finished = store::load(&reopened, child)?;
    finished.status = "done".into();
    store::save(&reopened, &mut finished)?;
    store::apply(
        &json!({"cmd":"follow","id":child,"rev":1,"op":id(),"prompt":"again",
        "waits":q["waits"]}),
    )?;
    let follow = store::load(&reopened, child)?;
    assert!(follow.approved_inputs.is_empty());
    assert_eq!(follow.schedule.targets(), q["waits"]);
    assert!(engine::next_on(&mut reopened)?.is_none());
    let history = call(&json!({"cmd":"events","id":child}))?;
    let claims: Vec<_> = history["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["kind"] == "instance.claimed")
        .collect();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["rev"], 1);
    assert_eq!(claims[0]["data"]["instance"], claimed.instance);
    assert_eq!(claims[0]["data"]["approvedInputs"], expected);
    Ok(())
}

#[test]
fn shared_first_success_never_masks_second_failure_or_blocks_fallback() -> Result<()> {
    let mut c = database()?;
    let (a, b, dir) = signed_pair(&c)?;
    for n in 0..12 {
        configure_join(&c, &format!("join-{n}"), &a, &b)?;
    }
    let file = dir.join("project").join("other");
    let selected = preflight(&c)?.unwrap();
    fs::write(&file, "v2")?;
    assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
    let mut count = 0;
    let rows = assess(candidates(&c)?, &mut Checks::new(), |p| {
        count += 1;
        clearance::dependency(&c, &p.wait_for, p.wait_rev)
    })
    .collect::<Vec<_>>();
    assert_eq!((rows.len(), count), (12, 2));
    assert!(rows.iter().all(|(_, why)| *why == "invalid_release"));
    let view = entry(&c, "join-0")?;
    assert_eq!(view["inputs"][0]["ready"], true);
    assert_eq!(view["inputs"][1]["detail"], "invalid_files");
    store::save(&c, &mut job("independent", 200, -2))?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "independent");
    assert!(engine::next_on(&mut c)?.is_none());
    for n in 0..12 {
        assert_unclaimed(&c, &format!("join-{n}"))?;
    }
    fs::write(file, "v1")?;
    let selected = preflight(&c)?.unwrap();
    let tx = c.transaction()?;
    tx.execute("DELETE FROM ops WHERE json_extract(body,'$.id')='ui'", [])?;
    assert!(selected.confirm(&tx)?.is_none());
    assert_eq!(
        entry(&tx, "join-0")?["inputs"][1]["detail"],
        "invalid_approval"
    );
    tx.rollback()?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join-0");
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join-1");
    Ok(())
}

#[test]
fn disk_only_repair_of_second_seal_restores_priority_before_claim() -> Result<()> {
    let mut c = database()?;
    let (a, b, dir) = signed_pair(&c)?;
    configure_join(&c, "high", &a, &b)?;
    store::save(&c, &mut job("low", 200, -2))?;
    let file = dir.join("project").join("other");
    let manifest = dir.join("MANIFEST.json");
    let bytes = fs::read(&manifest)?;
    let aside = dir.with_file_name(id());
    for fault in ["contents", "manifest", "directory"] {
        match fault {
            "contents" => fs::write(&file, "v2")?,
            "manifest" => fs::remove_file(&manifest)?,
            _ => fs::rename(&dir, &aside)?,
        }
        let selected = preflight(&c)?.unwrap();
        assert_eq!(selected.work.id, "low");
        match fault {
            "contents" => fs::write(&file, "v1")?,
            "manifest" => fs::write(&manifest, &bytes)?,
            _ => fs::rename(&aside, &dir)?,
        }
        assert!(
            store::tx_on(&mut c, |db| selected.confirm(db))?.is_none(),
            "{fault}"
        );
        assert_unclaimed(&c, "high")?;
        assert_unclaimed(&c, "low")?;
        assert_eq!(store::load(&c, &b.id)?.approval_seq, b.approval_seq);
    }
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "high");
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
    assert!(engine::next_on(&mut c)?.is_none());
    Ok(())
}

#[test]
fn mixed_waits_keep_the_second_contract_even_if_rewritten_or_reordered() -> Result<()> {
    let mut c = database()?;
    let mut plain = job("plain", 0, 0);
    plain.status = "failed".into();
    store::save(&c, &mut plain)?;
    let (signed, _, _) = signed_parent(&c)?;
    configure_join(&c, "join", &plain, &signed)?;
    let row = entry(&c, "join")?;
    assert_eq!(row["inputs"][0]["blocked"], "blocked");
    assert_eq!(row["inputs"][1]["ready"], true);
    plain.status = "done".into();
    store::save(&c, &mut plain)?;
    let selected = preflight(&c)?.unwrap();
    c.execute_batch(
        "DELETE FROM release_contracts;
        DELETE FROM ops;
        DELETE FROM events WHERE work='parent';
        UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq',
            '$.schedule.waits[1].requiresRelease');",
    )?;
    assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
    assert_eq!(
        entry(&c, "join")?["inputs"][1]["detail"],
        "invalid_approval"
    );
    store::apply_inside(
        &c,
        &json!({"cmd":"schedule","id":"join","rev":1,"op":id(),
        "waits":[{"id":"parent","rev":3},{"id":"plain","rev":1}]}),
        None,
        None,
    )?;
    assert_eq!(
        entry(&c, "join")?["inputs"][0]["detail"],
        "invalid_approval"
    );
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "join")
}

#[test]
fn repaired_second_input_releases_immediately_and_only_once() -> Result<()> {
    let mut c = database()?;
    let mut plain = job("plain", 0, 0);
    plain.status = "done".into();
    store::save(&c, &mut plain)?;
    let (signed, dir, _) = signed_parent(&c)?;
    let extra = dir.join("project").join("extra");
    for n in 0..16 {
        let key = format!("mix-{n}");
        configure_join(&c, &key, &plain, &signed)?;
        fs::write(&extra, "unexpected")?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_unclaimed(&c, &key)?;
        fs::remove_file(&extra)?;
        let claim = engine::next_on(&mut c)?.expect("repaired seal");
        assert_eq!(claim.id, key);
        assert_eq!(claim.approved_inputs.len(), 1);
        assert_eq!(claim.approved_inputs[0].approval, signed.approval_seq);
        assert!(engine::next_on(&mut c)?.is_none());
    }
    Ok(())
}

#[test]
fn two_connections_race_for_one_join_and_record_one_instance() -> Result<()> {
    let mut c = isolated_store()?;
    let (a, b, _) = signed_pair(&c)?;
    configure_join(&c, "join", &a, &b)?;
    let mut peer = store::db()?;
    let home = root();
    let start = std::sync::Barrier::new(2);
    let (left, right) = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            TEST_ROOT.set(Some(home.clone()));
            start.wait();
            engine::next_on(&mut peer)
        });
        start.wait();
        (engine::next_on(&mut c), other.join().unwrap())
    });
    let winners: Vec<_> = [left?, right?].into_iter().flatten().collect();
    assert_eq!(winners.len(), 1);
    assert_eq!(winners[0].id, "join");
    assert_eq!(winners[0].approved_inputs.len(), 2);
    assert_eq!(store::load(&peer, "join")?.instance, winners[0].instance);
    let count: i64 = c.query_row(
        "SELECT count(*) FROM events WHERE work='join' AND kind='instance.claimed'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 1);
    Ok(())
}

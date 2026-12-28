//! Real release proof from a synthetic source journal. No host or model.
use super::*;
use crate::dispatch::tests::{sign, stage};
use forge_observer::{Fact, Frame, InputPart, Record, ResponseState, SCHEMA, Transport};
use rusqlite::params;

fn source(c: &Connection, w: &Work) -> Result<()> {
    fs::create_dir_all(w.dir())?;
    let developer = driver::developer_text(w, true);
    let task = driver::user_text(w, &[]);
    store::record(
        c,
        w,
        "process.started",
        json!({"instance":w.instance,"pid":123}),
    )?;
    store::record(
        c,
        w,
        "turn.accepted",
        json!({"thread":w.thread,"turn":w.turn}),
    )?;
    store::record(
        c,
        w,
        "context.prepared",
        json!({
            "method":"thread/start","integrated":true,"references":w.references,
            "developerSha256":hash(&developer),"inputSha256":hash(&task),
            "promptSha256":hash(&w.prompt),"profileSha256":hash(&w.profile)
        }),
    )?;
    let steer = "extra input";
    c.execute(
        "INSERT INTO commands(work,rev,kind,op,value,state) VALUES(?,?,'steer','extra',?,'ack')",
        params![w.id, w.rev, steer],
    )?;
    store::record(
        c,
        w,
        "control.sending",
        json!({"op":"extra","inputSha256":hash(steer)}),
    )?;
    let part = |item, role: &str, s: &str| InputPart {
        item,
        role: role.into(),
        part: 1,
        bytes: s.len() as u64,
        sha256: hash(s),
    };
    let facts = [
        Fact::Hello {
            core: "0.177.4".into(),
            archive_mib: None,
        },
        Fact::TurnStarted,
        Fact::RequestEncoded {
            transport: Transport::Http,
            bytes: 4,
            sha256: hash("body"),
            parsed: true,
        },
        Fact::RequestShape {
            request: 3,
            previous: None,
            items: 3,
            outputs: 0,
        },
        Fact::ContextIndex {
            request: 3,
            offset: 0,
            total: 3,
            entries: vec![
                part(1, "developer", &developer),
                part(2, "user", &task),
                part(3, "user", steer),
            ],
        },
        Fact::Response {
            request: 3,
            state: ResponseState::Completed,
            fingerprint: Some(hash("response")),
        },
        Fact::TurnEnded { aborted: false },
    ];
    let mut previous = String::new();
    let mut log = Vec::new();
    for (index, fact) in facts.into_iter().enumerate() {
        let seq = index as u64 + 1;
        let frame = Frame {
            schema: SCHEMA,
            instance: w.instance.clone(),
            pid: 123,
            seq,
            elapsed_us: seq,
            unix_ms: seq,
            previous,
            thread: if index == 0 {
                String::new()
            } else {
                w.thread.clone()
            },
            turn: if index == 0 {
                String::new()
            } else {
                w.turn.clone()
            },
            span: 0,
            call: String::new(),
            fact,
        };
        previous = frame.checksum()?;
        serde_json::to_writer(
            &mut log,
            &Record {
                frame,
                checksum: previous.clone(),
            },
        )?;
        log.push(b'\n');
    }
    fs::write(monitor::path(w), log)?;
    assert_eq!(
        monitor::reconcile(&w.id, w.rev, false)?["state"],
        "continuous"
    );
    store::record(
        c,
        w,
        "item/commandExecution/outputDelta",
        json!({
            "payload":{"itemId":"example"},
            "outputBlock":{"bytes":4,"codec":"raw","sha256":hash("good")}
        }),
    )?;
    c.execute(
        "INSERT INTO output_blocks(seq,data) VALUES(?,?)",
        params![c.last_insert_rowid(), b"good".as_slice()],
    )?;
    Ok(())
}

fn setup() -> Result<(Connection, Work)> {
    let c = isolated_store()?;
    let mut plain = job("plain", 1, 0);
    plain.status = "done".into();
    store::save(&c, &mut plain)?;
    let mut w = job("evidence", 2, 0);
    w.rev = 3;
    w.mode = "lab".into();
    w.instance = id();
    w.thread = "thread".into();
    w.turn = "turn".into();
    w.profile = "local".into();
    w.prompt = "synthetic".into();
    w.release_rules = clearance::Rules::parse(&json!({"releaseRules":{
        "structured":true,"requireEvidence":true,"criteria":["checked"]
    }}))?;
    stage(&c, &mut w)?;
    source(&c, &w)?;
    let proof = assurance::inspect(&w.id, w.rev)?;
    assert_eq!(proof["instance"], w.instance);
    w.evidence_token = text(&proof, "token").into();
    // Publication uses another instance. The audit belongs to the original run.
    w.instance = id();
    store::save(&c, &mut w)?;
    c.execute(
        "UPDATE events SET body=json_set(body,'$.evidence',json(?)) WHERE seq=?",
        params![proof.to_string(), w.candidate_seq],
    )?;
    sign(&c, &mut w)?;
    configure_join(&c, "join", &plain, &w)?;
    store::save(&c, &mut job("low", 200, -2))?;
    Ok((c, w))
}

fn damage_and_restore(damage: &str, restore: &str) -> Result<()> {
    let (mut c, w) = setup()?;
    let peer = store::db()?;
    let selected = {
        let read = c.transaction()?;
        preflight(&read)?.unwrap()
    };
    assert_eq!(selected.work.id, "join");
    peer.execute_batch(damage)?;
    let same = store::load(&peer, &w.id)?;
    assert_eq!(same.evidence_token, w.evidence_token);
    assert_eq!(same.approval_seq, w.approval_seq);
    assert!(assurance::enforce(&same).is_err());
    assert!(
        store::tx_on(&mut c, |db| selected.confirm(db))?.is_none(),
        "stale evidence accepted"
    );
    let inputs = &entry(&c, "join")?["inputs"];
    assert_eq!(inputs[0]["ready"], true);
    assert_eq!(inputs[1]["ready"], false);
    assert_eq!(inputs[1]["blocked"], "invalid_release");
    assert_unclaimed(&c, "join")?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "join")?;
    store::save(&c, &mut job("later", 201, -2))?;
    let fallback = preflight(&c)?.unwrap();
    assert_eq!(fallback.work.id, "later");
    peer.execute_batch(restore)?;
    assurance::enforce(&w)?;
    assert!(
        store::tx_on(&mut c, |db| fallback.confirm(db))?.is_none(),
        "repair missed"
    );
    assert_unclaimed(&c, "later")?;
    assert_eq!(entry(&c, "join")?["inputs"][1]["ready"], true);
    let claimed = engine::next_on(&mut c)?.unwrap();
    assert_eq!(claimed.id, "join");
    assert!(!claimed.instance.is_empty());
    assert_eq!(
        json!(claimed.approved_inputs),
        json!([{
            "id":w.id,"rev":w.rev,"digest":w.digest,"approval":w.approval_seq
        }])
    );
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "later");
    assert!(engine::next_on(&mut c)?.is_none());
    let count: i64 = c.query_row(
        "SELECT count(*) FROM events WHERE work='join' AND kind='instance.claimed'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn missing_prepared_context_invalidates_the_second_input_before_claim() -> Result<()> {
    damage_and_restore(
        "CREATE TEMP TABLE saved AS SELECT * FROM events WHERE kind='context.prepared';
         DELETE FROM events WHERE kind='context.prepared';",
        "INSERT INTO events SELECT * FROM saved;",
    )
}

#[test]
fn same_length_output_corruption_invalidates_the_second_input_before_claim() -> Result<()> {
    damage_and_restore(
        "UPDATE output_blocks SET data=CAST('evil' AS BLOB);",
        "UPDATE output_blocks SET data=CAST('good' AS BLOB);",
    )
}

#[test]
fn source_index_steer_and_profile_are_part_of_the_evidence_check() -> Result<()> {
    damage_and_restore(
        "CREATE TEMP TABLE saved AS SELECT checksum FROM core_feed WHERE n=3;
         UPDATE core_feed SET checksum=lower(hex(zeroblob(32))) WHERE n=3;",
        "UPDATE core_feed SET checksum=(SELECT checksum FROM saved) WHERE n=3;",
    )?;
    damage_and_restore(
        "UPDATE commands SET state='pending' WHERE op='extra';",
        "UPDATE commands SET state='ack' WHERE op='extra';",
    )?;
    damage_and_restore(
        "UPDATE works SET body=json_set(body,'$.profile','other') WHERE id='evidence';",
        "UPDATE works SET body=json_set(body,'$.profile','local') WHERE id='evidence';",
    )
}

#[test]
fn audit_and_binding_use_one_snapshot_even_if_a_peer_repairs_the_live_database() -> Result<()> {
    let (mut c, w) = setup()?;
    let peer = store::db()?;
    peer.execute_batch("UPDATE output_blocks SET data=CAST('evil' AS BLOB)")?;
    let read = c.transaction()?;
    // Establish the WAL snapshot while the output block is bad.
    store::load(&read, &w.id)?;
    peer.execute_batch("UPDATE output_blocks SET data=CAST('good' AS BLOB)")?;
    assurance::enforce(&w)?;
    let selected = preflight(&read)?.unwrap();
    assert_eq!(selected.work.id, "low");
    read.rollback()?;
    assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
    assert_unclaimed(&c, "low")?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join");
    Ok(())
}

#[test]
fn evidence_binding_is_scoped_to_the_required_work_and_round() -> Result<()> {
    let (mut c, w) = setup()?;
    let selected = preflight(&c)?.unwrap();
    let peer = store::db()?;
    let mut earlier = w.clone();
    earlier.rev -= 1;
    store::record(&peer, &earlier, "context.prepared", json!({}))?;
    store::record(
        &peer,
        &store::load(&peer, "plain")?,
        "context.prepared",
        json!({}),
    )?;
    peer.execute(
        "INSERT INTO output_blocks(seq,data) VALUES(?,?)",
        params![peer.last_insert_rowid(), b"x".as_slice()],
    )?;
    let current = store::tx_on(&mut c, |db| selected.confirm(db))?.unwrap();
    assert_eq!(current.id, "join");
    assert_eq!(current.approved_inputs[0].approval, w.approval_seq);
    Ok(())
}

//! Stop between committing dispatch intent and binding an actual turn.
//! Simulate the transport only. Never start a driver or a host.
use super::*;

fn interrupt(binding: &str, contents: &str) -> Result<(String, Value, PathBuf, Work)> {
    let (mid, token, path, _) = queued_answer()?;
    let w = engine::next_on(&mut store::db()?)?.context("接续没有入队")?;
    assert_eq!(w.rev, 2);
    workspace::prepare(&w)?;
    assert!(w.turn.is_empty() && !w.previous.is_empty());
    store::edit(&w.id, w.rev, |c, t| {
        t.sent = true;
        store::record(
            c,
            t,
            "turn.dispatch",
            json!({"instance":t.instance,"thread":t.thread,"rev":t.rev}),
        )?;
        if matches!(binding, "turn.accepted" | "turn.recovered") {
            t.turn = id();
            store::record(
                c,
                t,
                binding,
                json!({"turn":t.turn,"thread":t.thread,"instance":t.instance}),
            )?;
        }
        Ok(())
    })?;
    fs::write(&path, contents)?;
    let dispatched = store::load(&store::db()?, &w.id)?;
    let rejected = binding == "rejected";
    engine::measure(&dispatched, !rejected)?;
    engine::break_run(
        &dispatched,
        if rejected {
            "Codex 拒绝请求：turn/start"
        } else {
            "主机中断"
        },
    )?;
    tick()?;
    let unknown = store::load(&store::db()?, &w.id)?;
    assert!(unknown.sent && unknown.status == "unknown" && !unknown.digest.is_empty());
    assert_eq!(status(&mid)?["phase"], "blocked");
    require_rejection(&mid, &rework(&mid)?)?;
    Ok((mid, token, path, unknown))
}

fn resolve(w: &Work, execution: &str) -> Value {
    json!({"cmd":"resolve","op":id(),"id":w.id,"rev":w.rev,"confirmed":true,
        "execution":execution,"reason":"对照派发记录和本机现场核查，已确认停止"})
}

#[test]
fn dispatch_intent_is_not_delivery_even_after_mail_rolls_over() -> Result<()> {
    let (mid, token, _, w) = interrupt("", "独立成果")?;
    let old = rework(&mid)?;
    let check = resolve(&w, "not_started");
    let checked = store::apply(&check)?;
    assert_eq!(checked["execution"], "not_started");
    assert_eq!(store::apply(&check)?, checked);
    let state = status(&mid)?;
    assert_eq!(state["lead"]["execution"], "not_started");
    assert_eq!(state["lead"]["status"], "stopped");
    assert_ne!(state["epoch"], old["epoch"]);
    assert!(store::load(&store::db()?, &w.id)?.sent);
    assert!(store::apply(&resolve(&w, "started")).is_err());
    require_rejection(&mid, &old)?;
    let mut q = rework(&mid)?;
    q["token"] = token;
    let receipt = execute(&q)?;
    for n in 0..26 {
        decide(&mid, "post", json!({"text":format!("普通留言 {n}")}))?;
    }
    assert_eq!(execute(&q)?, receipt);
    assert_eq!(receipt["fixes"], 1);
    let next = claim("lead")?;
    assert_eq!(next.rev, 3);
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert!(!ctx["history"].to_string().contains(ANSWER));
    assert_eq!(
        ctx["controllerAnswer"]["previous"][0]["text"], ANSWER,
        "登记派发后原答复丢失"
    );
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn not_started_rejects_recovery_scan_as_new_output_even_after_replacement() -> Result<()> {
    let (mid, token, path, w) = interrupt("", "中断期间被替换")?;
    store::apply(&resolve(&w, "not_started"))?;
    decide(&mid, "pause", json!({}))?;
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"case.md","text":"附件 B"}),
    )?;
    decide(&mid, "resume", json!({}))?;
    tick()?;
    assert_eq!(status(&mid)?["fixes"], 1);
    let mut q = rework(&mid)?;
    q["text"] = json!("改用附件 B 的字段");
    require_rejection(&mid, &q)?;
    fs::write(&path, "独立成果")?;
    let receipt = execute(&q)?;
    assert_eq!(receipt["fixes"], 2);
    assert_eq!(execute(&q)?, receipt);
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["submission"]["text"], "附件 B");
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(ctx["controllerAnswer"].get("previous").is_none());
    assert!(!next.prompt.contains(ANSWER));
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn restored_input_wins_over_an_interrupted_turn_without_a_start() -> Result<()> {
    let (mid, _, path, w) = interrupt("", "中断期间被替换")?;
    fs::write(&path, "独立成果")?;
    store::apply(&resolve(&w, "not_started"))?;
    let receipt = execute(&rework(&mid)?)?;
    assert_eq!(receipt["fixes"], 1);
    assert_eq!(claim("lead")?.rev, 3);
    Ok(())
}

#[test]
fn inconclusive_local_check_does_not_unlock_an_unbound_turn() -> Result<()> {
    let (mid, token, _, w) = interrupt("", "独立成果")?;
    let mut q = resolve(&w, "unconfirmed");
    assert!(store::apply(&q).is_err(), "未确认是否开工也解除了停止");
    q.as_object_mut().unwrap().remove("execution");
    assert!(store::apply(&q).is_err());
    tick()?;
    let state = status(&mid)?;
    assert_eq!(state["lead"]["status"], "unknown");
    assert_eq!(state["lead"]["execution"], "unconfirmed");
    assert_eq!(state["reworkBlocker"]["status"], "unknown");
    assert_eq!(state["fixes"], 0);
    let mut external = resolve(&w, "not_started");
    external["token"] = token.clone();
    assert!(store::apply(&external).is_err());
    assert!(
        decide(
            &mid,
            "resolve",
            json!({"token":token,"execution":"not_started"})
        )
        .is_err()
    );
    let mut stale = resolve(&w, "started");
    stale["epoch"] = state["epoch"].clone();
    decide(&mid, "pause", json!({}))?;
    assert!(store::apply(&stale).is_err());
    assert!(
        decide(
            &mid,
            "submit",
            json!({"token":token,"name":"new.md","text":"替代核查"})
        )
        .is_err()
    );
    decide(&mid, "resume", json!({}))?;
    require_rejection(&mid, &rework(&mid)?)?;
    Ok(())
}

#[test]
fn started_turn_preserves_its_output_and_never_reissues_the_old_answer() -> Result<()> {
    for binding in ["turn.accepted", "turn.recovered", ""] {
        let (mid, _, path, w) = interrupt(binding, "真实施工后新成果")?;
        let pending = status(&mid)?;
        if !binding.is_empty() {
            assert_eq!(pending["lead"]["execution"], "started");
            assert!(store::apply(&resolve(&w, "not_started")).is_err());
            assert_eq!(status(&mid)?, pending);
        }
        let mut check = resolve(&w, "started");
        if binding == "turn.accepted" {
            check.as_object_mut().unwrap().remove("execution");
        }
        assert_eq!(store::apply(&check)?["execution"], "started");
        assert_eq!(status(&mid)?["lead"]["execution"], "started");
        let q = rework(&mid)?;
        fs::write(&path, "独立成果")?;
        require_rejection(&mid, &q)?;
        fs::write(&path, "真实施工后新成果")?;
        assert_eq!(execute(&q)?["fixes"], 1);
        let next = claim("lead")?;
        let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
        assert!(ctx["controllerAnswer"].get("previous").is_none());
        assert_eq!(ctx["controllerAnswer"]["digest"], w.digest);
        assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
        assert!(dispatch::next(&store::db()?)?.is_none());
    }
    Ok(())
}

#[test]
fn a_rejected_start_still_requires_local_confirmation_and_the_original_input() -> Result<()> {
    let (mid, _, path, w) = interrupt("rejected", "未开工时替换")?;
    assert!(w.error.contains("拒绝请求"));
    let c = store::db()?;
    let recovered:bool=c.query_row(
        "SELECT json_extract(body,'$.afterRecovery') FROM events WHERE work=? AND rev=? AND kind='files.measured'",
        params![w.id,w.rev],|r|r.get(0))?;
    assert!(!recovered);
    store::apply(&resolve(&w, "not_started"))?;
    let q = rework(&mid)?;
    require_rejection(&mid, &q)?;
    fs::write(&path, "独立成果")?;
    assert_eq!(execute(&q)?["fixes"], 1);
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["previous"][0]["text"], ANSWER);
    Ok(())
}

#[test]
fn legacy_stopped_dispatch_needs_a_finding_not_a_guess_from_text() -> Result<()> {
    let (mid, _, path, w) = interrupt("", "中断期间替换")?;
    store::edit(&w.id, w.rev, |c, t| {
        t.status = "stopped".into();
        store::record(
            c,
            t,
            "work.checked",
            json!({"reason":"已开工或未开工","old":"中断"}),
        )
    })?;
    let state = status(&mid)?;
    assert_eq!(state["lead"]["execution"], "unconfirmed");
    assert_eq!(state["reworkBlocker"]["id"], w.id);
    require_rejection(&mid, &rework(&mid)?)?;
    store::apply(&resolve(&w, "not_started"))?;
    let q = rework(&mid)?;
    require_rejection(&mid, &q)?;
    fs::write(&path, "独立成果")?;
    assert_eq!(execute(&q)?["fixes"], 1);
    assert_eq!(claim("lead")?.rev, 3);
    Ok(())
}

#[test]
fn non_start_does_not_waive_a_failed_file_check_or_promote_its_recovery_scan() -> Result<()> {
    let (mid, _, path, w) = interrupt("", "中断期间替换")?;
    store::record(
        &store::db()?,
        &w,
        "files.unavailable",
        json!({"error":"未能核查文件"}),
    )?;
    store::apply(&resolve(&w, "not_started"))?;
    assert_eq!(
        status(&mid)?["reworkBlocker"]["status"],
        "files.unavailable"
    );
    let inspect = json!({"cmd":"mission","id":mid,"action":"check-copy"});
    assert!(execute(&inspect).is_err());
    fs::write(&path, "独立成果")?;
    require_rejection(&mid, &rework(&mid)?)?;
    let proof = execute(&inspect)?;
    assert_ne!(proof["digest"], w.digest);
    execute(
        &json!({"cmd":"mission","action":"confirm-copy","id":mid,"epoch":proof["epoch"],
        "op":id(),"text":"已逐项核对原成果","check":proof["check"],"confirm":true}),
    )?;
    assert_eq!(execute(&rework(&mid)?)?["fixes"], 1);
    assert_eq!(claim("lead")?.rev, 3);
    Ok(())
}

#[test]
fn first_copy_dispatch_without_a_start_uses_the_creation_manifest() -> Result<()> {
    let mid = setup_with_options(json!({"mode":"copy"}))?;
    let mut c = store::db()?;
    let mut w = engine::next_on(&mut c)?.context("缺首轮")?;
    workspace::prepare(&w)?;
    w.sent = true;
    w.thread = id();
    store::save(&c, &mut w)?;
    store::record(
        &c,
        &w,
        "turn.dispatch",
        json!({"thread":w.thread,"rev":w.rev,"instance":w.instance}),
    )?;
    let path = PathBuf::from(&w.path).join("original.txt");
    fs::write(&path, "中断期间替换")?;
    engine::measure(&w, true)?;
    engine::break_run(&w, "主机中断")?;
    tick()?;
    store::apply(&resolve(&w, "not_started"))?;
    let q = rework(&mid)?;
    require_rejection(&mid, &q)?;
    fs::write(&path, "untouched")?;
    assert_eq!(execute(&q)?["fixes"], 1);
    let next = engine::next_on(&mut c)?.context("首轮恢复未排队")?;
    assert_eq!(next.rev, 2);
    workspace::prepare(&next)?;
    assert!(dispatch::next(&c)?.is_none());
    Ok(())
}

#[test]
fn a_question_from_an_interrupted_started_turn_survives_either_check_order() -> Result<()> {
    for check_first in [true, false] {
        let mid = setup(json!({"mode":"copy","owner":"external"}))?;
        let token = decide(&mid, "bind", json!({}))?["token"].clone();
        let mut w = claim("lead")?;
        w.sent = true;
        let c = store::db()?;
        store::save(&c, &mut w)?;
        store::record(
            &c,
            &w,
            "turn.accepted",
            json!({"thread":w.thread,"turn":w.turn}),
        )?;
        agent::tool(
            &w,
            "forge_message",
            &id(),
            &json!({"needsAnswer":true,"text":"保留哪个字段？"}),
        )?;
        fs::write(PathBuf::from(&w.path).join("result.txt"), "独立成果")?;
        engine::measure(&w, true)?;
        engine::break_run(&w, "施工中断")?;
        if !check_first {
            tick()?;
            let state = status(&mid)?;
            assert_eq!(state["help"]["canAnswer"], false);
            assert_eq!(state["help"]["request"], "保留哪个字段？");
            assert_eq!(state["help"]["blocker"]["status"], "unknown");
            assert!(decide(&mid, "answer", json!({"token":token,"text":"抢先答复"})).is_err());
        }
        store::apply(&resolve(&w, "started"))?;
        tick()?;
        let ready = status(&mid)?;
        assert_eq!(ready["help"]["canAnswer"], true);
        assert_eq!(ready["help"]["request"], "保留哪个字段？");
        assert!(dispatch::next(&c)?.is_none());
        let receipt = decide(&mid, "answer", json!({"token":token,"text":"保留 17"}))?;
        assert_eq!(receipt["fixes"], 0);
        let next = claim("lead")?;
        let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(ctx["controllerAnswer"]["question"], "保留哪个字段？");
        assert_eq!(ctx["controllerAnswer"]["text"], "保留 17");
        assert!(dispatch::next(&c)?.is_none());
    }
    Ok(())
}

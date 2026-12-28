//! A short, work-scoped view of the evidence available to a reviewer.
//! Updating an unrelated work, reading a packet, or receiving stdout bytes
//! must not invalidate the packet. Only the operator may vote on a tool.
use crate::{store::Work, *};
use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, params};

fn latest(c: &Connection, w: &Work) -> Result<Value> {
    let row=c.query_row("SELECT seq,kind,at,body FROM events INDEXED BY by_kind WHERE work=? AND rev=? AND kind IN (
        'turn.accepted','turn.recovered','plan.published','turn/plan/updated','guard.request','guard.voted','guard.decision',
        'guard.closed','core.patch_started','core.patch_returned','core.patch_effect','core.command_output','core.tool_decision',
        'core.handler_exited','core.gap','files.activity','files.measured','files.watch_gap','files.unavailable',
        'control.receipt','control.expired','item/completed','work.end','work.error','release.staged','release.revoked','release.ready','release.combined','deployment.finished'
    ) ORDER BY seq DESC LIMIT 1",params![w.id,w.rev],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((seq, kind, at, body)) = row else {
        return Ok(Value::Null);
    };
    let value: Value = serde_json::from_str(&body)?;
    Ok(json!({"seq":seq,"kind":kind,"at":at,
        "span":value["span"].as_u64(),"exitCode":value["payload"]["exitCode"].as_i64(),
        "changed":value["changed"].as_u64(),"outsideScope":value["outsideScope"].as_u64()}))
}
pub fn packet(c: &Connection, w: &Work) -> Result<Value> {
    let signal = latest(c, w)?;
    let mut pending = Vec::new();
    if w.status == "running" {
        let mut st=c.prepare_cached("SELECT span,sha,expires,info FROM tool_grants WHERE work=? AND rev=? AND instance=? AND state='pending' AND expires>? AND json_extract(info,'$.turn')=? AND NOT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel') ORDER BY span LIMIT 9")?;
        let mut rows = st.query(params![w.id, w.rev, w.instance, now(), w.turn, w.id, w.rev])?;
        while let Some(row) = rows.next()? {
            let info: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
            pending.push(json!({"span":row.get::<_,u64>(0)?,"sha256":row.get::<_,String>(1)?,"expires":row.get::<_,i64>(2)?,
                "tool":forge_observer::ident(text(&info,"tool")),"scope":info["scope"]}));
        }
    }
    ensure!(pending.len() <= 8, "待审动作超过本次复核上限");
    let token = hash(
        json!([
            "observation/1",
            w.review_token(),
            hash(&w.goal),
            hash(&w.prompt),
            hash(&w.reply),
            w.change_scope,
            signal,
            pending
        ])
        .to_string(),
    );
    Ok(
        json!({"status":w.status,"rev":w.rev,"decision":w.decision,"reviewToken":token,
        "goal":clean(&clip(&w.goal,3000)),"plan":clean(&clip(&w.plan,4096)),"reply":clean(&clip(&w.reply,4000)),
        "version":w.digest,"signal":signal,"pending":pending,"scopeBound":w.change_scope.is_some()}),
    )
}

pub(crate) fn attach(c: &Connection, w: &Work, note: &str, packet: &Value) -> Result<()> {
    let evidence = json!({"signal":packet["signal"],"pending":packet["pending"]});
    c.execute(
        "INSERT INTO review_observations VALUES(?,?,?,?)",
        params![
            note,
            w.id,
            packet["reviewToken"].as_str(),
            evidence.to_string()
        ],
    )?;
    Ok(())
}
pub(crate) fn binding(c: &Connection, w: &Work, note: &str) -> Result<Option<(String, Value)>> {
    let row = c
        .query_row(
            "SELECT token,evidence FROM review_observations WHERE work=? AND note=?",
            params![w.id, note],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    row.map(|(token, data)| Ok((token, serde_json::from_str(&data)?)))
        .transpose()
}
pub(crate) fn validate(c: &Connection, w: &Work, note: &str, q: &Value, op: &str) -> Result<()> {
    let pin = binding(c, w, note)?;
    if let Some((token, _)) = &pin {
        ensure!(
            packet(c, w)?["reviewToken"] == *token,
            "复审时的事件或待审动作已变化，请重新核查"
        );
    }
    if let Some(span) = q.get("blockSpan") {
        let (_, evidence) = pin.context("此意见没有绑定待审动作")?;
        let entry = evidence["pending"]
            .as_array()
            .and_then(|items| items.iter().find(|x| x["span"] == *span))
            .context("待拒绝动作不属于这份意见")?;
        ensure!(
            entry["tool"] == "apply_patch",
            "此联合操作只允许拒绝已核对的补丁"
        );
        guard::decide(
            c,
            w,
            &json!({"instance":w.instance,"turn":w.turn,"span":span,"sha256":entry["sha256"],"choice":"deny"}),
            op,
        )?;
    }
    Ok(())
}

//! An explicit instruction for one live builder question. Keep its contents
//! out of history (and thus the builder's mailbox) until the normal follow.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Record {
    op: String,
    epoch: u64,
    request: u64,
    rev: u64,
    external: bool,
    state: State,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum State {
    Queued { binding: String, text: String },
    Applied,
    Expired { reason: String },
}

impl Record {
    fn origin(&self) -> &'static str {
        if self.external {
            "external"
        } else {
            "operator"
        }
    }

    pub(super) fn receipt(&self) -> Value {
        let mut v = json!({"op":self.op,"epoch":self.epoch,"request":self.request,
            "rev":self.rev,"from":self.origin()});
        v["state"] = match &self.state {
            State::Queued { .. } => json!("queued"),
            State::Applied => {
                v["nextRev"] = json!(self.rev + 1);
                json!("applied")
            }
            State::Expired { reason } => {
                v["reason"] = json!(reason);
                json!("expired")
            }
        };
        v
    }
}

pub(super) fn queued(m: &Mission) -> bool {
    m.early_answer
        .as_ref()
        .is_some_and(|a| matches!(a.state, State::Queued { .. }))
}

fn window(m: &Mission) -> bool {
    m.phase == "working"
        && m.needs_answer
        && m.reviewer.is_empty()
        && m.question_stop.is_null()
        && (1..=assistance::MAX_QUESTIONS).contains(&m.questions)
        && m.supervision
            .as_ref()
            .is_none_or(|s| s.accepts_early_answer())
}

pub(super) fn offered(c: &Connection, m: &Mission, w: &Work) -> Result<bool> {
    Ok(window(m)
        && !queued(m)
        && w.id == m.lead
        && w.mission == m.id
        && w.duty == "lead"
        && !w.instance.is_empty()
        && !w.turn.is_empty()
        && (w.status == "running" || (w.status == "done" && !w.digest.is_empty()))
        && workspace::unchecked_failure(c, w)?.is_none()
        && (m.consult.is_empty()
            || matches!(
                store::load(c, &m.consult)?.status.as_str(),
                "queued" | "starting" | "running" | "done"
            )))
}

// Progress and superseded inspections can change the serial, but may never
// retarget an answer. Do not keep a copy of the caller's token.
fn binding(m: &Mission, w: &Work) -> String {
    hash(
        json!([
            m.id,
            m.owner,
            m.token_hash,
            m.lead,
            w.rev,
            w.instance,
            w.thread,
            w.turn,
            m.questions,
            m.reason,
            m.submission,
            m.consult
        ])
        .to_string(),
    )
}

pub(super) fn record(c: &Connection, m: &mut Mission, w: &Work, q: &Value) -> Result<()> {
    ensure!(
        offered(c, m, w)?
            && q["request"] == m.questions
            && q["rev"] == w.rev
            && q.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "cmd" | "action" | "id" | "op" | "token" | "epoch" | "request" | "rev" | "text"
            ))),
        "请核对当前施工提问、轮次和提前答复记录，不能覆盖已记录的决定"
    );
    let answer = Record {
        op: required(q, "op", 100)?,
        epoch: m.epoch,
        request: m.questions,
        rev: w.rev,
        external: q.get("token").is_some(),
        state: State::Queued {
            binding: binding(m, w),
            text: required(q, "text", 8192)?,
        },
    };
    log(c, m, "answer.queued", answer.receipt())?;
    m.early_answer = Some(answer);
    Ok(())
}

pub(super) fn expire(c: &Connection, m: &mut Mission, reason: &str) -> Result<()> {
    if let Some(a) = &mut m.early_answer
        && matches!(a.state, State::Queued { .. })
    {
        a.state = State::Expired {
            reason: reason.to_owned(),
        };
        let receipt = a.receipt();
        log(c, m, "answer.expired", receipt)?;
    }
    Ok(())
}

// All mission writers pass through save, including bind, pause, submission,
// reconciliation and failed inspections. Never revive an old authorization.
pub(super) fn invalidate_if_changed(c: &Connection, m: &mut Mission) -> Result<()> {
    let Some(Record {
        epoch,
        state: State::Queued { .. },
        ..
    }) = &m.early_answer
    else {
        return Ok(());
    };
    let reason = match m.phase.as_str() {
        "paused" => "委托已暂停，恢复后请重新核对",
        "cancelled" => "委托已取消",
        "blocked" => "本轮未满足自动接续条件，请核查工作与监察记录",
        _ if *epoch != m.epoch => "决定版已变化，请核对当前主控、权限和附件",
        _ if !window(m) => "工作状态或监察意见已变化，请重新核对",
        _ => return Ok(()),
    };
    expire(c, m, reason)
}

pub(super) fn prepare(c: &Connection, m: &Mission, w: &Work) -> Result<Option<Value>> {
    if !queued(m)
        || !window(m)
        || w.status != "done"
        || m.supervision
            .as_ref()
            .is_some_and(|s| !s.checked_for_answer(w))
    {
        return Ok(None);
    }
    let read = c.unchecked_transaction()?;
    let copy = assistance::scan(&read, m, w, false)?;
    read.commit()?;
    Ok(Some(copy))
}

// Called only after advance has entered blocked. An error rolls back the
// decision and follow together. The scheduler then expires this request.
pub(super) fn apply(c: &Connection, m: &mut Mission, w: &Work, copy: &Value) -> Result<()> {
    let mut a = m.early_answer.take().context("缺少提前答复")?;
    let State::Queued { binding: pin, text } = &a.state else {
        bail!("提前答复已处理");
    };
    ensure!(
        a.epoch.checked_add(1) == Some(m.epoch)
            && a.request == m.questions
            && a.rev == w.rev
            && *pin == binding(m, w)
            && (!a.external || (m.owner == "external" && !m.token_hash.is_empty()))
            && w.status == "done"
            && !w.digest.is_empty()
            && m.question_stop.is_null(),
        "问题、授权或施工轮次已变化，请重新核对"
    );
    let q = json!({"action":"answer","id":m.id,"epoch":m.epoch,"op":a.op,"text":text});
    assistance::validate(c, m, w, &q)?;
    ensure!(
        m.consult.is_empty() || store::load(c, &m.consult)?.status == "done",
        "协查未正常完成，请核对后重新答复"
    );
    flow::continue_lead(c, m, w, &q, copy, a.origin())?;
    a.state = State::Applied;
    m.early_answer = Some(a);
    Ok(())
}

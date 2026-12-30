//! Optional engine observations. A stream failure or a failed response ends
//! one request. A retry notification, by itself, starts and ends no interval.
use super::*;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::mission::timing) struct Trace {
    pub requests: u64,
    pub completed: u64,
    pub stream_failed: u64,
    pub response_failed: u64,
    pub tool_calls: u64,
    pub returned: u64,
    pub missing_turns: u64,
    pub notices_with_next_request: u64,
    pub next_requests: u64,
    pub gaps: bool,
}

#[derive(Default)]
struct Pair {
    start: Option<i64>,
    end: Option<(i64, &'static str)>,
    call: String,
    invalid: bool,
}

impl Pair {
    fn begin(&mut self, at: i64, call: &str) {
        self.invalid |= self.start.replace(at).is_some();
        self.call = call.into();
    }
    fn finish(&mut self, at: i64, kind: &'static str, call: &str) {
        self.invalid |= self.end.replace((at, kind)).is_some()
            || self.call != call
            || self.start.is_none_or(|s| s > at);
    }
}

impl Marks {
    pub(super) fn trace(
        &self,
        c: &Connection,
        w: &Work,
        rev: u64,
        until: Option<i64>,
        a: &mut Activity,
    ) -> Result<()> {
        let Some((from, to)) = self.start.zip(self.complete.or(until)) else {
            return Ok(());
        };
        let mut st=c.prepare_cached("SELECT kind,body FROM events WHERE work=? AND rev=? AND kind IN
            ('core.request_encoded','core.stream_returned','core.response','core.dispatched','core.result','core.gap')
            ORDER BY seq LIMIT 32769")?;
        let mut rows = st.query(params![w.id, rev])?;
        let mut requests = BTreeMap::<u64, Pair>::new();
        let mut tools = BTreeMap::<u64, Pair>::new();
        let mut n = 0;
        let trace = &mut a.trace;
        while let Some(row) = rows.next()? {
            n += 1;
            if n > 32768 {
                trace.gaps = true;
                break;
            }
            let kind = row.get_ref(0)?.as_str().unwrap_or_default();
            let Some(v) = row
                .get_ref(1)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            else {
                trace.gaps = true;
                continue;
            };
            if kind == "core.gap"
                || v["instance"] != self.instance
                || v["thread"] != self.thread
                || v["turn"] != self.turn
            {
                trace.gaps = true;
                continue;
            }
            let Some(at) = v["sourceTime"].as_i64().filter(|&t| t >= from && t <= to) else {
                trace.gaps = true;
                continue;
            };
            let id = match kind {
                "core.request_encoded" => "source",
                "core.stream_returned" | "core.response" => "request",
                _ => "span",
            };
            let Some(key) = v[id].as_u64().filter(|n| *n > 0) else {
                trace.gaps = true;
                continue;
            };
            let call = text(&v, "call");
            match kind {
                "core.request_encoded" => requests.entry(key).or_default().begin(at, ""),
                "core.stream_returned" if v["ok"] == false => requests
                    .entry(key)
                    .or_default()
                    .finish(at, "streamFailed", ""),
                "core.response" if v["state"] == "completed" => {
                    requests.entry(key).or_default().finish(at, "completed", "")
                }
                "core.response" if v["state"] == "failed" => requests
                    .entry(key)
                    .or_default()
                    .finish(at, "responseFailed", ""),
                "core.dispatched" if !call.is_empty() && v["source"] == key => {
                    tools.entry(key).or_default().begin(at, call)
                }
                "core.result" if !call.is_empty() => {
                    tools.entry(key).or_default().finish(at, "tool", call)
                }
                "core.dispatched" | "core.result" => trace.gaps = true,
                _ => {}
            }
        }
        if requests.is_empty() {
            trace.missing_turns += 1;
        }
        // Several notices can precede the same next encoded request. Use
        // the earliest one, and never carry a notice across a turn boundary.
        let starts: BTreeSet<_> = requests
            .values()
            .filter(|p| !p.invalid)
            .filter_map(|p| p.start)
            .collect();
        let mut previous = None;
        for &at in &self.notices {
            if let Some(&next) = starts.range(at..).next() {
                trace.notices_with_next_request += 1;
                if previous != Some(next) {
                    trace.next_requests += 1;
                    a.spans.push(Span {
                        start: at,
                        end: next,
                        kind: "afterNotice",
                    });
                    previous = Some(next);
                }
            }
        }
        let role = a.roles.entry(w.duty.clone()).or_default();
        for (tool, pairs) in [(false, requests), (true, tools)] {
            for pair in pairs.into_values() {
                let Some(start) = pair.start.filter(|_| !pair.invalid) else {
                    trace.gaps = true;
                    continue;
                };
                if tool {
                    trace.tool_calls += 1;
                } else {
                    trace.requests += 1;
                    role.requests += 1;
                }
                let Some((end, state)) = pair.end else {
                    trace.gaps |= self.complete.is_some();
                    continue;
                };
                match state {
                    "tool" => trace.returned += 1,
                    "completed" => trace.completed += 1,
                    "streamFailed" => trace.stream_failed += 1,
                    "responseFailed" => trace.response_failed += 1,
                    _ => unreachable!(),
                }
                if matches!(state, "streamFailed" | "responseFailed") {
                    role.request_failures += 1;
                    a.spans.push(Span {
                        start,
                        end,
                        kind: "failedRequest",
                    });
                }
                a.spans.push(Span {
                    start,
                    end,
                    kind: if tool { "tool" } else { "request" },
                });
            }
        }
        Ok(())
    }
}

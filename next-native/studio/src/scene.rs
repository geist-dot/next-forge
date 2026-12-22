//! Lazy projection. No window, device or timer owned by a conversation.
use crate::board::Board;
use next_native::live::{Cue, Instance, Kind, Sample, project};
use serde_json::{Value, json};
fn track(e: &Value) -> &str {
    e["lane"]
        .as_str()
        .or_else(|| e["target"].as_str())
        .or_else(|| e["actor"].as_str())
        .unwrap_or("")
}
pub fn describe(b: &Board) -> Value {
    let mut lanes = std::collections::BTreeMap::new();
    for e in &b.events {
        let i = lanes.len();
        lanes.entry(track(e)).or_insert(i);
    }
    let state = b.state();
    json!({"seq":b.seq(),"sessions":state["sessions"],"assignments":state["scopes"],"connections":state["relations"],
        "deliveries":state["mail"],"artifacts":state["selected"],"events":b.events,"stride":16,
        "context":state["items"],"releases":state["releases"],"lanes":lanes,
        "layout":["float32","uint32","uint32","uint32"],"picking":"events[index-1], 0: background",
        "views":["timeline","relations","dependencies"],"exampleShader":"samples/timeline.wgsl"})
}
pub fn binary(b: &Board) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 * b.events.len());
    let mut lanes = std::collections::BTreeMap::new();
    for (n, e) in b.events.iter().enumerate() {
        let index = lanes.len() as u32;
        let lane = *lanes.entry(track(e)).or_insert(index);
        let kind = match e["op"].as_str().unwrap_or("") {
            "start" => Kind::Request,
            "finish" => Kind::Output,
            "grant" | "revoke" | "restrict" => Kind::Gate,
            "handoff" | "redirect" => Kind::Decision,
            "release" => Kind::Released,
            "verify" => Kind::Verified,
            "post" => Kind::Advice,
            "propose" => Kind::Tool,
            "ack" => Kind::Ack,
            _ => Kind::Progress,
        };
        let sample = Sample {
            seq: n as u64,
            cue: Cue {
                kind,
                tick: n as u64,
                ..Default::default()
            },
        };
        let mut p = [Instance::default()];
        project(
            &[sample],
            lane,
            0,
            b.events.len().saturating_sub(1).max(1) as u64,
            &mut p,
        );
        for word in [p[0].x.to_bits(), lane, kind as u32, n as u32] {
            out.extend(word.to_le_bytes())
        }
    }
    out
}

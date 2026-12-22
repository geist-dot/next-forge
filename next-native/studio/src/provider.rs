use anyhow::{Context, Result, bail, ensure};
use next_native::live::{Cue, Kind, Publisher};
use serde_json::{Value as V, json};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::time::Instant;

pub fn tools() -> V {
    json!([{"type":"namespace","name":"next","description":"Local NEXT workspace operations",
        "tools":[{"type":"function","name":"propose","description":"Submit a complete UTF-8 file in the current workspace. Pass raw source as text. No nested JSON.",
        "parameters":{"type":"object","properties":{"id":{"type":"string"},"path":{"type":"string"},"base":{"type":"string"},"text":{"type":"string"}},"required":["id","path","base","text"],"additionalProperties":false},"strict":true},
        {"type":"function","name":"act","description":"Execute one authorized operation. Encode its JSON object as a string in command. Do not send actor or credentials.",
        "parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false},"strict":true}]}])
}
fn decode(item: &V) -> Result<V> {
    let mut args: V =
        serde_json::from_str(item["arguments"].as_str().context("missing arguments")?)?;
    if item["name"] == "propose" {
        ensure!(
            args.as_object().is_some_and(|o| o.len() == 4)
                && ["id", "path", "base", "text"]
                    .iter()
                    .all(|k| args[k].is_string()),
            "invalid file fields"
        );
        args["op"] = json!("propose");
        return Ok(args);
    }
    let command: V = serde_json::from_str(args["command"].as_str().context("missing command")?)?;
    ensure!(command.is_object(), "missing operation");
    Ok(command)
}
pub fn parse_reader(input: impl Read, mut on_event: impl FnMut(u64, Kind)) -> Result<V> {
    let t = Instant::now();
    let mut buf = BufReader::new(input.take(32 * 1024 * 1024));
    let mut line = String::new();
    let mut n = 0;
    let mut data = String::new();
    loop {
        line.clear();
        let eof = buf.read_line(&mut line)? == 0;
        let s = line.trim_end_matches(['\r', '\n']);
        if let Some(chunk) = s.strip_prefix("data:") {
            data.push_str(chunk.trim_start());
            data.push('\n');
            continue;
        }
        if !s.is_empty() {
            continue;
        }
        if !data.is_empty() {
            if data.trim() == "[DONE]" {
                break;
            }
            let ev: V = serde_json::from_str(&data).context("invalid event")?;
            data.clear();
            n += 1;
            on_event(
                n,
                match ev["type"].as_str() {
                    Some("response.created") => Kind::Request,
                    Some(
                        "response.function_call_arguments.delta"
                        | "response.function_call_arguments.done",
                    ) => Kind::Tool,
                    Some(
                        "response.output_text.delta"
                        | "response.output_text.done"
                        | "response.completed",
                    ) => Kind::Output,
                    Some("response.failed" | "error" | "response.incomplete") => Kind::Failure,
                    _ => Kind::Progress,
                },
            );
            match ev["type"].as_str() {
                Some("response.completed") => {
                    let r = &ev["response"];
                    ensure!(
                        r["status"].as_str().is_none_or(|x| x == "completed"),
                        "completion status missing"
                    );
                    let output = r["output"].as_array().context("missing completed items")?;
                    let mut text = String::new();
                    let mut calls = vec![];
                    for item in output {
                        match item["type"].as_str() {
                            Some("message") => {
                                for part in item["content"].as_array().context("invalid message")? {
                                    if part["type"] == "output_text" {
                                        text.push_str(part["text"].as_str().unwrap_or_default())
                                    }
                                }
                            }
                            Some("function_call") => {
                                ensure!(
                                    matches!(item["name"].as_str(), Some("act" | "propose"))
                                        && item["namespace"].as_str().is_none_or(|s| s == "next"),
                                    "unrecognized tool"
                                );
                                // Record completed usage even for malformed arguments. Invalid
                                // commands never execute. No guesswork or automatic replay.
                                let command = decode(item)
                                    .unwrap_or_else(|_| json!({"op":"invalid_arguments"}));
                                calls.push(json!({"id":item["call_id"],"command":command}));
                            }
                            _ => {}
                        }
                    }
                    ensure!(!text.is_empty() || !calls.is_empty(), "empty reply");
                    return Ok(
                        json!({"completed":true,"response":r["id"],"text":text,"calls":calls,"events":n,"usage":r["usage"],"streamUs":t.elapsed().as_micros()}),
                    );
                }
                Some("response.failed" | "error" | "response.incomplete") => bail!(
                    "inference failed or incomplete, code {:?}",
                    ev["code"].as_str()
                ),
                _ => {}
            }
        }
        if eof {
            break;
        }
    }
    bail!("stream ended before completion")
}
pub fn infer(payload: &V, publisher: Option<Arc<Publisher>>) -> Result<V> {
    let t = Instant::now();
    let encoded = serde_json::to_vec(payload)?;
    let digest = crate::board::hash(&encoded);
    let mut received = crate::account::stream(&encoded)?;
    let headers_us = t.elapsed().as_micros();
    let mut result = parse_reader(received.as_reader(), |n, kind| {
        if let Some(p) = publisher.as_ref() {
            p.emit(Cue {
                kind,
                tick: crate::board::now(),
                reference: n,
                ..Default::default()
            });
        }
    })?;
    result["headersUs"] = json!(headers_us);
    result["requestSHA256"] = json!(digest);
    result["elapsedUs"] = json!(t.elapsed().as_micros());
    Ok(result)
}
pub fn probe(model: &str) -> Result<V> {
    ensure!(
        crate::account::models()?.iter().any(|m| m == model),
        "not in account catalog"
    );
    let v = json!({"model":model,"store":false,"stream":true,
        "instructions":"You are an integration test. Output exactly one next.act tool call. No explanation.",
        "tools":tools(),"input":[{"role":"user","content":"Use next.act with the JSON string {\"op\":\"ping\"}."}]});
    let r = infer(&v, None)?;
    ensure!(r["calls"][0]["command"]["op"] == "ping", "tool unavailable");
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_file_submission_preserves_quotes_and_newlines() {
        let text = "fn main() {\n println!(\"{x:?}\\n\");\n}\n中";
        let args = json!({"id":"x","path":"x.rs","base":"new","text":text});
        let cmd = decode(&json!({"name":"propose","arguments":args.to_string()})).unwrap();
        assert_eq!(cmd["text"], text);
        assert_eq!(cmd["op"], "propose");
        let mut bad = args;
        bad["scope"] = json!("other");
        assert!(decode(&json!({"name":"propose","arguments":bad.to_string()})).is_err());
    }
    #[test]
    fn malformed_legacy_tool_retains_completed_usage() {
        let ev = json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":8},"output":[{"type":"function_call","name":"act","call_id":"id","arguments":json!({"command":"{"}).to_string()}]}});
        let buf = format!("data: {ev}\n\n");
        let reply = parse_reader(buf.as_bytes(), |_, _| {}).unwrap();
        assert_eq!(reply["usage"]["input_tokens"], 8);
        assert_eq!(reply["calls"][0]["command"]["op"], "invalid_arguments");
    }
}

//! Local app-server test double. Only responds to Forge's isolated fixture protocol.
//! Produces no tool effects, opens no network connections or real model sessions.
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn main() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let home = cwd.ancestors().nth(3).unwrap();
    anyhow::ensure!(home.join("relay.test").is_file() && cwd.ends_with("project"));
    let thread = cwd.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let turn = format!("t-{thread}");
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for line in std::io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&line?)?;
        let r = match v["method"].as_str().unwrap() {
            "initialize" => json!({}),
            "initialized" => continue,
            "thread/start" => {
                json!({"thread":{"id":thread},"approvalPolicy":"never","model":v["params"]["model"],"modelProvider":"fixture","sandbox":{"type":"workspaceWrite"},"cwd":cwd})
            }
            "turn/start" => json!({"turn":{"id":turn}}),
            _ => anyhow::bail!("invalid relay method"),
        };
        writeln!(out, "{}", json!({"id":v["id"],"result":r}))?;
        out.flush()?;
        if v["method"] == "turn/start" {
            break;
        }
    }
    writeln!(
        out,
        "{}",
        json!({"method":"turn/started","params":{"threadId":thread,"turn":{"id":turn,"status":"inProgress"}}})
    )?;
    out.flush()?;
    let timeout = Instant::now() + Duration::from_secs(80);
    let start = home.join("release.json");
    while !start.is_file() {
        anyhow::ensure!(Instant::now() < timeout, "start expired");
        thread::sleep(Duration::from_millis(30));
    }
    let spec: Value = serde_json::from_slice(&std::fs::read(start)?)?;
    let epoch = spec["start"].as_u64().unwrap();
    let duration = spec["seconds"].as_u64().unwrap();
    let hz = spec["hz"].as_u64().unwrap();
    let size = spec["size"].as_u64().unwrap() as usize;
    let start = Instant::now() + Duration::from_millis(epoch.saturating_sub(now()));
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    let mut received = Vec::new();
    let mut interrupted = false;
    if spec["controls"] == true {
        thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let Ok(cmd) = serde_json::from_str::<Value>(&line) else {
                    break;
                };
                if tx.send(cmd).is_err() {
                    break;
                }
            }
        });
    }
    let mut reader = forge_observer::StreamMeter::default();
    let mut lag = 0;
    let mut sample = String::new();
    for n in 0..1024 {
        sample.push_str(&format!(
            "[builder] component=tests shard={n:04} step=check expected=321 actual=321 status=ok\n"
        ));
    }
    for i in 0..duration * hz {
        let deadline = start + Duration::from_micros(i * 1_000_000 / hz);
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
        while let Ok(cmd) = rx.try_recv() {
            let accepted = now();
            let p = &cmd["params"];
            anyhow::ensure!(p["threadId"] == thread);
            let result = match cmd["method"].as_str() {
                Some("turn/steer") => {
                    anyhow::ensure!(p["expectedTurnId"] == turn);
                    received
                        .push(json!({"kind":"steer","at":accepted,"tag":p["input"][0]["text"]}));
                    json!({"turnId":turn})
                }
                Some("turn/interrupt") => {
                    anyhow::ensure!(p["turnId"] == turn);
                    received.push(json!({"kind":"cancel","at":accepted}));
                    interrupted = true;
                    json!({})
                }
                _ => anyhow::bail!("unexpected control"),
            };
            writeln!(out, "{}", json!({"id":cmd["id"],"result":result}))?;
            out.flush()?;
        }
        if interrupted {
            break;
        }
        if i % hz == 0 {
            writeln!(
                out,
                "{}",
                json!({"method":"item/mcpToolCall/progress","params":{"threadId":thread,"turnId":turn,"itemId":"build","message":format!("probe-{}",i/hz),"sent":now()}})
            )?;
        }
        lag = lag.max(deadline.elapsed().as_millis());
        let mut s = format!("{thread} {i:09} ");
        s.push_str(&sample[..size - s.len()]);
        reader.add(s.as_bytes());
        writeln!(
            out,
            "{}",
            json!({"method":"item/commandExecution/outputDelta","params":{"threadId":thread,"turnId":turn,"itemId":"build","delta":s}})
        )?;
        out.flush()?;
    }
    std::fs::write(
        cwd.parent().unwrap().join("expected.json"),
        serde_json::to_vec(
            &json!({"source":reader.count(),"controls":received,"lagMax":lag,"elapsed":start.elapsed().as_millis()}),
        )?,
    )?;
    writeln!(
        out,
        "{}",
        json!({"method":"item/completed","params":{"threadId":thread,"turnId":turn,"item":{"id":"build","type":"commandExecution","status":if interrupted {"declined"} else {"completed"},"exitCode":if interrupted {1} else {0}}}})
    )?;
    writeln!(
        out,
        "{}",
        json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":if interrupted {"interrupted"} else {"completed"}}}})
    )?;
    out.flush()?;
    Ok(())
}

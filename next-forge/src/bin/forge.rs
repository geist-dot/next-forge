#[path = "forge/mcp.rs"]
mod mcp;
#[path = "forge/mission.rs"]
mod mission;
use next_forge::{call, init};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
fn main() -> anyhow::Result<()> {
    init()?;
    let mut args = std::env::args().skip(1);
    if let Some(cmd) = args.next() {
        if cmd == "mission" {
            return mission::cli(args.collect());
        }
        if cmd == "mission-mcp" {
            let id = args
                .next()
                .filter(|_| args.next().is_none())
                .ok_or_else(|| anyhow::anyhow!("forge mission-mcp MISSION_ID"))?;
            return mission::serve(&id);
        }
        if cmd == "mcp" {
            return mcp::serve(
                args.next()
                    .ok_or_else(|| anyhow::anyhow!("forge mcp WORK_ID"))?,
            );
        }
        if cmd == "watch" {
            let id = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("forge watch WORK_ID [cursor]"))?;
            let mut cursor: i64 = args.next().unwrap_or_default().parse().unwrap_or_default();
            loop {
                let batch = call(&json!({"cmd":"events","id":id,"after":cursor}))?;
                for row in batch["events"].as_array().unwrap() {
                    println!("{row}");
                }
                io::stdout().flush()?;
                let after = batch["cursor"].as_i64().unwrap();
                if after == cursor {
                    std::thread::sleep(std::time::Duration::from_millis(240));
                }
                cursor = after;
            }
        }
        if cmd == "calls" || cmd == "reconcile" {
            let id = args
                .next()
                .ok_or_else(|| anyhow::anyhow!("forge {cmd} ID [REV]"))?;
            let rev = args.next().map(|n| n.parse::<u64>()).transpose()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&call(&json!({"cmd":cmd,"id":id,"rev":rev}))?)?
            );
            return Ok(());
        }
        if cmd == "state" || cmd == "info" {
            println!("{}", call(&json!({"cmd":cmd}))?);
            return Ok(());
        }
        anyhow::bail!(
            "forge mission help | mission-mcp ID | mcp ID | info | state | watch ID [cursor] | calls ID [rev] | reconcile ID rev | 通过 stdin 读写 JSON Lines"
        )
    }
    next_forge::profiles::preload();
    for l in io::stdin().lock().lines() {
        let line = l?;
        let a = serde_json::from_str::<Value>(line.trim_start_matches('\u{feff}'))
            .map_err(anyhow::Error::from)
            .and_then(|v| call(&v));
        println!(
            "{}",
            match a {
                Ok(v) => json!({"ok":true,"result":v}),
                Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
            }
        );
        io::stdout().flush()?;
    }
    Ok(())
}

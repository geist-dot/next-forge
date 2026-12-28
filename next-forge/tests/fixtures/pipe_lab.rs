//! Minimal stdio peer for qa/pipe_eof.py. Only the model side is scripted.
use serde_json::{Value, json};
use std::{
    env, fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn receive() -> Value {
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn main() {
    assert_eq!(env::args().nth(1).as_deref(), Some("app-server"));
    assert!(Path::new("BRIEF.md").is_file());
    assert_eq!(receive()["method"], "initialize");
    println!("{}", json!({"id":1,"result":{}}));
    assert_eq!(receive()["method"], "initialized");
    let open = receive();
    let params = &open["params"];
    let review = params["sandbox"] == "read-only";
    let resume = open["method"] == "thread/resume";
    if resume {
        assert!(!review);
        assert_eq!(params["threadId"], "lead");
    }
    let thread = if review { "review" } else { "lead" };
    let turn = if resume { "second" } else { "first" };
    println!(
        "{}",
        json!({"id":2,"result":{"thread":{"id":thread},"approvalPolicy":"never",
        "model":params["model"],"modelProvider":"fixture","cwd":params["cwd"],
        "sandbox":{"type":if review {"readOnly"} else {"workspaceWrite"}}}})
    );
    assert_eq!(receive()["method"], "turn/start");
    println!("{}", json!({"id":3,"result":{"turn":{"id":turn}}}));
    println!(
        "{}",
        json!({"method":"turn/started","params":{"threadId":thread,"turn":{"id":turn}}})
    );

    let tool = |name: &str, args: Value| {
        println!(
            "{}",
            json!({"id":name,"method":"item/tool/call","params":{
            "threadId":thread,"turnId":turn,"callId":name,"tool":name,"arguments":args}})
        );
        let reply = receive();
        assert_eq!(reply["result"]["success"], true);
        serde_json::from_str::<Value>(reply["result"]["contentItems"][0]["text"].as_str().unwrap())
            .unwrap()
    };
    let context = tool("forge_mission_context", json!({}));
    if review {
        let found = fs::read_to_string("result.txt").unwrap() == "second";
        let status = if found { "pass" } else { "fail" };
        let reply = tool(
            "forge_verdict",
            json!({"checks":[{"criterion":context["criteria"][0],
            "status":status,"actual":format!("second round present = {found}"),"evidence":"result.txt"}]}),
        );
        assert_eq!(reply["recorded"], true);
    } else {
        if resume {
            assert_eq!(context["reviewFeedback"]["checks"][0]["status"], "fail");
            assert_eq!(fs::read_to_string("result.txt").unwrap(), "first");
        }
        // Do not finish the turn until the parent has checked *both* pipes.
        let dir = env::current_exe().unwrap();
        fs::write(dir.with_file_name(format!("{turn}.ready")), b"").unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !dir.with_file_name(format!("{turn}.go")).is_file() {
            assert!(
                Instant::now() < deadline,
                "test driver did not release the turn"
            );
            thread::sleep(Duration::from_millis(25));
        }
        fs::write("result.txt", turn).unwrap();
    }
    println!(
        "{}",
        json!({"method":"turn/completed","params":{
        "threadId":thread,"turn":{"id":turn,"status":"completed"}}})
    );
}

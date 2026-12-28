"""Managed mission console and stdio MCP smoke test. Only held, local lab work.

From sui run python -B next-forge/qa/mission_mcp.py <absolute folder of both binaries>.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
from uuid import uuid4

from test_files import stage, launch
from test_lifecycle import digest, write_json

ROOT = Path(__file__).resolve().parents[1]


def check(ok, what):
    if not ok:
        raise AssertionError(what)


def key():
    return uuid4().hex


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    args = parser.parse_args()
    if not args.binaries.is_absolute():
        parser.error("absolute binary folder required")
    source = args.binaries.resolve(strict=True)
    engine = (ROOT/"dist/engine/bin/codex.exe").resolve(strict=True)
    out = Path(os.environ.get("FORGE_QA_SCRATCH", ROOT/"qa-results")).resolve() / ("mission-mcp-" + key())
    run = stage(out, source, engine)
    print("TEST", run.output, flush=True)
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith("NEXT_FORGE_") and k.upper() != "FORGE_MISSION_TOKEN"}
    env.update(NEXT_FORGE_HOME=str(out/"home"), NEXT_FORGE_CODEX=str(engine), NEXT_FORGE_PARALLEL="1")
    result = dict(run=run.id, source=str(source), mode="lab", passed=False,
                  binaries={n: digest(out/n) for n in ("forge.exe", "next-forge.exe")}, cases=[])
    secrets = []

    def invoke(*command, data="", token=None, reject=False):
        child_env = env.copy()
        if token:
            child_env["FORGE_MISSION_TOKEN"] = token
        with launch(out, [out/"forge.exe", *command], cwd=out, env=child_env, stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf8") as child:
            try:
                stdout, stderr = child.communicate(data, timeout=20)
            except subprocess.TimeoutExpired:
                child.kill()
                child.communicate()
                raise
        check(all(t not in stdout + stderr for t in secrets), "credential exposed")
        check((child.returncode != 0) == reject, "unexpected process status for " + command[0])
        return stdout

    def cli(*args):
        return json.loads(invoke("mission", "--json", *args))

    def rpc(method, number, **params):
        return dict(id=number, jsonrpc="2.0", method=method, params=params)

    def batch(mid, token, calls):
        rows = [rpc("initialize", 1, protocolVersion="2025-06-18"),
                dict(jsonrpc="2.0", method="notifications/initialized"), rpc("tools/list", 2)]
        for n, (tool, fields, _) in enumerate(calls, 3):
            rows.append(rpc("tools/call", n, name=tool, arguments=fields))
        data = "".join(json.dumps(r) + "\n" for r in rows)
        text = invoke("mission-mcp", mid, data=data, token=token)
        replies = [json.loads(line) for line in text.splitlines()]
        check([r["id"] for r in replies] == list(range(1, 3 + len(calls))), "unexpected response ids")
        check(replies[0]["result"]["protocolVersion"] == "2025-06-18", "initialize failed")
        names = {t["name"] for t in replies[1]["result"]["tools"]}
        check(all(n.startswith("forge_mission_") for n in names), "unrelated tool advertised")
        check({"forge_mission_status", "forge_mission_submit", "forge_mission_post"} <= names,
              "missing external collaboration tools")
        values = []
        for (tool, _, reject), row in zip(calls, replies[2:]):
            body = row["result"]
            check(body["isError"] == reject, "unexpected response for " + tool)
            result["cases"].append(dict(tool=tool, rejected=reject))
            if not reject:
                value = json.loads(body["content"][0]["text"])
                check(value["id"] == mid and "token" not in value, "wrong mission or token in output")
                values.append(value)
        return names, values

    mids = []
    try:
        check("forge mission lab" in invoke("mission", "help"), "help is unavailable")
        for external in (True, False):
            flags = ["--external"] if external else []
            created = cli("lab", *flags, "--peer", "--held")
            mids.append(created["id"])
            check(created["phase"] == "held", "lab must stay held")
        result["missions"] = mids
        first, peer = mids
        check({row["id"] for row in cli("list")} == set(mids), "mission list differs")
        for mid in mids:
            secret = invoke("mission", "bind", mid).strip()
            check(len(secret) == 64 and secret.isalnum(), "bind did not return a single secret")
            secrets.append(secret)
        invoke("mission-mcp", first, reject=True)
        invoke("mission-mcp", peer, token=secrets[0], reject=True)
        state = cli("status", first)
        check(state["phase"] == "held" and state["mode"] == "lab", "unexpected console mode")
        post = dict(op=key(), epoch=state["epoch"], text="仅在收件箱留下记录，暂不启动。")
        names, values = batch(first, secrets[0], [
            ("forge_mission_status", {}, False),
            ("forge_mission_pickup", {}, True),
            ("forge_mission_post", post, False),
            ("forge_mission_post", post, False),
            ("forge_mission_post", dict(post, text="同号异文"), True),
            ("forge_mission_status", dict(id=peer), True),
            ("forge_mission_status", dict(cmd="state"), True),
            ("forge_mission_status", dict(token="ignored"), True),
            ("forge_mission_post", dict(post, op=key(), epoch=0), True),
            ("forge_mission_bind", {}, True),
            ("forge_mission_list", {}, True),
            ("forge_mission_revoke", {}, True),
            ("forge_mission_handoff", {}, True),
            ("forge_mission_new", {}, True),
            ("forge_calls", {}, True),
            ("forge_mission_status", {}, False),
        ])
        check({"forge_mission_approve","forge_mission_answer","forge_mission_pickup"} <= names,
              "missing controller tools")
        check(values[1] == values[2], "post replay did not return original receipt")
        check(values[-1]["phase"] == "held" and not values[-1]["submission"], "post changed work state")
        sample = run.output / "acceptance.md"
        sample.write_text("本地导入一份验收样例。", encoding="utf8")
        cli("submit", first, str(sample))
        check(cli("status", first)["submission"]["sha256"] == digest(sample), "local import mismatch")
        role = cli("status", peer)
        artifact = dict(epoch=role["epoch"], name="peer.md", text="检查可插拔的对局演示入口。")
        only, partner = batch(peer, secrets[1], [
            ("forge_mission_status", {}, False),
            ("forge_mission_pickup", {}, True),
            ("forge_mission_cancel", dict(op=key(), epoch=role["epoch"]), True),
            ("forge_mission_submit", dict(artifact, op=key(), name="../out.md"), True),
            ("forge_mission_submit", dict(artifact, op=key()), False),
            ("forge_mission_status", {}, False),
        ])
        check(partner[-1]["submission"]["name"] == "peer.md", "collaboration artifact missing")
        check(only == {"forge_mission_status", "forge_mission_post", "forge_mission_submit"},
              "peer received controller tools")
        check(cli("status", peer)["phase"] == "held", "peer control was accepted")
        invoke("mission","handoff",peer,reject=True)
        before = cli("status", peer)
        cli("handoff", peer, "--confirm")
        invoke("mission-mcp",peer,token=secrets[1],reject=True)
        now = cli("status",peer)
        check(now["owner"] == "external" and now["phase"] == "held"
              and now["submission"] == before["submission"] and now["lead"] == before["lead"],
              "handoff changed the underlying work")
        fresh = cli("bind",peer)["token"]
        secrets.append(fresh)
        controller, _ = batch(peer, fresh, [("forge_mission_status",{},False)])
        check("forge_mission_approve" in controller, "new binding did not receive control")
        cli("revoke",peer)
        invoke("mission-mcp",peer,token=fresh,reject=True)
        check(cli("status",peer)["owner"] == "codex", "control did not return to Codex")
        rotated = cli("bind", first)["token"]
        check(rotated != secrets[0], "credential did not rotate")
        secrets.append(rotated)
        invoke("mission-mcp", first, token=secrets[0], reject=True)
        batch(first, rotated, [("forge_mission_status", {}, False)])
        result["passed"] = True
    except BaseException as error:
        result["failure"] = type(error).__name__
        raise
    finally:
        try:
            for mid in mids:
                check(cli("cancel", mid)["phase"] == "cancelled", "failed to cancel held mission")
            result["cancelled"] = len(mids)
        except BaseException:
            result["passed"] = False
            raise
        finally:
            write_json(run.output/"mission-mcp.json", result)
    print("PASS held lab, scoped MCP, replay, rotation, peer role and cancellation", flush=True)


if __name__ == "__main__":
    main()

"""Checks on the real sealed files and the verifier's retained Run records."""
import hashlib
import json
from pathlib import Path
import re
import shutil

from mission import ROOT, require
from test_lifecycle import digest, plain
from verification.install import PLAN

# The fixture tool edits a root file, as in structure_lab. Only this path is
# writable; the independent Cargo test remains part of the immutable seed.
SAMPLE = Path("order.rs")
REQUIRED = Path("src/mission/verification/required.txt")
RULES = ["订单总额按金额求和", "独立核对所交实现和同版测试结果"]
SEED_TEST = """include!("../../order.rs");
#[test]
fn order_uses_amounts_not_count() {
    assert_eq!(total(&[4, 7]), 11);
    assert_eq!(total(&[]), 0);
}
"""


def snapshot(path):
    return {str(p.relative_to(path)): digest(plain(p)) for p in plain(path).rglob("*") if p.is_file()}


def seed(path):
    # Do not import an existing checkout, build output, user configuration or secrets.
    source = ROOT.parent
    files = [Path("next-forge") / REQUIRED]
    files.extend(Path("next-forge") / v for v in ("Cargo.lock", "Cargo.toml", "observer/Cargo.toml",
                 "qa/io_relay.rs", "qa/verification/runner.py", "qa/verification/desk.py",
                 "qa/resume_study/seed/check.py"))
    files.extend(Path(v) for v in (
        "companion-rust/profiles/goal/Goal.txt", "companion-rust/profiles/native-blocks.json",
        "companion-rust/profiles/profiles.json", "companion-rust/crates/runtime/src/prompts.rs",
        "next-native-isolated/qa/run_tests.py", "next-native-isolated/qa/test_lifecycle.py"))
    for p in ("src", "observer/src", "tests"):
        files.extend(f.relative_to(source) for f in (ROOT / p).rglob("*")
                     if f.is_file() and f.suffix in {".rs", ".wgsl"})
    for f in files:
        (path / f).parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(plain(source / f), path / f)
    with (path / "next-forge/tests/verification_order.rs").open("x", encoding="utf8") as f:
        f.write(SEED_TEST)
    require(not (path / SAMPLE).exists() and not (path / "next-forge/tests/fixtures/order.rs").exists(),
            "unexpected previous implementation")
    return snapshot(path)


def read(file):
    return json.loads(plain(file).read_bytes())


def private_cleanup(run):
    """Read only this lab's attempt directories. Never guess whether a lease is live."""
    attempts = {}
    parent = run.output / "home/v"
    if not parent.exists():
        return attempts
    for entry in plain(parent).iterdir():
        require(re.fullmatch("[0-9a-f]{32}", entry.name), "unexpected verification directory")
        base = plain(entry)
        left = []
        for ledger, folder in (("inner", "suite"), ("outer", "copy")):
            if (base / ledger).exists():
                left.extend(str(p.relative_to(base)) for p in plain(base / ledger).iterdir())
            if (base / folder).exists():
                left.extend(str(p.relative_to(base)) for p in plain(base / folder).iterdir()
                            if p.name.startswith(".next-work-"))
        attempts[entry.name] = left
    return attempts


def fingerprint(obj):
    return hashlib.sha256(json.dumps(obj, sort_keys=True, ensure_ascii=False,
                                     separators=(",", ":")).encode()).hexdigest()


def validate_edit(events, lead, staged, proof, previous):
    """Bind a single real patch and its pre-seal readback to this tested version."""
    def rows(kind):
        return [e for e in events if e["kind"] == kind and e["work"] == lead["id"]
                and e["rev"] == staged["rev"]]

    (sent,) = [e for e in rows("request.observed") if "editRequest" in e["data"]]
    (received,) = [e for e in rows("request.observed") if "editResult" in e["data"]]
    proposal = sent["data"]["editRequest"]
    result = received["data"]["editResult"]
    message = proposal["item"]
    call = message["call_id"]
    patch = (message["input"] if message["type"] == "custom_tool_call"
             else json.loads(message["arguments"])["input"])
    (bound,) = rows("thread.bound")
    (grant,) = [e for e in rows("guard.request") if e["data"]["tool"] == "apply_patch"]
    (decision,) = [e for e in rows("guard.decision") if e["data"]["span"] == grant["data"]["span"]]
    changes = [e for e in rows("item/completed") if e["data"]["payload"].get("type") == "fileChange"]
    require(len(changes) == 1 and changes[0]["data"]["payload"]["status"] == "completed",
            "missing successful real edit")
    change = changes[0]
    payload = change["data"]["payload"]
    (effect,) = payload["changes"]
    (measured,) = rows("files.measured")
    cwd = plain(Path(lead["path"]))
    target = cwd / Path(effect["path"].removeprefix("\\\\?\\"))
    require(bound["data"]["policy"] == "workspaceWrite" and bound["data"]["approval"] == "never"
            and plain(Path(bound["data"]["cwd"])).samefile(cwd)
            and Path(proposal["cwd"]) == cwd and target == cwd / SAMPLE
            and Path(proposal["path"]) == Path(result["path"]) == SAMPLE
            and message["name"] == "apply_patch" and received["data"]["patchResult"]
            and call == grant["data"]["call"] == payload["id"] == result["call"]
            and grant["data"]["scope"]["state"] == "inside" and decision["data"]["state"] == "granted"
            and decision["data"]["sha256"] == grant["data"]["sha256"] == proposal["inputSha256"]
            == hashlib.sha256(patch.encode()).hexdigest(), "wrong patch target, arguments or sandbox grant")
    require(sent["seq"] < grant["seq"] < decision["seq"] < change["seq"] == result["fileChange"]
            < received["seq"] < measured["seq"] < staged["seq"]
            and measured["data"]["round"]["changed"] == measured["data"]["changed"] == 1
            and measured["data"]["outsideScope"] == 0 and measured["data"]["digest"] == proof["digest"]
            and proposal.get("beforeSha256") == previous and result["sha256"] == proof["sha256"],
            "edit, readback, measurement and tested version do not agree")
    return sent


def suite_evidence(lines, receipt, passed):
    # Independent parse of the actual log, keyed by Cargo target, not by total.
    suites = {}
    active = None
    for line in map(str.strip, lines.splitlines()):
        if line.startswith(("Running ", "Doc-tests ")):
            label = line.partition(" (")[0]
            require(active is None and label not in suites, "overlapping or repeated suite")
            active = suites[label] = {}
        elif match := re.fullmatch(r"test (.+) \.\.\. (ok|FAILED|ignored.*)", line):
            name, outcome = match.groups()
            require(active is not None and name not in active, "duplicate or unbound result")
            active[name] = outcome
        elif line.startswith("test result: "):
            summary = re.match(r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;", line)
            require(active is not None and summary
                    and list(map(int, summary.groups()[1:])) ==
                    [list(active.values()).count(k) for k in ("ok", "FAILED")], "wrong suite totals")
            active = None
    require(active is None and suites["Running tests/archive.rs"].get(
            "binary_round_trip_and_archive_identity") == "ok", "archive identity test did not pass")
    require(suites["Running tests/verification_order.rs"].get("order_uses_amounts_not_count") ==
            ("ok" if passed else "FAILED"), "wrong order test")
    count = 0
    for group in (ROOT / REQUIRED).read_text("utf8").strip().split("\n\n"):
        label, *names = group.splitlines()
        if not passed and label == "Doc-tests next_forge":
            continue  # Cargo stops on the failed integration test.
        require(label in suites and all(suites[label].get(n) == "ok" for n in names),
                "missing named passes in " + label)
        count += len(names)
    if passed:
        require(receipt["checks"]["required"] == dict(sha256=digest(ROOT / REQUIRED), confirmed=count,
                passedBySuite={k: list(v.values()).count("ok") for k, v in suites.items()}),
                "required-check receipt differs from actual suite evidence")


def validate_run(run, state, staged, item, original, config, passed):
    ticket = item["ticket"]
    attempt = ticket["attempt"]
    result = item.get("result", item)
    receipt = result["receipt"]
    plan = ticket["plan"]
    base = plain(Path(item["path"]))
    home = plain(run.output / "home")
    require(base.samefile(plain(home / "v" / attempt)) and plan["id"] == PLAN
            and plan["configuration"] == digest(config) and plan["version"] == 1
            and plan["runner"] == digest(ROOT / "qa/verification/runner.py")
            and plan["requiredChecks"] == digest(ROOT / REQUIRED) == original[str(Path("next-forge") / REQUIRED)]
            and plan["entry"] == original[r"next-native-isolated\qa\run_tests.py"]
            and plan["lifecycle"] == original[r"next-native-isolated\qa\test_lifecycle.py"], "unbound plan")
    require(ticket["mission"] == state["id"] and ticket["lead"] == state["lead"]["id"]
            and ticket["seq"] == staged["seq"] and ticket["rev"] == staged["rev"]
            and ticket["digest"] == staged["data"]["digest"] and ticket["reviewBasis"], "wrong candidate")
    package = plain(Path(staged["data"]["path"]))
    require(package.parent == plain(home / "deliveries" / ticket["lead"]), "wrong delivery location")
    project = package / "project"
    files = snapshot(project)
    manifest = read(package / "MANIFEST.json")
    expected = dict(original)
    expected[str(SAMPLE)] = digest(project / SAMPLE)
    require(files == expected == manifest["files"] == read(base / "tested.json")
            and fingerprint(files) == manifest["digest"] == ticket["digest"]
            and digest(package / "MANIFEST.json") == staged["data"]["manifest"]
            and digest(base / "tested.json") == receipt["manifestSha256"], "wrong tested contents")
    body = (project / SAMPLE).read_text("utf8").strip()
    require(body == ("fn total(items: &[u32]) -> u32 { items.iter().copied().sum() }" if passed else
                     "fn total(items: &[u32]) -> u32 { items.len() as u32 }"), "wrong implementation")
    stamp = read(base / "run.json")
    require(stamp["ticket"] == ticket and stamp["run"] == receipt["run"]
            and result["exit"] == stamp["exit"] == receipt["exit"] == (0 if passed else 101)
            and digest(base / "run.json") == receipt["stampSha256"]
            and stamp["command"][:-1] == [read(config)["tools"]["cargo"]["path"], "test", "--locked",
                                           "--offline", "--release", "--target-dir"]
            and Path(stamp["command"][-1]).parent == base / "suite" / (".next-work-" + stamp["run"])
            and Path(stamp["cwd"]) == base / "copy" / (".next-work-" + stamp["outer"]) / "p/next-forge",
            "wrong invocation/exit")
    for name, token in (("suite", stamp["run"]), ("copy", stamp["outer"])):
        folder = base / name
        owner = folder / (".next-test-" + token + ".json")
        status = folder / ("status-" + token + ".json")
        cleanup = folder / ("cleanup-" + token + ".json")
        row = receipt[name]
        require(read(owner)["id"] == read(status)["id"] == read(cleanup)["id"] == token == row["id"]
                and read(owner)["suite"] == ("forge" if name == "suite" else "forge-copy")
                and read(status)["outcome"] == read(cleanup)["outcome"] == row["outcome"]
                == ("passed" if passed or name == "copy" else "failed")
                and read(cleanup)["cleanup"] == row["cleanup"] == "done"
                and not (folder / (".next-work-" + token)).exists()
                and [digest(p) for p in (owner, status, cleanup)] ==
                [row[k + "Sha256"] for k in ("owner", "status", "cleanup")], "wrong receipt " + name)
    log = base / "suite/forge.log"
    lines = log.read_text("utf8", errors="replace").replace("\\", "/")
    suite_evidence(lines, receipt, passed)
    require(digest(log) == receipt["logSha256"] and all(s in lines for s in
            ("Running unittests src/lib.rs", "Running unittests src/bin/forge.rs",
             "Running unittests src/main.rs", "Running tests/archive.rs",
             "Running tests/verification_order.rs", "test order_uses_amounts_not_count ... " +
             ("ok" if passed else "FAILED"))), "suite missing from actual log")
    require(("Doc-tests next_forge" in lines and "test result: FAILED" not in lines) if passed else
            ("test result: FAILED" in lines and "left: 2" in lines and "right: 11" in lines),
            "real order failure or full suite missing")
    require(item["state"] == receipt["state"] == ("passed" if passed else "failed"), "misclassified result")
    # Report the original locations. This check runs both before and after
    # external approval; neither pass may write to a receipt or a seal.
    return {"body": body, "sha256": expected[str(SAMPLE)], "run": stamp["run"], "attempt": attempt,
            "seal": str(package), "verification": str(base),
            "seq": ticket["seq"], "digest": ticket["digest"], "reviewBasis": ticket["reviewBasis"]}

"""Managed, no-model check of the installed light entry. Never starts the held mission."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

sys.dont_write_bytecode = True
from mission import ROOT, key, require
from structure_lab import VERSION, environment
from test_lifecycle import Run, digest, plain, recover, write_json


def check(run, folder):
    exe = plain(folder / "forge.exe")
    host = plain(folder / "next-forge.exe")
    settings = environment(run)
    settings.pop("NEXT_FORGE_HOME")
    settings.pop("NEXT_FORGE_CODEX")
    home = Path(settings["LOCALAPPDATA"]) / "NextForge-Light-preview7"
    project = run.work / "sample"
    project.mkdir()
    (project / "note.txt").write_text("original", encoding="utf8")
    with (run.output / "entry.log").open("wb") as log:
        opts = dict(cwd=run.work, env=settings, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)

        def cli(*args, data=None):
            return run.lease.run([exe, *args], **opts, input=data, stdout=subprocess.PIPE,
                                 encoding="utf8", timeout=20)

        info = json.loads(cli("info").stdout)
        require(info["version"] == VERSION and Path(info["home"]) == home and
                Path(info["codex"]) == folder / "engine/bin/codex.exe", "wrong preview or home")
        help_text = cli("mission", "help").stdout
        require("mission light" in help_text, "shortcut not discoverable")
        cancelled = cli("mission", "light", data=f"{project}\nEdit note\nRead it back\n\nCancel\n")
        require(cancelled.returncode != 0, "cancel should leave the wizard")
        engine = run.lease.popen([host, "--engine"], **opts, stdin=subprocess.DEVNULL, stdout=log)
        try:
            until = time.monotonic() + 15
            lock = home / "engine.lock"
            while not lock.exists() or not lock.stat().st_size:
                require(engine.poll() is None and time.monotonic() < until, "engine unavailable")
                time.sleep(.05)
            req = ("mission", "--json", "light", str(project), "Edit note", "--file", "note.txt",
                   "--criterion", "Read it back", "--held")
            require(cli(*req).returncode != 0, "missing confirmation accepted")
            result = json.loads(cli(*req, "--confirm").stdout)
            state = json.loads(cli("mission", "--json", "status", result["id"]).stdout)
            team = state["team"]
            facts = {k:team[k] for k in ("initialRoles","maxRoles","teamTurns","windowTurns","usedTurns")}
            facts.update({k:state[k] for k in ("phase","review","maxFixes","structure")})
            write_json(run.output / "entry.json", dict(version=VERSION, facts=facts,
                       binaries={p.name:digest(p) for p in (exe,host)}))
            require(facts == dict(initialRoles=1, maxRoles=6, teamTurns=10, windowTurns=10,
                    usedTurns=0, phase="held", review=True, maxFixes=2, structure="team"),
                    "incorrect light authorization")
            require(not state["lead"].get("thread"), "held mission opened a thread")
        finally:
            require(engine.wait(timeout=45) == 0, "engine did not close normally")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    folder = plain(parser.parse_args().folder.resolve(strict=True))
    require((folder/"forge-light-preview.flag").is_file(), "separate preview required")
    print("RECOVERY", recover(), flush=True)
    out = ROOT.parent / "work" / ("le-" + key()[:10])
    out.mkdir(parents=True)
    print(out, flush=True)
    with Run(out, suite="forge-light-entry") as run:
        check(run, folder)
    receipt = out / f"cleanup-{run.id}.json"
    if not receipt.exists():
        recover(only={run.id})
    status = json.loads(receipt.read_text(encoding="utf8"))
    require(status["outcome"] == "passed" and status["cleanup"] == "done" and
            not status["retained"], "cleanup incomplete")
    print("PASS", receipt, flush=True)


if __name__ == "__main__":
    main()

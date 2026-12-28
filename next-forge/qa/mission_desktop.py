"""Capture Forge's built-in desktop views against isolated offline missions.

From sui, run python -B next-forge/qa/mission_desktop.py <absolute binary folder>.
"""
import argparse
import os
from pathlib import Path
import struct
import subprocess

from mission import Lab, ROOT, key, pickup, require
from test_files import launch, stage
from test_lifecycle import digest, plain, write_json


def capture(out, env, name, view, report):
    source = out / "home/workbench.png"
    require(not source.exists(), "unexpected stale screenshot")
    with (out / (name + ".log")).open("xb") as log:
        process = launch(out, [out / "next-forge.exe"], cwd=out,
                         env=dict(env, NEXT_FORGE_CAPTURE=view),
                         creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
                         stdout=log, stderr=subprocess.STDOUT)
        try:
            require(process.wait(timeout=45) == 0, "desktop failed on " + name)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=10)
            raise
    image = out / (name + ".png")
    plain(source).rename(image)
    with image.open("rb") as f:
        header = f.read(24)
    require(header[:8] == b"\x89PNG\r\n\x1a\n" and header[12:16] == b"IHDR", "invalid PNG")
    width, height = struct.unpack(">II", header[16:24])
    require(width > 0 and height > 0, "empty screenshot")
    report["screens"].append(dict(file=image.name, view=view, width=width, height=height,
                                  sha256=digest(image)))
    print("CAPTURE", image, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    args = parser.parse_args()
    if not args.binaries.is_absolute():
        parser.error("absolute binary folder required")
    source = args.binaries.resolve(strict=True)
    engine = (ROOT / "dist/engine/bin/codex.exe").resolve(strict=True)
    out = Path(os.environ.get("FORGE_QA_SCRATCH", ROOT / "qa-results")).resolve() / ("desktop-" + key())
    with stage(out, source, engine) as run:
        print("TEST", run.output, flush=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith("NEXT_FORGE_")}
        env.pop("FORGE_MISSION_TOKEN", None)
        env.update(NEXT_FORGE_HOME=str(out / "home"), NEXT_FORGE_CODEX=str(engine), NEXT_FORGE_PARALLEL="1")
        report = dict(run=run.id, source=str(source), mode="lab", screens=[], passed=False,
                      binaries={name: digest(out / name) for name in ("forge.exe", "next-forge.exe")})
        try:
            capture(out, env, "01-home", "home", report)
            process = launch(out, [out / "forge.exe"], cwd=out, env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf8")
            try:
                lab = Lab(process, run.output)
                lab.create("codex", peer=False, review=True, held=False)
                capture(out, env, "02-progress", "progress", report)
                done = lab.wait("delivered")
                require(done["fixes"] == 1 and done.get("reviewer"), "missing review or automatic repair")
                pickup(lab, done)
                report["delivered"] = lab.id
                capture(out, env, "03-delivered", "progress", report)
                capture(out, env, "04-board", "board", report)
                lab.create("external", peer=True, review=False, held=True)
                lab.secret = lab.change("bind")["token"]
                lab.change("start", token=lab.secret)
                lab.change("post", token=lab.secret, text="我正在核对验收样例，请继续完成独立部分。")
                lab.wait("waiting_peer")
                capture(out, env, "05-waiting", "progress", report)
                lab.change("submit", token=lab.secret, name="acceptance.md", text="演练记录与入口的检查说明。")
                ready = lab.wait("ready")
                pickup(lab, ready, token=lab.secret)
                report["ready"] = lab.id
                capture(out, env, "06-acceptance", "board", report)
                lab.change("revoke")
            finally:
                process.stdin.close()
                require(process.wait(timeout=12) == 0, "forge process returned nonzero")
            report["passed"] = True
        finally:
            write_json(run.output / "mission-desktop.json", report)
        print("PASS captured offline desktop views", flush=True)


if __name__ == "__main__":
    main()

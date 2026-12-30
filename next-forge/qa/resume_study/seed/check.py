"""Managed test entry. Only tests the files in this isolated project."""
from pathlib import Path
import os
import shutil
import sys
import uuid

root = Path(__file__).resolve().parent
dst = root / "target"
os.environ["NEXT_QA_STATE"] = str(dst / "registry")
sys.path.insert(0, str(root / "next-native-isolated/qa"))
from test_lifecycle import Run, recover

print("recover", recover())
out = dst / ("c" + uuid.uuid4().hex[:7])
out.mkdir(parents=True)
try:
    with Run(out, suite="desk-check") as run:
        for name in ("records.py", "desk.py", "verify.py"):
            shutil.copyfile(root / name, run.work / name)
        run.command([sys.executable, "-B", "verify.py"], "verify.log", cwd=run.work, timeout=35)
finally:
    if (out / "verify.log").exists():
        print((out / "verify.log").read_text(encoding="utf8", errors="replace")[-2300:])
    print("cleanup", (out / f"cleanup-{run.id}.json").read_text(encoding="utf8"), recover())

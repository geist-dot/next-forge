"""Fault-injection checks for the QA owner. All processes and files belong to this test."""
from contextlib import redirect_stderr
import io
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import test_lifecycle as qa

HERE = Path(__file__).resolve().parent


class Cleanup(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="next-owner-test-")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.out = self.root/"results 中文"
        self.out.mkdir()
        env = patch.dict(os.environ, NEXT_QA_STATE=str(self.root/"state"), PYTHONDONTWRITEBYTECODE="1")
        env.start()
        self.addCleanup(env.stop)

    def record(self):
        return json.loads(next(self.out.glob("cleanup-*.json")).read_text(encoding="utf8"))

    def test_success_raw_reports_and_unowned_neighbors(self):
        other = self.out/(".next-work-"+"a"*32)
        other.mkdir()
        with qa.Run(self.out) as run:
            for p in [self.out/"forge.db",self.out/"trace.nxl",self.out/"report.csv",other/"mine.txt"]:
                p.write_bytes(b"evidence")
            (run.work/"dummy").write_bytes(b"1234")
            self.assertEqual(qa.recover()["active"],1)
        self.assertFalse(run.work.exists())
        self.assertTrue(other.exists())
        self.assertEqual(p.read_bytes(),b"evidence")
        for name in ("forge.db","trace.nxl","report.csv"):
            self.assertEqual((self.out/name).read_bytes(),b"evidence")
        self.assertEqual(self.record()["logicalBytes"],4)
        self.assertEqual(qa.recover()["recovered"],0)

    def test_process_failure_preserves_exit_and_logs(self):
        with self.assertRaises(sp.CalledProcessError) as err:
            with qa.Run(self.out) as run:
                run.command([sys.executable,"-c",
                    "import os, pathlib, sys;pathlib.Path(os.environ['LAB'],'temp').touch();"
                    "print('partial evidence');sys.exit(17)"],"run.log")
        self.assertEqual(err.exception.returncode,17)
        self.assertEqual(self.record()["outcome"],"failed")
        self.assertIn("partial evidence",(self.out/"run.log").read_text())
        self.assertFalse(run.work.exists())

    def test_keyboard_interrupt(self):
        with self.assertRaises(KeyboardInterrupt):
            with qa.Run(self.out) as run:
                (run.work/"temporary").touch()
                raise KeyboardInterrupt
        self.assertEqual(self.record()["outcome"],"interrupted")
        self.assertFalse(run.work.exists())

    def test_hard_termination_and_two_reapers(self):
        code = ("from test_lifecycle import Run;from pathlib import Path;import sys,time;"
                "r=Run(Path(sys.argv[1]));(r.work/'scratch').touch();"
                "(r.output/'raw.csv').write_bytes(b'raw');print('ready',flush=True);time.sleep(30)")
        with sp.Popen([sys.executable,"-c",code,self.out],cwd=HERE,stdout=sp.PIPE) as child:
            try:
                self.assertEqual(child.stdout.readline().strip(),b"ready")
                self.assertEqual(qa.recover()["active"],1)
            finally:
                child.kill()
                child.wait(timeout=10)
        procs = [sp.Popen([sys.executable,HERE/"test_lifecycle.py"],stdout=sp.PIPE) for _ in range(2)]
        results = [json.loads(p.communicate(timeout=10)[0]) for p in procs]
        self.assertEqual(sum(x["recovered"] for x in results),1)
        self.assertEqual(self.record()["outcome"],"interrupted")
        self.assertFalse(list(self.out.glob(".next-work-*")))
        self.assertEqual((self.out/"raw.csv").read_bytes(),b"raw")

    def test_child_still_holds_lease(self):
        run = qa.Run(self.out)
        with run.lease.popen([sys.executable,"-c","import time;time.sleep(30)"]) as child:
            try:
                run.lease.close()  # simulate loss of the original driver
                self.assertEqual(qa.recover()["active"],1)
                self.assertTrue(run.work.exists())
            finally:
                child.kill()
                child.wait(timeout=10)
        self.assertEqual(qa.recover()["recovered"],1)
        self.assertFalse(run.work.exists())

    def test_disk_lock_or_removal_error_is_retried(self):
        run=qa.Run(self.out)
        (run.work/"private").touch()
        with patch.object(qa, "remove_work", side_effect=PermissionError("in use")), redirect_stderr(io.StringIO()):
            run.close("passed")
        self.assertTrue(run.record.exists())
        self.assertEqual(qa.recover()["recovered"],1)
        self.assertEqual(self.record()["outcome"],"passed")

    def test_delayed_recovery_is_scoped(self):
        # A timer belonging to one test must not sweep a different run.
        first=qa.Run(self.out)
        second=qa.Run(self.out)
        first.lease.close()
        second.lease.close()
        self.assertEqual(qa.wait_for_release([first.id])["recovered"],1)
        self.assertFalse(first.work.exists())
        self.assertTrue(second.work.exists())
        self.assertEqual(qa.recover()["recovered"],1)

    def test_next_test_recovers_orphan_before_build(self):
        dead=qa.Run(self.out)
        (dead.work/"cache").write_bytes(b"123")
        dead.lease.close()
        # Force the new driver to stop at its exclusive output mkdir, before any
        # compiler starts. Its startup pass must have recovered the orphan already.
        result=sp.run([sys.executable,HERE/"run_tests.py","core","--output",self.out],
                      capture_output=True)
        self.assertNotEqual(result.returncode,0)
        self.assertIn(b"FileExistsError",result.stderr)
        self.assertFalse(dead.work.exists())
        self.assertEqual(self.record()["outcome"],"interrupted")
        self.assertEqual(self.record()["logicalBytes"],3)

    def test_changed_ledger_blocks_direct_cleanup(self):
        run=qa.Run(self.out)
        run.record.write_text("{}")
        with redirect_stderr(io.StringIO()):
            run.close("passed")
            self.assertEqual(qa.recover()["pending"],1)
        self.assertTrue(run.work.is_dir())

    def test_changed_output_does_not_receive_status(self):
        run=qa.Run(self.out)
        original=self.root/"moved"
        self.out.rename(original)
        self.out.mkdir()
        with redirect_stderr(io.StringIO()):
            run.close("passed")
            self.assertEqual(qa.recover()["pending"],1)
        self.assertFalse(list(self.out.iterdir()))
        self.assertTrue((original/run.work.name).exists())

    def test_replaced_directory_is_never_removed(self):
        run=qa.Run(self.out)
        old=self.out/"previous"
        run.work.rename(old)
        run.work.mkdir()
        sentinel=run.work/"user"
        sentinel.write_bytes(b"keep")
        with redirect_stderr(io.StringIO()):
            run.close("failed")
            self.assertEqual(qa.recover()["pending"],1)
        self.assertEqual(sentinel.read_bytes(),b"keep")

    def test_marker_tampering_is_refused(self):
        run=qa.Run(self.out)
        marker=next(self.out.glob(".next-test-*.json"))
        marker.write_text("{}")
        with redirect_stderr(io.StringIO()):
            run.close("passed")
            self.assertEqual(qa.recover()["pending"],1)
        self.assertTrue(run.work.exists())

    def test_reparse_points(self):
        run=qa.Run(self.out)
        evidence=self.out/"evidence"
        evidence.mkdir()
        (evidence/"source").touch()
        try:
            (run.work/"link").symlink_to(evidence,target_is_directory=True)
        except OSError:
            if os.name != "nt":
                run.close("skipped")
                self.skipTest("symlink creation not permitted on this host")
            # Local NTFS junctions exercise the Windows reparse-point guard without
            # elevation. Only create a link between two fresh directories of this test.
            sp.run(["pwsh","-NoProfile","-Command",
                    "New-Item -ItemType Junction -Path $env:NEXT_LINK -Target $env:NEXT_TARGET | Out-Null"],
                   env=dict(os.environ,NEXT_LINK=str(run.work/"link"),NEXT_TARGET=str(evidence)),check=True)
            self.assertTrue((run.work/"link").is_junction())
        with redirect_stderr(io.StringIO()):
            run.close("passed")
            self.assertEqual(qa.recover()["pending"],1)
        self.assertTrue((evidence/"source").exists())

    def test_forge_only_removes_verified_duplicates(self):
        out=self.out/("bench-"+"a"*32)
        out.mkdir()
        source=self.out/"engine.exe"
        source.write_bytes(b"same")
        sources={name:str(source) for name in ["forge.exe","next-forge.exe"]}
        with qa.Run(out,"forge",sources=sources,engine=str(source)):
            (out/"forge.exe").write_bytes(b"same")
            (out/"next-forge.exe").write_bytes(b"edit")
            (out/"custom.exe").write_bytes(b"same")
            (out/"home").mkdir()
            (out/"home/forge.db").write_bytes(b"raw")
            sandbox=out/"home/work"/("b"*32)/"user/.codex/.sandbox-bin"
            sandbox.mkdir(parents=True)
            (sandbox/"codex.exe").write_bytes(b"same")
        summary=json.loads(next(out.glob("cleanup-*.json")).read_text(encoding="utf8"))
        self.assertEqual(len(summary["duplicates"]),2)
        self.assertEqual(summary["duplicates"][0]["sha256"],qa.digest(source))
        self.assertEqual(summary["retained"],["next-forge.exe"])
        self.assertFalse((out/"forge.exe").exists())
        self.assertFalse((sandbox/"codex.exe").exists())
        self.assertEqual((out/"next-forge.exe").read_bytes(),b"edit")
        self.assertTrue((out/"custom.exe").exists())
        self.assertEqual((out/"home/forge.db").read_bytes(),b"raw")


if __name__=="__main__":
    unittest.main(verbosity=2)

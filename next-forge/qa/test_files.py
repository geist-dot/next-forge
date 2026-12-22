"""Own only new per-test program copies. Keep databases, traces, crashes, work and reports."""
import atexit
from pathlib import Path
import shutil
import subprocess
import sys
import threading

sys.path.insert(0, str(Path(__file__).resolve().parents[2]/"next-native-isolated"/"qa"))
from test_lifecycle import Run, recover, defer_busy

_runs = {}
_launch = threading.Lock()
_outcome = "exited"


def _finish():
    for run in reversed(list(_runs.values())):
        run.close(_outcome)
    defer_busy(_runs.values())


def prepare(folder, programs, engine=None, *, unpack=False):
    """Create an exclusive folder. Existing or externally supplied folders are never adopted."""
    global _outcome
    folder = Path(folder).absolute()
    if not _runs:
        recover()
        atexit.register(_finish)
        original = sys.excepthook

        def failed(kind, value, tb):
            global _outcome
            _outcome = "interrupted" if issubclass(kind, KeyboardInterrupt) else "failed"
            original(kind, value, tb)
        sys.excepthook = failed
    folder.mkdir(parents=True, exist_ok=False)
    sources = {name: str(Path(src).resolve(strict=True)) for name, src in programs.items()}
    run = Run(folder, "forge", sources=sources, engine=str(Path(engine).absolute()) if engine else None,
              unpack=unpack)
    _runs[folder] = run
    for name, src in sources.items():
        shutil.copyfile(src, folder/name)
    return run


def stage(folder, binary_dir, engine=None):
    return prepare(folder, {k:binary_dir/k for k in ("forge.exe","next-forge.exe")}, engine)


def launch(folder, *args, **kw):
    run = _runs.get(Path(folder).absolute())
    if run is None:
        return subprocess.Popen(*args, **kw)
    with _launch:
        return run.lease.popen(*args, **kw)

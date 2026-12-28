"""Offline QA ownership. No scanning arbitrary work directories or age-based deletion."""
import contextlib, ctypes, hashlib, json, os, re, stat, subprocess, sys, time, traceback, uuid
from pathlib import Path

VERSION = "next-qa/v1"
IDENT = re.compile("[0-9a-f]{32}")
PROGS = {"forge.exe", "next-forge.exe", "io_relay.exe", "worker.exe"}


def registry():
    base = Path(os.environ.get("NEXT_QA_STATE", Path(os.environ.get("LOCALAPPDATA", Path.home())) / "NEXT" / "qa-runs"))
    base = base.absolute()
    base.mkdir(parents=True, exist_ok=True)
    plain(base)
    return base


def plain(path):
    """Reject links including Windows junctions even if they resolve inside this directory."""
    path = Path(path).absolute()
    if path.resolve(strict=True) != path:
        raise ValueError(f"aliased path: {path}")
    for node in (path, *path.parents):
        s = node.lstat()
        if stat.S_ISLNK(s.st_mode) or getattr(s, "st_file_attributes", 0) & 1024:
            raise ValueError(f"linked entry: {node}")
    return path


def identity(path):
    s = plain(path).stat()
    if not stat.S_ISDIR(s.st_mode) or not s.st_ino:
        raise ValueError(f"unidentifiable directory: {path}")
    return [s.st_dev, s.st_ino]


def write_json(file, data):
    # A receipt already has a full run ID. Repeating it in the temporary
    # filename can push an otherwise valid receipt past MAX_PATH.
    temp = file.with_name(".next-qa-tmp-" + uuid.uuid4().hex)
    with temp.open("x", encoding="utf8") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.flush()
        os.fsync(f.fileno())
    os.replace(temp, file)


def digest(file):
    with file.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


class Busy(Exception):
    pass


class Lease:
    """OS-held lock. Children directly launched by our runner keep a copy if the parent dies."""
    def __init__(self, file):
        if os.name == "nt":
            api = ctypes.WinDLL("kernel32", use_last_error=True)
            create = api.CreateFileW
            create.restype = ctypes.c_void_p
            handle = create(ctypes.c_wchar_p(str(file)), 0xC0000000, 0, None, 4, 0x80, None)
            if handle == ctypes.c_void_p(-1).value:
                err = ctypes.get_last_error()
                if err in (32, 33):
                    raise Busy
                raise ctypes.WinError(err)
            self.handle = handle
        else:
            import fcntl
            self.file = file.open("a+b")
            try:
                fcntl.flock(self.file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                self.file.close()
                raise Busy

    def run(self, argv, **kwargs):
        return self._launch(subprocess.run, argv, **kwargs)

    def popen(self, argv, **kwargs):
        return self._launch(subprocess.Popen, argv, **kwargs)

    def _launch(self, start, argv, **kwargs):
        if os.name != "nt":
            return start(argv, pass_fds=(self.file.fileno(),), **kwargs)
        si = subprocess.STARTUPINFO()
        si.lpAttributeList = {"handle_list": [self.handle]}
        os.set_handle_inheritable(self.handle, True)
        try:
            return start(argv, startupinfo=si, close_fds=True, **kwargs)
        finally:
            os.set_handle_inheritable(self.handle, False)

    def close(self):
        if os.name == "nt":
            ctypes.WinDLL("kernel32").CloseHandle(ctypes.c_void_p(self.handle))
        else:
            self.file.close()


def extended_path(path):
    """Use extended Windows syntax only on known absolute paths."""
    if os.name != "nt" or not path.is_absolute():
        return path
    name = str(path)
    if name.startswith(("\\\\?\\", "\\\\.\\")):
        return path
    return Path("\\\\?\\UNC\\" + name[2:] if name.startswith("\\\\") else "\\\\?\\" + name)


def remove_work(root, expected):
    """Preflight the whole new scratch tree, then delete leaves. Never follow a link."""
    if identity(root) != expected:
        raise ValueError("scratch replaced")
    # Cargo can create descendants past MAX_PATH even on systems where Python
    # cannot unlink them by their ordinary name. Keep both identity checks on
    # the original, registered path and use the extended form only for its tree.
    tree = extended_path(root)
    if tree != root and not tree.samefile(root):
        raise ValueError("scratch path mismatch")
    files, dirs, stack = [], [], [tree]
    total = 0
    while stack:
        parent = stack.pop()
        dirs.append(parent)
        with os.scandir(parent) as children:
            for child in children:
                s = child.stat(follow_symlinks=False)
                p = Path(child.path)
                if (stat.S_ISLNK(s.st_mode) or getattr(s, "st_file_attributes", 0) & 1024
                        or not p.is_relative_to(tree)):
                    raise ValueError(f"unsafe scratch entry: {p}")
                if stat.S_ISDIR(s.st_mode):
                    stack.append(p)
                elif stat.S_ISREG(s.st_mode):
                    files.append(p)
                    total += s.st_size
                else:
                    raise ValueError(f"special entry: {p}")
    # A locked file or unexpected change leaves a retryable receipt.
    if identity(root) != expected:
        raise ValueError("scratch changed during scan")
    for p in files:
        p.unlink()
    for p in reversed(dirs):
        p.rmdir()
    return len(files), total


def finish(record, meta):
    token = record.stem
    if not IDENT.fullmatch(token) or meta["id"] != token or meta["schema"] != VERSION:
        raise ValueError("unrecognized receipt")
    base = Path(meta["output"])
    if not base.is_absolute() or identity(base) != meta["outputId"]:
        raise ValueError("output identity changed")
    owner = base / (".next-test-" + token + ".json")
    if json.loads(plain(owner).read_text(encoding="utf8")) != meta:
        raise ValueError("ownership receipt mismatch")
    result = base / ("cleanup-" + token + ".json")
    if result.exists():
        old = json.loads(plain(result).read_text(encoding="utf8"))
        if old.get("id") != token:
            raise ValueError("mismatched result")
        if old.get("cleanup") == "done":
            record.unlink()
            return old
    if meta["kind"] not in {"scratch","forge"}:
        raise ValueError("unsupported kind")
    count = size = 0
    kept, duplicates = [], []
    if meta["kind"] == "forge":
        count, size, kept, duplicates = clean_forge(base, meta)
    if "workId" in meta:
        root = base / (".next-work-" + token)
        if os.path.lexists(root):
            n, b = remove_work(root, meta["workId"])
            count += n
            size += b
    status = base / ("status-" + token + ".json")
    outcome = "interrupted"
    if status.exists():
        outcome = json.loads(plain(status).read_text(encoding="utf8"))["outcome"]
        if outcome == "running":
            outcome = "interrupted"
            write_json(status, dict(id=token, outcome=outcome, timeNs=time.time_ns(),
                                    detectedBy="recovery"))
    summary = dict(id=token, outcome=outcome, cleanup="done", files=count,
                   logicalBytes=size, retained=kept, finishedNs=time.time_ns())
    if duplicates:
        summary["duplicates"] = duplicates
    write_json(result, summary)
    record.unlink()
    return summary


def recover(only=None):
    """Only ledger entries from this user are examined. Never guess based on PID, age or names."""
    root = registry()
    summary = dict(recovered=0, active=0, pending=0)
    for record in sorted(root.glob("*.json")):
        if not IDENT.fullmatch(record.stem) or (only is not None and record.stem not in only):
            continue
        lock = record.with_suffix(".lock")
        try:
            lease = Lease(lock)
        except Busy:
            summary["active"] += 1
            continue
        except OSError as exc:
            print("NEXT QA lock unavailable:", exc, file=sys.stderr)
            summary["pending"] += 1
            continue
        try:
            if record.exists():
                finish(record, json.loads(plain(record).read_text(encoding="utf8")))
                summary["recovered"] += 1
        except Exception as exc:
            print("NEXT QA retained", record, exc, file=sys.stderr)
            summary["pending"] += 1
        finally:
            lease.close()
            if not record.exists():
                with contextlib.suppress(OSError):
                    lock.unlink()
    return summary


class Run:
    def __init__(self, output, kind="scratch", **config):
        self.output = plain(output)
        self.id = uuid.uuid4().hex
        self.record = registry() / (self.id + ".json")
        self.lease = Lease(self.record.with_suffix(".lock"))
        self.status = self.output / ("status-" + self.id + ".json")
        self.work = self.output / (".next-work-" + self.id)
        self.closed = False
        try:
            meta = dict(schema=VERSION, id=self.id, kind=kind, output=str(self.output),
                        outputId=identity(self.output), startedNs=time.time_ns(), **config)
            if kind == "scratch" or config.get("unpack"):
                self.work.mkdir(mode=0o700)
                meta["workId"] = identity(self.work)
            self.meta = meta
            write_json(self.output / (".next-test-" + self.id + ".json"), meta)
            write_json(self.record, meta)
            self.mark("running")
        except BaseException:
            self.lease.close()
            raise

    def mark(self, outcome, **info):
        if identity(self.output) != self.meta["outputId"]:
            raise ValueError("output directory replaced")
        write_json(self.status, dict(id=self.id, outcome=outcome, timeNs=time.time_ns(), **info))

    def close(self, outcome, **info):
        if self.closed:
            return
        self.closed = True
        try:
            self.mark(outcome, **info)
            # An inherited handle may outlive the test driver. A concurrent
            # recovery process may also get here first.
            self.lease.close()
            self.lease = None
            for wait in (0, .025, .075, .2, .5):
                if wait:
                    time.sleep(wait)
                try:
                    self.lease = Lease(self.record.with_suffix(".lock"))
                    break
                except Busy:
                    continue
            if self.lease is None:
                raise Busy("another process still has the test open")
            if self.record.exists():
                if json.loads(plain(self.record).read_text(encoding="utf8")) != self.meta:
                    raise ValueError("ledger modified")
                return finish(self.record, self.meta)
        except Exception as exc:
            print("NEXT QA cleanup pending:", self.record, exc, file=sys.stderr)
        finally:
            if self.lease is not None:
                self.lease.close()
            if not self.record.exists():
                with contextlib.suppress(OSError):
                    self.record.with_suffix(".lock").unlink()

    def __enter__(self):
        return self

    def __exit__(self, typ, value, tb):
        if typ is None:
            self.close("passed")
        else:
            self.close("interrupted" if issubclass(typ, KeyboardInterrupt) else "failed",
                       error="".join(traceback.format_exception(typ, value, tb))[-8192:])

    def env(self):
        tmp = self.work / "tmp"
        tmp.mkdir(exist_ok=True)
        return dict(os.environ, LAB=str(self.work), NEXT_EVIDENCE=str(self.output),
                    TMP=str(tmp), TEMP=str(tmp), TMPDIR=str(tmp), PYTHONDONTWRITEBYTECODE="1",
                    PYTHONUTF8="1", CARGO_TARGET_DIR=str(self.work / "target"))

    def command(self, argv, log, *, env=None, **kwargs):
        with (self.output / log).open("xb") as f:
            return self.lease.run(argv, env=env or self.env(), stdout=f,
                                  stderr=subprocess.STDOUT, check=True, **kwargs)


def fingerprint(s):
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns


def clean_forge(base, meta):
    """Only an exact copy in a privately-created QA run with a verified surviving source."""
    removed = size = 0
    kept, duplicates = [], []
    if not re.fullmatch(r"[A-Za-z0-9_-]*[0-9a-f]{32}", base.name):
        raise ValueError("unexpected test folder")
    sources = meta["sources"]
    if not set(sources) <= PROGS:
        raise ValueError("unexpected program")
    pairs = [(base / name, Path(src)) for name, src in sources.items()]
    engine = meta.get("engine")
    if meta.get("unpack"):
        engine = base / (".next-work-" + meta["id"]) / "发行包/engine/bin/codex.exe"
    if engine:
        work = base / "home" / "work"
        if work.is_dir():
            for folder in plain(work).iterdir():
                if IDENT.fullmatch(folder.name):
                    pairs.append((folder / "user/.codex/.sandbox-bin/codex.exe", Path(engine)))
    for dst, src in pairs:
        if not os.path.lexists(dst):
            continue
        plain(dst)
        if not dst.is_file():
            raise ValueError("unexpected program type")
        relative = str(dst.relative_to(base))
        if (not src.is_absolute() or not src.is_file() or
                (src.is_relative_to(base) and not meta.get("unpack")) or src.samefile(dst)):
            kept.append(relative)
            continue
        original, copy = plain(src).stat(), dst.stat()
        if original.st_size != copy.st_size:
            kept.append(relative)
            continue
        sha = digest(src)
        if (sha != digest(dst) or fingerprint(original) != fingerprint(plain(src).stat())
                or fingerprint(copy) != fingerprint(plain(dst).stat())):
            kept.append(relative)
            continue
        dst.unlink()
        duplicates.append(dict(path=relative, source=str(src), sha256=sha, bytes=copy.st_size))
        size += copy.st_size
        removed += 1
    return removed, size, kept, duplicates


def wait_for_release(tokens, timeout=90):
    """One bounded follow-up per QA driver, restricted to its own records."""
    if not tokens or not all(IDENT.fullmatch(t) for t in tokens):
        raise ValueError("invalid test ids")
    until = time.monotonic() + timeout
    while True:
        report = recover(only=set(tokens))
        if not report["active"] or time.monotonic() >= until:
            return report
        time.sleep(1)


def defer_busy(runs):
    # The Forge engine exits on its own idle timer. Never stop it by process name.
    waiting = [r.id for r in runs if r.record.exists()]
    if not waiting:
        return
    print("NEXT QA waiting for test processes to exit:", len(waiting), file=sys.stderr)
    try:
        subprocess.Popen([sys.executable, "-B", Path(__file__).resolve(), "--wait", *waiting],
                         cwd=Path(__file__).resolve().parent, close_fds=True,
                         env=dict(os.environ, NEXT_QA_STATE=str(registry())),
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL,
                         creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    except OSError as err:
        print("NEXT QA will retry on next startup:", err, file=sys.stderr)


if __name__ == "__main__":
    report = wait_for_release(sys.argv[2:]) if sys.argv[1:2] == ["--wait"] else recover()
    print(json.dumps(report))
    if report["pending"]:
        sys.exit(1)

"""Provision the local Forge offline plan next to BOTH trusted executables.
Use trusted CPython 3.11+ with -I -S -B. No lookup via PATH, rustup or shell.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys

PLAN = "forge-offline-v1"


def pin(path):
    path = Path(path).resolve(strict=True)
    with path.open("rb") as f:
        return {"path": str(path), "sha256": hashlib.file_digest(f, "sha256").hexdigest()}


def install(folder, toolchain=None, cache=None):
    if os.name != "nt" or not folder.is_absolute() or sys.version_info < (3, 11):
        raise ValueError("Windows, CPython 3.11+, absolute installation folder required")
    for name in ("forge.exe", "next-forge.exe"):
        if not (folder / name).is_file():
            raise FileNotFoundError(name)
    rust = Path(os.environ.get("RUSTUP_HOME", Path.home() / ".rustup"))
    arch = "x86_64-pc-windows-msvc"
    base = toolchain or rust / "toolchains" / ("stable-" + arch)
    cargo = cache or Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    if not base.is_absolute() or not cargo.is_absolute():
        raise ValueError("toolchain and Cargo cache must be absolute")
    tools = {name: pin(base / "bin" / (name + ".exe")) for name in ("cargo", "rustc", "rustdoc")}
    tools.update(python=pin(sys.executable),
                 linker=pin(base / "lib/rustlib" / arch / "bin/rust-lld.exe"))
    # Copy only these installation roots. No user tokens, PATH, compiler flags or settings.
    roots = {k: str(Path(os.environ[k]).resolve(strict=True)) for k in
             ("SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData")
             if k in os.environ}
    data = dict(id=PLAN, tools=tools, system=roots,
                registry=str((cargo / "registry").resolve(strict=True)))
    destination = folder / (PLAN + ".json")
    with destination.open("x", encoding="utf8") as file:
        json.dump(data, file, indent=2)
    return destination


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--toolchain", type=Path)
    parser.add_argument("--cache", type=Path)
    print(install(**vars(parser.parse_args())))

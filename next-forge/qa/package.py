"""Freeze changed upstream sources as a patch; build and verify a self-contained preview archive."""
import hashlib, subprocess, zipfile
from pathlib import Path
root=Path(__file__).resolve().parents[1]
dist=root/'dist'
upstream=root/'upstream'
def git(*args):
    return subprocess.check_output(['git','-c','core.safecrlf=false',*args],cwd=upstream)
def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
patch=git('diff','--binary','HEAD','--','codex-rs')
newfile='codex-rs/core/src/forge_trace.rs'
if not git('ls-files',newfile).strip():
    added=subprocess.run(['git','-c','core.safecrlf=false','diff','--no-index','--binary','--','/dev/null',newfile],cwd=upstream,stdout=subprocess.PIPE)
    assert added.returncode==1 and b'new file' in added.stdout
    patch+=added.stdout
target=root/'codex-forge.patch'
target.write_bytes(patch)
git('apply','--reverse','--check',str(target))
assert sha(root/'core-target/debug/codex.exe')==sha(dist/'engine/bin/codex.exe')
assert all(sha(root/'target/release'/name)==sha(dist/name) for name in ('forge.exe','next-forge.exe'))
manifest=dist/'SHA256.txt'
files=[p for p in sorted(dist.rglob('*')) if p.is_file() and p!=manifest]
def rel(p):return p.relative_to(dist).as_posix()
manifest.write_text(''.join(f'{sha(p)}  {rel(p)}\n' for p in files),encoding='utf8')
files.append(manifest)
dest=root/'NEXT-Forge-win-x64.zip'
tmp=dest.with_suffix('.partial.zip')
with zipfile.ZipFile(tmp,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=5) as z:
    for p in files:z.write(p,rel(p))
with zipfile.ZipFile(tmp) as z:
    assert z.testzip() is None
    assert set(z.namelist())==set(map(rel,files))
    for p in files:
        with z.open(rel(p)) as f:assert hashlib.file_digest(f,'sha256').hexdigest()==sha(p)
tmp.replace(dest)
print('Verified',len(files),'files',dest.stat().st_size,'bytes')
print(sha(dest),dest.name)


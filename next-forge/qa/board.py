"""Capture the final workbench in an isolated, local-only exercise."""
import subprocess, shutil
from forge_test import Test,dist
from pathlib import Path
with Test('board',NEXT_FORGE_LAB_COMMAND='1') as t:
    r=t.rpc;r('pause')
    left=r('new',mode='lab',prompt='核对桌面演示入口',archiveMiB=8,retainRaw=True,profile='仅以公开计划和已验证文件为依据。')['id']
    r('new',mode='lab',prompt='复核演示前的环境要求',held=True)
    r('resume')
    w=t.wait(left,'done')
    assert not (Path(w['path']).parent/'user/.codex/.sandbox-bin/codex.exe').exists()
    reclaimed=[e['data']['bytes'] for e in t.events(left) if e['kind']=='lab.reclaimed']
    print('PASS temporary binary absent, reclaimed bytes',reclaimed,flush=True)
    r('note',left,rev=1,decision=0,source='交付核查',body='请把联机挂起和本地演示的验收条件分开。')
    for mode,file in [('board','调配.png'),('calls','工作台.png')]:
        subprocess.run([t.dir/'next-forge.exe'],env={**t.env,'NEXT_FORGE_CAPTURE':mode},cwd=t.dir,
            creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=45)
        shutil.copyfile(t.dir/'home/workbench.png',dist/file)
    print('PASS native screenshots',flush=True)


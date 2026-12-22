"""Capture an actual, unapproved candidate from a local-only lab."""
from forge_test import Test,dist
import subprocess,shutil
with Test('acceptance') as t:
    r=t.rpc
    w=r('new',mode='lab',prompt='从桌面随时演示精彩对局',changeScope={'files':['checkpoint-1.md']},
        releaseRules={'criteria':['检查演示入口','确认联机对局不受影响'],'files':[dict(path='checkpoint-1.md',present=True)]})['id']
    state=t.wait(w,'done')
    r('accept',w,rev=1,digest=state['digest'])
    review=t.wait(w,'review')
    packet=r('release_review',w,rev=1,seq=review['candidate_seq'])
    assert packet['ready'] and not r('briefing',w)['deliveries']
    subprocess.run([t.dir/'next-forge.exe'],env={**t.env,'NEXT_FORGE_CAPTURE':'board'},cwd=t.dir,creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=45)
    shutil.copyfile(t.dir/'home/workbench.png',dist.parent/'qa-results/候选验收-0.8.png')
    print('PASS actual staged candidate in desktop',flush=True)

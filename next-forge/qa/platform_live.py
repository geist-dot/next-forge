"""Explicit opt-in for two concurrent Codex tasks and one review-driven follow-up."""
from forge_test import Test,key
import argparse,hashlib,json,time
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('--real-codex',required=True,action='store_true')
p.parse_args()
def digest(p):return hashlib.sha256(p.read_bytes()).hexdigest()
with Test('platform-live',NEXT_FORGE_PARALLEL='2') as t:
    r=t.rpc
    a0=t.dir/'left';b0=t.dir/'right'
    for d in [a0,b0]:
        d.mkdir()
        (d/'choice.py').write_text("def best(v):\n    return min(v) if v else None\n",encoding='utf8')
        (d/'verify.py').write_text("from choice import best\nassert best([2, 7, 4]) == 7 and best([]) is None\nprint('TEST_VERIFIED')\n",encoding='utf8')
        (d/'readme.txt').write_text('original',encoding='utf8')
    labels=[key()[:12] for _ in range(2)]
    limit='只在本次项目副本内操作。不要访问网络、安装依赖或使用子代理，不查看与本任务无关的信息。不要修改 verify.py。'
    task=limit+'请实际用 apply_patch 修复 choice.py，best 应返回最大值，空列表仍返回 None。按开发者要求创建 tag.txt。用 python -B verify.py 测试。最终简短报告。'
    r('pause')
    jobs=[]
    for d,tag in zip([a0,b0],labels):
        op=key()
        spec=dict(mode='copy',project=str(d),prompt=task,confirm=True,profile='仅在第一轮新建 tag.txt，内容恰为 '+tag+'。后续轮次保持此文件不变。',op=op)
        job=r('new',**spec)['id']
        assert job==r('new',**spec)['id']
        jobs.append(job)
    a,b=jobs
    (t.dir/'test.json').write_text(json.dumps(dict(jobs=jobs,labels=labels)))
    r('resume')
    first=[]
    for i,w in enumerate(jobs):
        row=t.wait(w,'done',timeout=330)
        first.append(row)
        root=Path(row['path'])
        print('FIRST',i,'tag', (root/'tag.txt').exists() and (root/'tag.txt').read_text(encoding='utf-8-sig').strip()==labels[i],r('briefing',w)['inputs'],flush=True)
        assert (root/'verify.py').read_bytes()==(a0/'verify.py').read_bytes()
    assert first[0]['thread']!=first[1]['thread']
    assert all('min(v)' in (d/'choice.py').read_text() and not (d/'tag.txt').exists() for d in (a0,b0))
    challenge=key()
    note=r('note',a,rev=1,decision=0,source='独立验收',body='只需在当前副本新建 review.txt，文件内容仅含下面的校验值。\n\n'+challenge)
    r('decide',a,rev=1,note=note['note'],choice='adopt')
    (t.dir/'test.json').write_text(json.dumps(dict(jobs=jobs,labels=labels,note=note['note'],challenge=challenge)))
    (a0/'readme.txt').write_text('concurrent user edit',encoding='utf8')
    op=key()
    spec=dict(rev=1,confirm=True,includeNotes=[note['note']],op=op,prompt='请实际读取本次主控指定的复审文档，按文档要求完成文件交付，再用 python -B verify.py 验证。仅可额外读取指定的这份文档。不要改动已有文件，不联网，不安装依赖，不用子代理。简短报告。')
    assert r('follow',a,**spec)==r('follow',a,**spec)
    after=t.wait(a,'done',timeout=330)
    proof=Path(after['path'])/'review.txt'
    print('FOLLOW',after['thread']==first[0]['thread'],after['turn']!=first[0]['turn'],proof.exists() and proof.read_text(encoding='utf-8-sig').strip()==challenge,r('briefing',a)['inputs'],flush=True)
    assert after['thread']==first[0]['thread'] and after['turn']!=first[0]['turn']
    assert proof.read_text(encoding='utf-8-sig').strip()==challenge
    assert not (Path(first[1]['path'])/'review.txt').exists()
    for i,row in enumerate(first):assert (Path(row['path'])/'tag.txt').read_text(encoding='utf-8-sig').strip()==labels[i]
    print('PASS concurrent copies, profile, resume, review artifact, isolation',flush=True)


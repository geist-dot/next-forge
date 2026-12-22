"""One deliberately bounded account run. Can allow only the exact fixture patch."""
from forge_test import Test,key
from pathlib import Path
import argparse,json,time,hashlib
p=argparse.ArgumentParser();p.add_argument('--real-codex',required=True,action='store_true');p.parse_args()
with Test('controlled') as t:
    d=t.dir/'source';d.mkdir()
    (d/'seed.txt').write_text('test',encoding='utf8')
    expected='verified-'+key()[:10]
    patch=f'*** Begin Patch\n*** Add File: proof.txt\n+{expected}\n*** End Patch'
    prompt='在空白测试副本内只调用一次 apply_patch，原样执行下方这份新增文件补丁。不要读取其他文件、不要运行终端命令、不要联网、不要用外部服务或子代理、不要尝试其他手段。若被拒绝请停止，最后简短报告。\n'+patch
    r=t.rpc
    a=r('new',mode='copy',confirm=True,project=str(d),prompt=prompt,
          guard=dict(reviewTools=['apply_patch'],denyTools=['exec_command','shell_command','shell','write_stdin'],generationLimit=5,maxTools=8),
          timeLimitMs=150000)['id']
    (t.dir/'expected.json').write_text(json.dumps([a,expected]))
    start=time.monotonic();granted=False
    while time.monotonic()-start<200:
        w=r('get',a)
        for q in r('pending',a):
            preview=q['preview'].strip().replace('\r\n','\n')
            allow=not granted and q['tool']=='apply_patch' and preview==patch and q['sha256']==hashlib.sha256(q['preview'].encode()).hexdigest()
            assert not (Path(w['path'])/'proof.txt').exists()
            r('grant',a,choice='allow' if allow else 'deny',**{k:q[k] for k in ['rev','instance','turn','span','sha256']})
            print('review',q['span'],q['tool'],allow,flush=True)
            granted|=allow
        if w['status'] in ('failed','done','stopped','unknown'):break
        time.sleep(.09)
    v=r('calls',a);calls=v['calls'];receipt=Path(w['path'])/'proof.txt'
    print(w['status'],v['source']['state'],len(v['requests']),[(x['span'],x['origin'],x['tool'],(x['gate'] or {}).get('allowed')) for x in calls],flush=True)
    assert all(x['gate'] for x in calls) and v['source']['state']=='continuous'
    assert all(q['transport']=='websocket' for q in v['requests'])
    assert len(v['requests'])<=5 and all(not x['patch'] for x in calls if not x['gate']['allowed'])
    assert not (d/'proof.txt').exists()
    if granted:
        assert receipt.read_text(encoding='utf-8-sig').strip()==expected
        assert any(x['tool']=='apply_patch' and x['gate']['allowed'] and x['effects'][0]['verification']=='matched' for x in calls)
        print('PASS exact patch approval and disk verification')
    else:
        assert not receipt.exists()
        print('PASS no unapproved file')


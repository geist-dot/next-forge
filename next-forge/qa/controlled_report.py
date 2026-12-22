"""Read only the isolated controlled run and reconstruct the approval chain offline."""
from forge_test import root, Test
from pathlib import Path
import sqlite3, json, hashlib, re

d=Path((root/'controlled5.txt').read_text(encoding='utf-8-sig').splitlines()[0][5:])
assert d.parent.resolve()==(root/'qa-results').resolve() and d.name.startswith('controlled-')
a,expected=json.loads((d/'expected.json').read_text())
audit=Test('controlled-report')
home=audit.dir/'home'
home.mkdir()
src=sqlite3.connect((d/'home/forge.db').as_uri()+'?mode=ro',uri=True)
db=sqlite3.connect(home/'forge.db')
src.backup(db);src.close();db.close()
with audit as t:
    r=t.rpc
    w=r('get',a)
    v=r('calls',a)
    assert v==r('calls',a,fresh=True)
    assert w['status']=='done' and not r('pending',a)
    assert v['source']['state']=='continuous' and v['source']['turnEnded']
    assert v['usage']['aligned'] and v['usage']['allowedSlots']==len(v['requests'])==2
    assert all(q['transport']=='websocket' and q['response']=='completed' for q in v['requests'])
    assert v['inputs'] and all(i['matches'] for i in v['inputs'])
    raw=t.events(a)
    def once(kind,span=None):
        events=[e for e in raw if e['kind']==kind and (span is None or e['data'].get('span')==span)]
        assert len(events)==1,kind
        return events[0]
    assert once('process.started')['data']['lab']==False and once('thread.bound')['data']['provider']!='fixture'
    assert not any(e['kind']=='request.observed' for e in raw)
    outer,inner=v['calls']
    assert inner['cellOwner']==outer['span'] and inner['origin']=='code_mode' and inner['tool']=='apply_patch'
    s=inner['span']
    chain=[once(k,s) for k in ('guard.request','guard.voted','guard.decision','core.tool_decision','core.handler_entered','core.patch_effect')]
    chain.append(once('files.measured'))
    req,vote,decision,gate,handler,effect,measured=[e['data'] for e in chain]
    assert req['reason']=='pending' and vote['state']=='allow' and decision['state']=='granted'
    assert req['sha256']==decision['sha256']==gate['sha256']==inner['gate']['sha256']
    assert req['turn']==gate['turn']==w['turn'] and len({e['instance'] for e in [req,vote,decision,gate,handler,effect]})==1
    assert all(x['seq']<y['seq'] for x,y in zip(chain,chain[1:]))
    assert gate['allowed'] and gate['source']<handler['source']<effect['source']
    assert all(c['gate']['allowed'] for c in v['calls'])
    p=d/'home/work'/a/'project/proof.txt'
    assert not (d/'source/proof.txt').exists() and p.read_text(encoding='utf-8-sig').strip()==expected
    digest=hashlib.sha256(p.read_bytes()).hexdigest()
    assert digest==effect['after']==inner['effects'][0]['measured'] and inner['effects'][0]['verification']=='matched'
    summary=dict(case='C1',model=once('thread.bound')['data']['model'],slots=v['usage'],transport='websocket',
        records=v['source']['confirmed'],checksum=v['source']['lastChecksum'],tool=inner['tool'],outer=outer['span'],
        nested=s,policy=once('guard.armed')['data']['policy'],review='fixture-exact-patch',approvedPayload=req['sha256'],
        file='proof.txt',sha256=digest,originalUnchanged=True,
        milestones=[dict(kind=e['kind'],seq=e['seq'],source=e['data'].get('source')) for e in chain])
    result=json.dumps(summary,ensure_ascii=False,indent=2)
    assert all(k not in result for k in [expected,a,w['turn'],w['thread'],w['instance']])
    assert not re.search(r'(?i)(users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput)',result)
    (root/'dist/证据样本/受控施工.json').write_text(result,encoding='utf8')
    print('PASS C1',summary['records'],'verified gate, nested patch, measured bytes, original untouched, usage aligned')


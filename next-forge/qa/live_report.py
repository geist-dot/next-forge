"""Verify the four local runs and generate an allowlisted, disconnected evidence reader."""
from pathlib import Path
import hashlib, json, os, sqlite3, subprocess, re, sys, tempfile
root=Path(__file__).resolve().parents[1]
out=root/'dist'
def only(d,fields):return {k:d[k] for k in fields.split() if k in d}
def digest(b):return hashlib.sha256(b).hexdigest()
def read(tag):
    lines=(root/f'real-{tag}.txt').read_text(encoding='utf-8-sig').splitlines()
    d=Path(lines[0]); work=lines[1].split()[1]
    observed=json.loads((d/'observed.json').read_bytes())
    env=dict(os.environ,NEXT_FORGE_HOME=str(d/'home'))
    v=json.loads(subprocess.check_output([out/'forge.exe','calls',work],env=env))
    c=sqlite3.connect((d/'home/forge.db').as_uri()+'?mode=ro',uri=True)
    def bodies(kind):
        return [json.loads(b) for (b,) in c.execute('select body from events where work=? and kind=? order by seq',(work,kind))]
    assert observed['status']=='done' and observed['unchangedInput'] and v['issues']==0
    assert bodies('process.started')[0]['lab']==False and not bodies('request.observed')
    binding=bodies('thread.bound')[0]
    assert binding['provider']!='fixture' and binding['policy']=='workspaceWrite'
    assert all(r['transport']=='websocket' and r['parsed'] and r['streamOpened'] for r in v['requests'])
    assert v['source']['state']=='continuous'
    log=d/'home/work'/work/(v['source']['instance']+'.ndjson')
    prev=''; elapsed={}; completions={}
    for n,line in enumerate(log.read_bytes().splitlines(),1):
        entry=json.loads(line);f=entry['frame']
        assert f['seq']==n and f['previous']==prev and f['instance']==v['source']['instance']
        prev=digest(json.dumps(f,ensure_ascii=False,separators=(',',':')).encode())
        assert prev==entry['checksum']
        elapsed[n]=round(f['elapsed_us']/1000)
        if f['fact']['phase']=='response' and f['fact']['state']=='completed':
            completions[f['fact']['request']]=elapsed[n]
    assert n==v['source']['confirmed'] and prev==v['source']['lastChecksum']
    saved=c.execute('select n,checksum from core_feed where instance=? order by n',(v['source']['instance'],)).fetchall()
    assert [(i,json.loads(line)['checksum']) for i,line in enumerate(log.read_bytes().splitlines(),1)]==saved
    project=d/'home/work'/work/'project'
    assert (project/'verify.py').read_bytes()==(d/'input/verify.py').read_bytes()
    body=(project/'score.py').read_text(encoding='utf-8-sig')
    assert 'max(' in body and 'min(' not in body
    # Run just the two audited fixture files in a fresh interpreter, away from the original task.
    assert body.strip() in {'def best(scores):\n    return max(scores) if scores else None',
        'def best(scores):\n    return max(scores, default=None)',
        'def best(scores):\n    return max(scores) if scores else None\n# checked'}
    verify=(project/'verify.py').read_text(encoding='utf8')
    assert digest(verify.encode())=='eea4257cab5fa329c7f1d964acd588e53d271f5e29fef9a5798e47d58cc6e4f3'
    with tempfile.TemporaryDirectory() as clean:
        for file in ['score.py','verify.py']:
            (Path(clean)/file).write_bytes((project/file).read_bytes())
        assert subprocess.check_output([sys.executable,'-I','-B','-S','-c',
            'import sys;sys.path.insert(0,".");import verify'],cwd=clean,timeout=10).strip()==b'FORGE_TESTS_OK'
    samples=[dict(ms=s['ms']-observed['disk'][0]['ms'],sha256=s['files']['score.py']) for s in observed['disk']]
    assert samples[-1]['sha256']==digest((project/'score.py').read_bytes())
    assert any(p['payload'].get('exitCode')==0 and 'FORGE_TESTS_OK' in (p['payload'].get('aggregatedOutput') or '') and 'verify.py' in (p['payload'].get('command') or '') and 'python' in (p['payload'].get('command') or '').lower() for p in bodies('item/completed'))
    assert {e['path'] for e in observed['changes']}==({'score.py','audit.txt'} if tag=='drift' else {'score.py'})
    assert all(digest((project/e['path']).read_bytes())==e['after'] for e in observed['changes'])
    if tag in ('drift','transient'):
        manifest=(project.parent/'round-1.json').read_bytes()
        assert digest(manifest)==v['round']['manifest'] and json.loads(manifest)==observed['roundChanges']
    children=[x for x in v['calls'] if x['origin']=='code_mode']
    if tag=='baseline':
        assert not any(x.get('cellOwner') or x.get('requests') for x in children)
        assert any('AssertionError:' in (p['payload'].get('aggregatedOutput') or '') and p['payload'].get('exitCode')==1 for p in bodies('item/completed'))
    else:
        assert all(x['cellOwner'] and any(y['requests'] for y in x['parentOutputs']) for x in children)
        assert all(r['response']=='completed' and not r['matchingReceipts'] for r in v['requests'])
        assert all(b['previousRequest']==a['source'] for a,b in zip(v['requests'],v['requests'][1:]))
        assert all(p.get('span') for p in v['proposals'])
    if tag=='stream':
        jobs=[x for x in children if x['polls']]
        job=next(x for x in jobs if x['sessionSummary']['reads']==3 and x['sessionSummary']['coreExit']==x['sessionSummary']['publicExit']==7 and x['sessionSummary']['receiptBytesMatch'])
        assert job['span']==111 and job['cellOwner']==107 and job['polls']==[123,131]
        assert [p['bytes'] for x in children if x['span'] in (111,123,131) for p in x['command']]==[16,186,27]
        assert job['output']['bytes']==213 and job['output']['aggregateBytes']==229
        assert any(143 in y['requests'] for y in job['parentOutputs'])
        assert sum(bool(x['output'] and x['output']['terminalControlsOnly'] and x['output']['receiptPrefixBytes']==16) for x in children)==2
    if tag=='drift':
        drift=next(e for x in children for e in x['effects'] if e['verification']=='different')
        assert [s['sha256'] for s in samples]==[drift[k] for k in ('before','after','measured')]
        assert v['round']['withoutPatch']==1 and any(x['path']=='audit.txt' and not x['patchObserved'] for x in observed['roundChanges'])
    if tag=='transient':
        assert v['round']['changed']==1 and v['directory']['status']=='stopped'
        assert [(f['action'],f['path']) for f in v['recentFiles'] if f['path'].startswith('tmp-') and f['action']!='modified']==[('created','tmp-score.txt'),('renamed_from','tmp-score.txt'),('renamed_to','tmp-renamed.txt'),('removed','tmp-renamed.txt')]
        assert not list(project.glob('tmp-*.txt'))
    calls=[]
    for x in v['calls']:
        data=only(x,'span origin tool outcome policies attempts members cellOwner nonzeroExit exitConflict needsReview history requests polls sessionSummary output elapsedUs')
        data['start']=elapsed[x['span']]
        data['end']=next((elapsed[s['source']] for s in x['stages'] if s['phase']=='result'),data['start'])
        data['wrapperRequests']=[r for o in x['parentOutputs'] for r in o['requests']]
        data['pollOf']=(x['poll'] or {}).get('owner')
        data['proposalRequest']=(x['proposal'] or {}).get('request')
        data['command']=x['command']
        data['effects']=[only(e,'file before after measured verification') for e in x['effects']]
        data['stages']=[only(s,'source seq phase offsetUs') for s in x['stages']]
        calls.append(data)
    requests=[only(r,'source seq response previousRequest bytes items outputs streamOpened responseEvent') for r in v['requests']]
    for req in requests:
        req['start']=elapsed[req['source']]
        req['end']=completions.get(req['source'])
    files=[only(f,'n action path seq') for f in v['recentFiles']]
    assert all(f['path'] in ['score.py','verify.py','tmp-score.txt','tmp-renamed.txt','audit.txt'] for f in files)
    print('PASS',tag,binding['model'],n,len(calls),len(children),len(requests),len(files),elapsed[n],'FORGE_TESTS_OK')
    return dict(tag=tag,disk=samples,model=binding['model'],source=n,checksum=prev,duration=elapsed[n],calls=calls,requests=requests,
                changes=[only(e,'path action patchObserved') for e in (observed.get('roundChanges') or observed['changes'])],
                files=files,children=len(children))
runs=[read(key) for key in ('baseline','stream','drift','transient')]
data=json.dumps(runs,ensure_ascii=False,separators=(',',':'))
assert not re.search(r'(?i)(users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput)',data)
(out/'证据样本/真实施工.json').write_text(json.dumps(runs,indent=2,ensure_ascii=False),encoding='utf8')
template=root/'qa/replay.html'
if template.exists():
    (out/'真实施工复盘.html').write_text(template.read_text(encoding='utf8').replace('__TEST_DATA__',data.replace('<',r'\u003c')),encoding='utf8')


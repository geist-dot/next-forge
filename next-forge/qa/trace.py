"""Offline end-to-end proof with two paired, real local Codex app-server processes."""
import json, sys, time, os, subprocess, uuid, shutil
from pathlib import Path
from forge_test import scratch

ROOT=Path(__file__).resolve().parents[1]
DIST=Path(sys.argv[1]).resolve() if len(sys.argv)>1 else ROOT/"dist"
def run(case):
    folder=scratch/uuid.uuid4().hex
    from test_files import stage, launch
    print(case,folder,flush=True)
    home=folder/'home'
    exe=DIST/'engine/bin/codex.exe'
    if case=='official':
        exe=Path(os.environ['APPDATA'])/'npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe'
    stage(folder,DIST,exe)
    env=dict(os.environ,NEXT_FORGE_CODEX=str(exe),NEXT_FORGE_LAB_COMMAND=str(int(case=='command')),NEXT_FORGE_HOME=str(home),NEXT_FORGE_LAB_READONLY=str(int(case=='deny')))
    with launch(folder, [folder/'forge.exe'],env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8') as cli:
        def rpc(cmd,**kw):
            cli.stdin.write(json.dumps(dict(cmd=cmd,op=uuid.uuid4().hex,**kw))+'\n')
            cli.stdin.flush()
            r=json.loads(cli.stdout.readline())
            assert r['ok'],r
            return r['result']
        prompt="桌面演示目标 · 监测样本 "+uuid.uuid4().hex
        work=rpc('new',mode='lab',prompt=prompt)['id']
        def check_turn(rev):
            end=time.monotonic()+90
            live=False
            while time.monotonic()<end:
                w=rpc('get',id=work)
                if w['status']=='done':break
                assert w['status'] in ['queued','starting','running'],w
                if w['status']=='running':
                    live |= bool(rpc('calls',id=work)['calls'])
                time.sleep(.1)
            else:raise TimeoutError(w)
            v=rpc('calls',id=work)
            (folder/f'calls-{rev}.json').write_text(json.dumps(v,indent=2,ensure_ascii=False),encoding='utf8')
            print(w['status'],v['source'],len(v['requests']),[(c['tool'],c['outcome'],c['policies'],c['requests'],c['patch']) for c in v['calls']],flush=True)
            if case=='official':
                assert not v['calls'] and v['source']['state']=='unavailable'
                return
            journal=home/'work'/work/(w['instance']+'.ndjson')
            original=journal.read_bytes()
            assert prompt.encode() not in original and b'checkpoint-' not in original and b'"arguments"' not in original
            assert v['source']['state']=='continuous' and v['issues']==0 and live
            assert v['source']['confirmed']==len(original.splitlines())
            assert all(r['response']=='completed' and not r['needsReview'] for r in v['requests'])
            assert all(c['proposal'] for c in v['calls']) and v['directory']['status']=='stopped'
            assert v['round']['changed']==(0 if case=='deny' else 1)
            assert not v['round']['withoutPatch']
            if case!='deny':
                changed=rpc('changes',id=work,rev=rev,scope='round')
                assert len(changed)==1 and changed[0]['patchObserved']
                assert v['calls'][-1]['effects'][0]['verification']=='matched'
                assert any(f['path']==f'checkpoint-{rev}.md' for f in v['recentFiles'])
            if case=='command':
                cmd=next(c for c in v['calls'] if c['tool']=='exec_command')
                print('Command evidence',cmd['command'],cmd['sessions'],cmd['public'],flush=True)
                assert cmd['sessions'] and cmd['command'][0]['exitCode']==7 and cmd['command'][0]['bytes']>0 and not cmd['command'][0]['pending']
                assert cmd['history'] and cmd['requests'] and len(v['requests'])==4
                assert cmd['nonzeroExit'] and cmd['needsReview'] and not cmd['exitConflict']
                assert cmd['public'][-1]['exitCode']==7
                assert cmd['sessionSummary']['exitCode']==7 and cmd['sessionSummary']['reads']==1
                assert all(len(r['matchingReceipts'])==1 for r in v['requests'])
                return
            assert len(v['requests'])==3 and all(len(r['matchingReceipts'])==1 and r['streamOpened'] and r['parsed'] for r in v['requests'])
            plan,patch=v['calls']
            assert plan['tool']=='forge_publish_plan' and patch['tool']=='apply_patch'
            assert all(str(rev) in c['call'] and c['history'] and c['requests'] for c in (plan,patch))
            assert plan['requests']==[r['source'] for r in v['requests'][1:]]
            assert patch['requests']==[v['requests'][-1]['source']]
            written=Path(w['path'],f'checkpoint-{rev}.md').is_file()
            if case=='deny':
                assert not written and not patch['attempts'] and not patch['patch'] and patch['outcome']!='success'
                assert 'patch_rejected' in patch['policies']
            else:
                assert written and patch['attempts']==1 and 'allowed' in patch['policies'] and patch['outcome']=='success'
                assert patch['patch'][0]['changes']==1 and patch['patch'][0]['ok'] and patch['patch'][0]['exact']
            assert rpc('reconcile',id=work,rev=rev)==v['source']
            assert rpc('calls',id=work)==v
            if case=='allow' and rev==1:
                lines=original.splitlines(keepends=True)
                try:
                    for bad,n in [(b''.join(lines[:3]+lines[4:]),3),(original[:-7],len(lines)-1),
                                  (original.replace(b'"elapsed_us":',b'"elapsed_us":9',1),0),
                                  (b''.join(lines[:2]+lines[1:]),2)]:
                        journal.write_bytes(bad)
                        rep=rpc('reconcile',id=work,rev=rev)
                        assert rep['state']=='gap' and rep['confirmed']==n,rep
                finally:journal.write_bytes(original)
                assert rpc('reconcile',id=work,rev=rev)==v['source']
                assert rpc('calls',id=work)['calls']==v['calls']
                print('PASS missing, partial, changed, duplicate records and restoration',flush=True)
        check_turn(1)
        if case=='allow':
            rpc('follow',id=work,rev=1,prompt='继续同一线程，验证第二轮')
            check_turn(2)
            assert len(rpc('calls',id=work,rev=1)['calls'])==2
        cli.stdin.close()
    print('PASS',case,flush=True)
for case in (sys.argv[2:] or ['allow','deny','command','official']):run(case)


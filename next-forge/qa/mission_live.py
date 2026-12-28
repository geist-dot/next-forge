"""Explicit, bounded online acceptance with synthetic content, never touches a user project."""
import argparse,json,os,subprocess,time,hashlib
from pathlib import Path
from mission import Lab, ROOT, key, require, pickup
from test_files import launch,stage
from test_lifecycle import Run,write_json

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('binaries',type=Path)
    p.add_argument('--real-codex',required=True,action='store_true')
    args=p.parse_args()
    engine=args.binaries/'engine/bin/codex.exe'
    engine=(engine if engine.is_file() else ROOT/'dist/engine/bin/codex.exe').resolve(strict=True)
    out=ROOT/'qa-results'/('mission-live-'+key())
    stage(out,args.binaries.resolve(strict=True),engine)
    print('TEST',out,flush=True)
    trace={'test':'synthetic live','passed':False}
    (out/'fixture').mkdir()
    with Run(out/'fixture',suite='forge-synthetic') as case:
        source=case.work/'demo'
        source.mkdir()
        (source/'README.md').write_text('Synthetic QA. Only proof.txt may be added. No external actions.\n')
        code='FORGE_'+key()[:10]
        expected=hashlib.sha256((code+'\n').encode()).hexdigest()
        env={k:v for k,v in os.environ.items() if not k.startswith('NEXT_FORGE_') and k!='FORGE_MISSION_TOKEN'}
        env.update(NEXT_FORGE_HOME=str(out/'home'),NEXT_FORGE_CODEX=str(engine),NEXT_FORGE_PARALLEL='1')
        proc=launch(out,[out/'forge.exe'],cwd=out,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8')
        lab=Lab(proc,out)
        try:
            lab.deadline=time.monotonic()+360
            result=lab.call('mission_new',op=key(),mode='copy',project=str(source),owner='codex',
                maxFixes=0,peer=True,review=True,held=True,confirm=True,timeLimitMs=135000,
                changeScope={'files':['proof.txt']},
                # The independent read-only verifier inherits this guard and needs to read the file.
                guard={'generationLimit':9,'maxTools':12},
                prompt='本地合成验收。施工者调用 forge_mission_context 取 submission.text 中唯一的值，在副本用 apply_patch 新建 proof.txt，内容是该值和一个换行。自测可用工具回执。复核者独立读取 proof.txt 核对该值，使用 forge_verdict。不要加其他文件、查其他目录、联网、访问外部服务、额外派工或操作原项目。',
                releaseRules={'criteria':['proof.txt 第一行必须等于外部交付中的唯一值。'],
                    'files':[{'path':'proof.txt','present':True,'sha256':expected}]})
            lab.id=result['id']
            trace['id']=lab.id
            lab.change('submit',name='input.txt',text=code)
            lab.change('start')
            while True:
                s=lab.status()
                if s['phase'] in ('blocked','delivered','cancelled','ready'):break
                time.sleep(.5)
            trace.update(phase=s['phase'],lead=s['lead']['id'],reviewer=(s['reviewer'] or {}).get('id'),
                         originalUntouched=not (source/'proof.txt').exists(),expected=expected)
            require(s['phase']=='delivered','live check did not complete, see events.jsonl')
            pickup(lab, s)
            trace['verified']=True
            candidate=s['candidate']
            dest=Path(candidate['path'])
            trace.update(actual=hashlib.sha256((dest/'project/proof.txt').read_bytes()).hexdigest(),
                         peerMatches=(dest/'peer/input.txt').read_text()==code,
                         checks=s['checks'],seq=candidate['seq'])
            require(trace['peerMatches'] and trace['actual']==expected and trace['originalUntouched'],'candidate mismatch')
            trace['passed']=True
            print('PASS live lead, partner input, independent review and delivery',flush=True)
        finally:
            proc.stdin.close()
            proc.wait(timeout=15)
            write_json(out/'live.json',trace)

if __name__=='__main__':main()

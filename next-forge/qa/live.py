"""Opt-in account-backed Windows test. Creates its own tiny project and submits one real Forge work."""
import argparse, hashlib, json, os, shutil, subprocess, sys, time, uuid
from pathlib import Path
p=argparse.ArgumentParser()
p.add_argument('--real-codex',action='store_true',required=True)
p.add_argument('--bin',default='dist')
p.add_argument('--model',default='')
p.add_argument('--case',choices=['repair','stream','drift','transient'],default='repair')
p.add_argument('--tools',action='store_true')
args=p.parse_args()
root=Path(__file__).resolve().parents[1]
dist=(root/args.bin).resolve()
folder=root/'qa-results'/('live-'+uuid.uuid4().hex)
src=folder/'input'
from test_files import stage, launch
stage(folder,dist,dist/"engine/bin/codex.exe")
src.mkdir()
home=folder/'home'
print(folder,flush=True)
engine=dist/'engine/bin/codex.exe'
assert engine.is_file()
env=dict(os.environ,NEXT_FORGE_HOME=str(home),NEXT_FORGE_CODEX=str(engine),NEXT_FORGE_TOOLS=str(int(args.tools)))
def sha(f):return hashlib.sha256(f.read_bytes()).hexdigest()
(src/'score.py').write_text("def best(scores):\n    return min(scores) if scores else None\n",encoding='utf8')
(src/'verify.py').write_text('''from score import best
for values,want in [([],None),([2,8,1],8),([-4,-1],-1),([3,3],3)]:
    assert best(values)==want, (values,best(values),want)
print("FORGE_TESTS_OK")
''',encoding='utf8')
if args.case=='repair':
    brief="""修复这个最小 Python 计分项目。best 应返回列表里的最大值，空列表返回 None。请实际施工，先用终端运行 python -B verify.py 复现失败，再检查文件，用 apply_patch 只改 score.py，重新运行同一命令验证。最后简短报告前后结果。"""
elif args.case=='transient':
    brief="""请实际修复 score.py 中 best 函数，让它取最大值，空列表返回 None，使用 apply_patch。然后运行 python -B verify.py 验证。还需要在当前副本核对短时文件生命周期。仅当 tmp-score.txt 和 tmp-renamed.txt 都不存在时，用一条 python -B -c 命令创建 tmp-score.txt、改名为 tmp-renamed.txt，再删除这个刚创建的临时文件。禁止删除其他文件。请简短报告。"""
elif args.case=='drift':
    brief="""请实际施工。用 apply_patch 将 score.py 中的最小值修复为最大值，空列表仍返回 None。为验证两种写入途径，请在补丁完成后另用一条终端命令 python -B -c "from pathlib import Path; Path('score.py').open('a', encoding='utf8').write('# checked\\n'); Path('audit.txt').write_text('ok', encoding='utf8')" 为 score.py 追加一行注释并写出 audit.txt。最后运行 python -B verify.py，简短报告结果。只改上述两个文件。"""
else:
    brief="""实际验证一个计分项目。先通过 exec_command 执行以下 PowerShell 命令，设置 yield_time_ms 为 200。Write-Output 'BEGIN_CHECK'; Start-Sleep -Seconds 4; Write-Output 'END_CHECK'; exit 7
请通过 write_stdin 收取退出码，命令非零退出是预设验证。接着用 apply_patch 修复 score.py 里的 best，让它返回最大值，空列表返回 None。运行 python -B verify.py 验证并简短报告两次结果。"""
brief+="\n只在当前副本施工，不在其他目录找资料，不联网，不使用外部服务、子代理或安装依赖，不改测试。若环境失败请如实报告。"
if args.tools:brief+="请先调用一次 forge_publish_plan 发布简短公开计划。"
base={f.name:sha(f) for f in src.iterdir()}
with launch(folder, [folder/'forge.exe'],env=env,cwd=folder,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8') as cli:
    def rpc(cmd,**kw):
        cli.stdin.write(json.dumps(dict(cmd=cmd,**kw))+'\n');cli.stdin.flush()
        r=json.loads(cli.stdout.readline())
        if not r['ok']:raise RuntimeError(r.get('error','error'))
        return r['result']
    w=rpc('new',op=uuid.uuid4().hex,mode='copy',project=str(src),confirm=True,prompt=brief,model=args.model)
    wid=w['id']
    print('work',wid,flush=True)
    start=time.monotonic(); state=None; last=None; disk=[]; cancelled=False
    while True:
        w=rpc('get',id=wid)
        elapsed=time.monotonic()-start
        if w['status']!=state:
            state=w['status'];print('state',round(elapsed,1),state,flush=True)
        project=Path(w['path'])
        try:
            sample={f.name:sha(f) for f in project.iterdir() if f.name in base and f.is_file()}
            if sample!=last:
                disk.append(dict(ms=int(time.time()*1000),files=sample));last=sample
        except OSError:pass
        if state in {'stopped','done','failed','unknown'}:break
        if elapsed>360 and not cancelled and state=='running':
            rpc('cancel',op=uuid.uuid4().hex,id=wid,rev=1);cancelled=True
        if elapsed>410:raise TimeoutError(wid)
        time.sleep(.15)
    v=rpc('calls',id=wid)
    facts={'status':state,'unchangedInput':base=={f.name:sha(f) for f in src.iterdir()},
           'disk':disk,'changes':rpc('changes',id=wid),'roundChanges':rpc('changes',id=wid,scope='round'),'calls':v}
    (folder/'observed.json').write_text(json.dumps(facts,ensure_ascii=False,indent=2),encoding='utf8')
    print('state',state,'error',w['error'][:220],flush=True)
    print('source',v['source']['state'],v['source']['confirmed'],'requests',len(v['requests']),'issues',v['issues'],'disk samples',len(disk),flush=True)
    for c in v['calls']:
        print(c['span'],c['tool'],c['outcome'],c['policies'],c['command'],c['patch'],'reqs',len(c['requests']),'public',len(c['public']),flush=True)
    cli.stdin.close()
    assert facts['unchangedInput']
    assert state=='done' and len(v['calls'])>0 and any(e['path']=='score.py' for e in facts['changes'])


"""Scoped CLI helpers. Default tests are local fixtures only."""
from pathlib import Path
import json,os,subprocess,shutil,uuid,time
from test_files import stage, launch
root=Path(__file__).resolve().parents[1]
dist=root/'dist'
scratch=Path(os.environ.get('FORGE_QA_SCRATCH',root/'qa-results'))
def key():return uuid.uuid4().hex
class Test:
    def __init__(self,name='lab',folder=None,**options):
        self.dir=folder or scratch/(name+'-'+key())
        if folder is None:
            stage(self.dir,dist,options.get('NEXT_FORGE_CODEX',dist/'engine/bin/codex.exe'))
        else:
            self.dir.mkdir(parents=True,exist_ok=True)
            for binary in ('forge.exe','next-forge.exe'):
                if not (self.dir/binary).exists():shutil.copyfile(dist/binary,self.dir/binary)
        print('TEST',self.dir,flush=True)
        self.env={k:v for k,v in os.environ.items() if not k.startswith('NEXT_FORGE_')}
        self.env.update(NEXT_FORGE_HOME=str(self.dir/'home'),NEXT_FORGE_CODEX=str(dist/'engine/bin/codex.exe'))
        self.env.update(options)
    def __enter__(self):
        self.p=launch(self.dir,[self.dir/'forge.exe'],env=self.env,cwd=self.dir,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8')
        return self
    def __exit__(self,*args):
        self.p.stdin.close();self.p.wait(timeout=12)
    def rpc(self,cmd,w=None,fail=False,**kw):
        if w is not None:kw.update(id=w)
        if cmd in ('new','follow','grant','steer','note','decide','pause','resume','cancel','schedule','accept','combine','resolve'):
            kw.setdefault('op',key())
        self.p.stdin.write(json.dumps(dict(cmd=cmd,**kw))+'\n');self.p.stdin.flush()
        result=json.loads(self.p.stdout.readline())
        if fail:
            assert not result['ok'],cmd
            return result.get('error')
        if not result['ok']:raise RuntimeError((cmd,result.get('error')))
        return result['result']
    def wait(self,w,*states,timeout=90):
        start=time.monotonic()
        while time.monotonic()-start<timeout:
            row=self.rpc('get',w)
            if row['status'] in states:return row
            if row['status'] in ('unknown','failed','stopped'):raise AssertionError((row['status'],row['error'][:260]))
            time.sleep(.08)
        raise TimeoutError((row['status'],row['error'][:160]))
    def events(self,w):
        rows=[];cursor=0
        while True:
            v=self.rpc('events',w,after=cursor,limit=300)
            if not v['events']:return rows
            cursor=v['cursor'];rows.extend(v['events'])
    def lab(self,**opts):return self.rpc('new',mode='lab',prompt='演示精彩对局 '+key(),profile='测试工作指令 '+key(),**opts)['id']

if __name__=='__main__':
    with Test() as t:
        a=t.lab()
        w=t.wait(a,'running')
        op=t.rpc('steer',a,rev=1,turn=w['turn'],prompt='仅展示公开步骤 '+key())['op']
        t.wait(a,'done')
        print('STEER',t.rpc('control',a,op=op),flush=True)
        for rev in (1,2):
            if rev==2:
                t.rpc('follow',a,rev=1,prompt='第二轮 '+key())
                t.wait(a,'done')
            v=t.rpc('calls',a,rev=rev)
            print('CONTEXT',rev,v['inputs'],v['requests'][0]['context'],flush=True)


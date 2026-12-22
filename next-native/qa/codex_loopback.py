"""Isolated local responses fixture. No keys, no actual model, no tools requested."""
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
import hashlib,json,struct,subprocess,sys,threading,time,zlib
from pathlib import Path
from test_lifecycle import Run, recover

def blocks(file):
    with file.open('rb') as stream:
        assert stream.read(8)==b'NXRAW001'
        seq=total=0
        while True:
            nr,n,crc=struct.unpack('<QII',stream.read(16))
            assert seq==nr and n<=65536
            if n==0:
                assert zlib.crc32(struct.pack('<Q',total))==crc and not stream.read(1)
                return
            raw=stream.read(n)
            assert len(raw)==n and zlib.crc32(raw)==crc
            total+=n
            seq+=1
            yield raw

RESPONSES=['先整理录像索引，再设计联机对局挂起。','只从历史录像读取精彩片段，输出离线演示目录。']
class Handler(BaseHTTPRequestHandler):
    protocol_version='HTTP/1.1'
    def log_message(self,*args): pass
    def do_GET(self):
        self.send_error(404)
    def do_POST(self):
        if self.path!='/v1/responses' or self.headers.get('Authorization'):
            self.send_error(403)
            return
        n=int(self.headers.get('Content-Length','0'))
        assert 0<n<2**22,n
        data=json.loads(self.rfile.read(n))
        texts=[p['text'] for item in data.get('input',[]) if item.get('role')=='user' for p in item.get('content',[]) if p.get('type')=='input_text' and 'NEXT revision=' in p['text']]
        assert len(texts)==1
        prompt=texts[0]
        rev=int(prompt.split('NEXT revision=')[1].splitlines()[0])
        assert rev in (1,2) and '在桌面上随时演示精彩对局。' in prompt
        assert ('只读已保存的对局' in prompt)==(rev==2)
        self.server.requests.append((rev,prompt,time.perf_counter_ns()))
        if self.server.barrier: self.server.barrier.wait(28)
        rid=f'resp_local_{rev}'
        item=dict(type='message',role='assistant',id=f'msg_{rev}',status='completed',
            content=[dict(type='output_text',text=RESPONSES[rev-1],annotations=[])])
        values=[
            dict(type='response.created',response=dict(id=rid,status='in_progress',output=[])),
            dict(type='response.output_item.added',output_index=0,item={**item,'status':'in_progress','content':[]}),
            dict(type='response.output_text.delta',output_index=0,content_index=0,item_id=item['id'],delta=RESPONSES[rev-1]),
            dict(type='response.output_item.done',output_index=0,item=item),
            dict(type='response.completed',response=dict(id=rid,status='completed',output=[item]))]
        raw=''.join(f"event: {e['type']}\ndata: {json.dumps(e,ensure_ascii=False)}\n\n" for e in values).encode('utf8')
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.send_header('Content-Length',str(len(raw)))
        self.send_header('Connection','close')
        self.end_headers()
        self.wfile.write(raw)
        self.wfile.flush()

def main():
    exe,cli,dest=map(lambda p:Path(p).resolve(),sys.argv[1:4])
    count=int(sys.argv[4])
    assert exe.is_file() and cli.is_file() and 1<=count<=4
    recover()
    dest.mkdir()
    with Run(dest, suite="loopback") as active:
        exercise(exe,cli,dest,count,active)


def exercise(exe,cli,dest,count,active):
    env = active.env()
    # Serialize only the act of inheriting the lease. Requests still run in parallel.
    launch = threading.Lock()
    barrier=threading.Barrier(count) if count>1 else None
    def run(index):
        work=dest/f'任务-{index}'
        with ThreadingHTTPServer(('127.0.0.1',0),Handler) as srv:
            srv.requests=[]
            srv.barrier=barrier
            th=threading.Thread(target=srv.serve_forever,daemon=True)
            th.start()
            t=time.perf_counter_ns()
            try:
                log=dest/f"lane-{index}.log"
                with log.open("xb") as f:
                    with launch:
                        proc=active.lease.popen([exe,'lab',work,cli,str(srv.server_address[1])],
                                                env=env,stdout=f,stderr=subprocess.STDOUT)
                    with proc:
                        try:
                            proc.wait(timeout=95)
                        except BaseException:
                            proc.kill()
                            raise
                if proc.returncode:
                    print(log.read_text(encoding="utf8",errors="replace")[-1500:],flush=True)
                    for path in work.glob('*/diagnostics.txt'):
                        print(path.read_text(encoding='utf8',errors='replace')[-900:],flush=True)
                    raise subprocess.CalledProcessError(proc.returncode,proc.args)
                assert [a[0] for a in srv.requests]==[1,2]
                receipts=[]
                for rev,prompt,received in srv.requests:
                    base=work/f'revision-{rev}'
                    assert prompt==(base/'submitted.txt').read_text(encoding='utf8')
                    events=[json.loads(line) for line in b''.join(blocks(base/'public.nx')).splitlines()]
                    types=[e['type'] for e in events]
                    assert 'thread.started' in types and 'turn.completed' in types
                    assert [e['item']['text'] for e in events if e['type']=='item.completed' and e['item']['type']=='agent_message']==[RESPONSES[rev-1]]
                    receipts.append(dict(revision=rev,inputSha256=hashlib.sha256(prompt.encode('utf8')).hexdigest(),publicEvents=len(events),elapsedToRequestMs=round((received-t)/1e6)))
                return dict(lane=index,requests=receipts,elapsedMs=round((time.perf_counter_ns()-t)/1e6),productSHA256=hashlib.sha256((work/'离线演示目录.md').read_bytes()).hexdigest())
            finally:
                srv.shutdown()
    with ThreadPoolExecutor(count) as pool:
        summary=list(pool.map(run,range(count)))
    assert len(set(w['productSHA256'] for w in summary))==1
    data=dict(backend='loopback fixed responses',lanes=count,barrierEachRevision=bool(barrier),cliVersion=subprocess.check_output([cli,'--version'],text=True).strip(),results=summary)
    (dest/'verified.json').write_text(json.dumps(data,indent=2),encoding='utf8')
    print('PASS',count,'workflows',count*2,'exact requests and responses',flush=True)
if __name__=='__main__':
    main()

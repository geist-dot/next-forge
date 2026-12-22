"""No network. Uses a fresh disposable project and one independently launched native host."""
import ctypes as c, hashlib, json, os, struct, subprocess as sp, sys, time
from pathlib import Path
import uuid
sys.path.insert(0, str(Path(__file__).resolve().parents[2]/"qa"))
from test_lifecycle import Run, recover, write_json
exe=Path(sys.argv[1]).resolve()
fixtures=Path(__file__).resolve().parents[1]/'samples'
def call(*args,fail=False):
    r=active.lease.run([exe,*args],capture_output=True,encoding='utf8',timeout=12)
    assert (r.returncode!=0)==fail,(args,r.stderr)
    return r.stderr if fail else json.loads(r.stdout)
def cpu_and_storage(p):
    kernel=c.WinDLL('kernel32')
    handle=c.c_void_p(int(p._handle))
    t=(c.c_uint64*4)()
    assert kernel.GetProcessTimes(handle,*[c.byref(t,8*i) for i in range(4)])
    class Counters(c.Structure):
        _fields_=[('size',c.c_uint32),('faults',c.c_uint32)]+[(name,c.c_size_t) for name in 'peak ws a b d e f g private'.split()]
    mem=Counters()
    mem.size=c.sizeof(mem)
    assert c.WinDLL('psapi').GetProcessMemoryInfo(handle,c.byref(mem),mem.size)
    return (t[2]+t[3])/10000,mem.ws,mem.private
def frame(p,op,payload=b''):
    p.stdin.write(struct.pack('<4sII',b'NXC1',op,len(payload))+payload)
    p.stdin.flush()
    h,kind,size=struct.unpack('<4sII',p.stdout.read(12))
    data=p.stdout.read(size)
    assert (h,kind)==(b'NXC1',op),data[:100]
    return data
report={}
recover()
results=Path(os.environ.get("NEXT_QA_RESULTS",fixtures.parent/"runs"))/("offline-"+uuid.uuid4().hex)
results.mkdir(parents=True, exist_ok=False)
with Run(results,suite="offline") as active:
    root=active.work
    original=root/'original'
    original.mkdir()
    home=root/'state'
    old=b'{"online":true}'
    original.joinpath('settings.json').write_bytes(old)
    call('init',original/'invalid',original,fail=True)
    assert not (original/'invalid').exists()
    call('init',home,original)
    call('task',home,fixtures/'player-task.json')
    def act(*actions,fail=False):
        file=root/'ops.json'
        file.write_text(json.dumps([dict(scope='player',**o) for o in actions]),encoding='utf8')
        return call('as',home,'X',file,fail=fail)
    def proposal(id,path,data,base='new'):
        return dict(op='propose',id=id,path=path,text=data,base=base)
    def accept(id,data):
        return dict(op='adopt',id=id,sha256=hashlib.sha256(data.encode()).hexdigest())
    settings='{"online":false,"retain":12}'
    cn='{"title":"精彩回放","play":"播放"}'
    act(proposal('bug','../main.json','no'),fail=True)
    act(proposal('main','settings.json',settings,hashlib.sha256(old).hexdigest()),accept('main',settings))
    act(dict(op='verify'),fail=True)
    result=act(proposal('labels','zh-CN.json',cn),accept('labels',cn),dict(op='verify'))[-1]['result']
    assert result['passed']==4
    act(dict(op='release',id='copy',proof=result['proof']))
    before=call('state',home)
    with active.lease.popen([exe,'host',home],stdin=sp.PIPE,stdout=sp.PIPE,creationflags=getattr(sp,'CREATE_NO_WINDOW',0)) as host:
        assert json.loads(frame(host,1))==before
        assert json.loads(frame(host,2,b'[]'))==[]
        scene=call('scene',home)
        assert len(frame(host,3))==16*len(scene['events'])
        assert frame(host,4,hashlib.sha256(cn.encode()).hexdigest().encode())==cn.encode()
        if os.name=='nt':
            cpu,ws,private=cpu_and_storage(host)
            t=time.perf_counter()
            time.sleep(3)
            end,ws2,private2=cpu_and_storage(host)
            report['idleHost']={'intervalMs':round((time.perf_counter()-t)*1000,2),'cpuMs':round(end-cpu,3),
                'workingSetBytes':ws2,'privateBytes':private2}
        host.stdin.close()
        assert host.wait(timeout=5)==0
    assert call('state',home)==before
    assert call('export',home,root/'export','copy')['files']==2
    assert (root/'export'/'zh-CN.json').read_text(encoding='utf8')==cn
    assert not (original/'zh-CN.json').exists()
    assert (original/'settings.json').read_bytes()==old
    call('export',home,original/'invalid','copy',fail=True)
    token=call('preview',home,'copy')['confirm']
    call('apply',home,'wrong','copy',fail=True)
    (original/'settings.json').write_text('concurrent user edit',encoding='utf8')
    call('apply',home,token,'copy',fail=True)
    assert (original/'settings.json').read_bytes()==b'concurrent user edit'
    (original/'settings.json').write_bytes(old)
    # Simulate a crash after the first atomic replacement, using the same write-ahead record.
    statefile=home/'board.nx'
    saved=statefile.read_bytes()
    board=json.loads(saved[40:])
    board['pending_write']=call('preview',home,'copy')
    board['seq']+=1
    data=json.dumps(board,separators=(',',':')).encode()
    statefile.write_bytes(saved[:8]+hashlib.sha256(data).digest()+data)
    (original/'settings.json').write_text(settings,encoding='utf8')
    call('rollback-incomplete',home,'wrong',fail=True)
    assert call('rollback-incomplete',home,token)['restored']
    assert (original/'settings.json').read_bytes()==old
    call('apply',home,token,'copy',fail=True)
    fresh=call('preview',home,'copy')['confirm']
    assert call('apply',home,fresh,'copy')['files']==2
    assert (original/'settings.json').read_text(encoding='utf8')==settings
    assert (original/'zh-CN.json').read_text(encoding='utf8')==cn
    report.update(verified=4,duplicateState=True,binaryCommands=[1,2,3,4],skippedOutsidePaths=True,
        wrongConfirmationRejected=True,concurrentEditPreserved=True,stagedRollback=True,disposableWritebackFiles=2)
    write_json(results/"offline.json",report)
    if len(sys.argv)>2:write_json(Path(sys.argv[2]),report)
print(json.dumps(report,indent=2))

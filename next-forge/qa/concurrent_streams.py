"""Four concurrent full local Codex launches. Fixed Responses service, real Windows output."""
from forge_test import Test,root
import hashlib,json
expected=b'FORGE_STREAM_START\r\n'+(b'x'*8192+b'\r\n')*512+b'FORGE_STREAM_END\r\n'
digest=hashlib.sha256(expected).hexdigest()
with Test('four-streams',NEXT_FORGE_LAB_STREAM='burst',NEXT_FORGE_PARALLEL='4') as t:
    r=t.rpc
    r('pause')
    jobs=[t.lab(guard={'maxTools':4,'generationLimit':6}) for _ in range(4)]
    r('resume')
    rows=[];begins=[];ends=[]
    for w in jobs:
        t.wait(w,'done',timeout=90)
        view=r('calls',w,fresh=True)
        assert view['source']['state']=='continuous'
        c=next(c for c in view['calls'] if c['tool']=='exec_command')
        stream=c['streams'][0]
        print('OBSERVED',c['streamStatus'],stream['lagged'],stream['collected']['bytes'],flush=True)
        assert c['gate']['allowed'] and c['streamStatus']=='matched'
        assert not c['nonzeroExit'] and c['output']['storedSha256']==digest
        assert stream['collected']==stream['received'] and stream['lagged']==0
        assert stream['collected']['sha256']==stream['emitted']['sha256']==digest
        assert stream['public_text']==c['output']['receipt']['captured']
        pub=c['public']
        start=r('evidence',w,seq=pub[0]['seq'])['captured']
        end=r('evidence',w,seq=pub[-1]['seq'])['captured']
        begins.append(start);ends.append(end)
        rows.append(dict(inputChunks=stream['received']['chunks'],publicChunks=c['output']['chunks'],bytes=len(expected),durationMs=end-start))
    overlap=min(ends)-max(begins)
    assert overlap>0,overlap
    result=dict(workers=rows,overlapMs=overlap,sha256=digest)
    (root/'streams6.json').write_text(json.dumps(result,indent=2))
    print('PASS',result,flush=True)


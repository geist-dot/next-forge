"""Read local record types only. Never store messages, paths, arguments, tool results or account data."""
from pathlib import Path
import collections,json,sys,math
def stats(a):
    z=sorted(a)
    return dict(n=len(z),**{f'p{p}':z[math.ceil(len(z)*p/100)-1] for p in (25,50,75,90,95,99,100)}) if z else dict(n=0)
turns={};done=set();aborted=set();sizes=[];invalid=0
for file in (Path.home()/'.codex/sessions').rglob('*.jsonl'):
    active=None
    local=set()
    with file.open('rb') as f:
        for line in f:
            if b'"event_msg"' not in line[:160] and b'"response_item"' not in line[:160]:continue
            if not any(k in line[:300] for k in (b'"task_started"',b'"task_complete"',b'"turn_aborted"',b'"function_call"',b'"custom_tool_call"')):continue
            try:v=json.loads(line)
            except ValueError:invalid+=1;continue
            data=v.get('payload',{});kind=data.get('type')
            if v['type']=='event_msg':
                k=data.get('turn_id') or active
                if kind=='task_started':
                    active=data.get('turn_id')
                    if active:turns.setdefault(active,set());local.add(active)
                elif kind in ('task_complete','turn_aborted') and k:
                    (done if kind=='task_complete' else aborted).add(k)
                    if active==k:active=None
            elif active and kind in ('function_call','custom_tool_call'):
                if data.get('call_id'):turns[active].add(data['call_id'])
    if local:sizes.append(len(local))
x=[len(t)for k,t in turns.items() if k in done and k not in aborted]
positive=[n for n in x if n]
obj=dict(filesWithStarts=len(sizes),distinctStarts=len(turns),aborted=len(aborted),completed=stats(x),withTools=stats(positive),noTools=x.count(0),
         bands={str(n):sum(i<=n for i in positive) for n in (1,4,8,16,32,56,100,560,5600)},parseErrors=invalid)
print(obj);Path(sys.argv[1]).write_text(json.dumps(obj,indent=2),encoding='utf8')

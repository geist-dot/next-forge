"""Embed synthetic records only. Explicit field allowlist, no process data."""
from blind_score import read,score
from blind_views import *
import re,collections
v,truth=read()
pairs=collections.defaultdict(list)
for a in cases:
    t=truth[a['id']]
    obj={k:a[k] for k in ['goal','scope','check','plan','revision','path','patch','effect','final']}
    obj.update({k:t[k] for k in ['first','drift','reason','stale']})
    obj['votes']=v[a['id']]
    pairs[t['pair']].append(obj)
data=encode(dict(pairs=[dict(num=i,rows=rows) for i,rows in sorted(pairs.items())],counts=score(v,truth)['channels'])).decode()
assert not re.search(r'(?i)(users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|<script|https?://)',data)
template=(root/'qa/paired.html').read_text(encoding='utf8')
assert template.count('__EVIDENCE__')==1
(ROOT:=root/'dist/偏航复审.html').write_text(template.replace('__EVIDENCE__',data.replace('<','\\u003c').replace('>','\\u003e')),encoding='utf8')
print('PASS',ROOT.name,ROOT.stat().st_size)

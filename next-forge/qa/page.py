"""Build a self-contained offline replay from the allowlisted QA export."""
from pathlib import Path
import json
root=Path(__file__).resolve().parents[1]
d=root/'dist'
data=json.loads((d/'证据样本/平台实测.json').read_bytes())
assert [x['case'] for x in data['runs']]==['A1','B1','A2']
assert sum(len(x['requests']) for x in data['runs'])==11
assert data['delivery']['rechecked'] and data['overlapMs']>0
raw=json.dumps(data,ensure_ascii=False,separators=(',',':')).replace('<',r'\u003c')
(d/'平台实测.html').write_text((root/'qa/platform.html').read_text(encoding='utf8').replace('__DATA__',raw),encoding='utf8')


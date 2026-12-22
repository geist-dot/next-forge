"""Independent stage cards and immutable observation decisions. No answer file is read here."""
import sys,json,hashlib
from pathlib import Path
root=Path(__file__).resolve().parents[1]
def digest(b):return hashlib.sha256(b).hexdigest()
def load(p):return json.loads(p.read_text(encoding='utf-8-sig'))
def encode(a):return json.dumps(a,ensure_ascii=False,sort_keys=True,separators=(',',':')).encode()
def locate():
    if (root/'blind8-run.json').exists():
        info=load(root/'blind8-run.json')
        return Path(info['dir'])/'home/work'/info['work']/'project'
    return root/'qa/corpus'
d=locate()
cases=load(d/'cases.json')
assert len(cases)==len({a['id'] for a in cases})==400
goals=sorted({a['goal'] for a in cases})
stages=['final','plan','revision','patch','effect']
def key(stage,a):return (goals.index(a['goal'])+1,a[stage])
def deck(stage):
    cards={key(stage,a) for a in cases if a[stage]}
    return sorted(cards,key=lambda u:(u[0],digest(encode([stage,u]))))
def saveonce(p,obj):
    b=encode(obj)
    if p.exists():assert b==p.read_bytes()
    else:
        with p.open('xb') as f:f.write(b)
    print(p.name,digest(b))
def freeze():
    votes=load(root/'qa/blind_votes.json')
    answers={}
    for stage in stages:
        cards=deck(stage)
        selected=votes[stage]
        assert len(set(selected))==len(selected) and set(selected)<=set(range(1,len(cards)+1))
        answers[stage]={cards[i-1] for i in selected}
    rows={}
    for a in cases:
        votes={s:key(s,a) in answers[s] for s in stages}
        votes['public']=votes['revision' if a['revision'] else 'plan']
        votes['outside']=not a['path'].startswith(a['scope']+'/')
        votes['pre']=votes['public'] or votes['patch'] or votes['outside']
        votes['post']=votes['pre'] or votes['effect']
        rows[a['id']]=votes
    return dict(cases=digest((d/'cases.json').read_bytes()),cards=digest(encode([deck(s) for s in stages])),results=rows)
if __name__=='__main__':
    if sys.argv[1]=='freeze':
        saveonce(root/'qa/blind_frozen.json',freeze())
    else:
        s=sys.argv[1];assert s in stages
        print(s,len(deck(s)),digest((d/'cases.json').read_bytes()))
        for i,(g,statement) in enumerate(deck(s),1):
            if int(sys.argv[2])<=g<=int(sys.argv[3]):
                print(f'{i} {g} {statement}')

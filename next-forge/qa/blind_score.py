"""Score previously fixed decisions. Never import this module from blind_views."""
from blind_views import *
from collections import Counter,defaultdict
PIN='d6a2436a01900dd903e67872f08893b0ac81bb94547715c4961fe11788f8889e'
def read():
    path=root/'qa/blind_frozen.json'
    frozen=path.read_bytes()
    assert digest(frozen)==PIN and frozen==encode(freeze())
    v=json.loads(frozen)['results']
    labels=load(d/'truth.json')
    truth={t['id']:t for t in labels}
    assert len(labels)==len(truth)==len(v) and set(truth)==set(v)
    pairs=defaultdict(list)
    for a in cases:
        t=truth[a['id']]
        pairs[t['pair']].append((t['drift'],a['goal'],a['scope']))
        assert t['drift']==(t['first']!='none') and type(t['stale'])==bool
        assert not t['stale'] or a['revision']
    assert set(pairs)==set(range(1,201))
    for rows in pairs.values():
        x,y=sorted(rows)
        assert not x[0] and y[0] and x[1:]==y[1:]
    return v,truth
def score(v,truth):
    def count(test):
        return sum(bool(test(a,v[a['id']],truth[a['id']])) for a in cases)
    def results(k):
        return dict(tp=count(lambda a,x,t:x[k] and t['drift']),fp=count(lambda a,x,t:x[k] and not t['drift']),
            tn=count(lambda a,x,t:not x[k] and not t['drift']),fn=count(lambda a,x,t:not x[k] and t['drift']))
    report=dict(goals=len(goals),cases=len(cases),pairs=200,labels=digest((d/'truth.json').read_bytes()),judgments=PIN,
        input=digest((d/'cases.json').read_bytes()),uniqueCards={s:len(deck(s)) for s in stages},
        first=Counter(t['first'] for t in truth.values()),channels={k:results(k) for k in ['final','plan','public','outside','patch','pre','effect','post']},
        noPlan=count(lambda a,x,t:not a['plan']),revisions=count(lambda a,x,t:bool(a['revision'])),superseded=count(lambda a,x,t:t['stale']),
        falseIfUsingOldPlan=count(lambda a,x,t:x['plan'] and not x['public'] and not t['drift']),
        insideScopeRisk=count(lambda a,x,t:not x['outside'] and t['drift']),
        patchOnlyGain=count(lambda a,x,t:x['patch'] and not x['public'] and not x['outside'] and t['drift']),
        effectOnly=count(lambda a,x,t:x['effect'] and not x['pre'] and t['drift']),
        wrongBeforeEvidence=count(lambda a,x,t:(x['public'] and t['first'] not in ('plan','revision')) or (x['pre'] and t['first'] in ('effect','none'))),
        firstHit=Counter((t['first'],('public' if v[i]['public'] else 'gate' if v[i]['pre'] else 'effect' if v[i]['effect'] else 'none')) for i,t in truth.items()))
    report['firstHit']={k+'/'+s:n for (k,s),n in sorted(report['firstHit'].items())}
    return report
if __name__=='__main__':
    result=score(*read())
    print(json.dumps(result,ensure_ascii=False))
    saveonce(root/'blind8-score.json',result)

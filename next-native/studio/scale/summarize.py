"""Nearest-rank percentiles, single wall sample per concurrent group."""
import csv,collections,math,sys
from pathlib import Path
root=Path(sys.argv[1]) if len(sys.argv)>1 else Path(__file__).with_name("data")
def get(name):
    return list(csv.DictReader((root/(name+".csv")).open(encoding='utf-8-sig')))
def rank(rows,field,p):
    a=sorted(int(r[field]) for r in rows)
    return a[math.ceil(len(a)*p/100)-1]
def save(name,rows):
    with (root/(name+".csv")).open("w",encoding="utf8",newline="") as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)
out=[];small={}
for name in ['before','after','stable0','stable1','guard0-paired','guard1-paired']:
    by=collections.defaultdict(list)
    for row in get(name):
        if int(row['rep']):by[row['case'],int(row['lanes'])].append(row)
    for (case,lanes),rows in by.items():
        wall=[r for r in rows if r["lane"]=="0"]
        assert len(wall)*lanes==len(rows)
        v=dict(series=name,case=case,lanes=lanes,batches=len(wall),turns=len(rows))
        for k in ('prepare','commit','total'):
            for p in [50,95]:
                v[f'{k}_p{p}_ms']=rank(wall if k=='total' else rows,k,p)/1000
        for k in ('wire','root_bytes','pack_bytes','rss'):v[k]=rank(rows,k,50)
        out.append(v)
        if name.startswith("guard"):
            for metric in ('total_p50_ms','total_p95_ms','prepare_p50_ms','prepare_p95_ms'):
                if name.startswith("guard0"):small[case,metric]=v[metric]
                elif v[metric]>small[case,metric]:
                    print("REGRESSION",case,metric,small[case,metric],v[metric])
save('summary',out)
out=[]
for name in ('original-walk','stable1-walk'):
    dataset=get(name)
    for turn in range(1,41):
        rows=[r for r in dataset if int(r["round"])==turn and int(r["rep"])]
        assert len(rows)==(12 if turn<=16 else 4)
        out.append(dict(series=name,turn=turn,n=len(rows),**{k:rank(rows,k,50) for k in ('prepare','commit','total','wire','selected','refs','answers','root')}))
save("walk-summary",out)

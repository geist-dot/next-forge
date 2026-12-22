"""ABBA crossover. Two timing passes per executable in each block, no parallel disk workloads."""
from pathlib import Path
import os,csv,subprocess as sp,sys
bin_dir=Path(os.environ["LAB"])
d=Path(os.environ.get("NEXT_EVIDENCE",bin_dir))
a,b=sys.argv[1:3];label=sys.argv[3]
out={}
for i,j in enumerate([0,1,1,0,1,0,0,1]):
    tag=label+str(i)
    env=dict(os.environ,TAG=tag,CASES="cold:16:1,blank:24:1,tiny:24:1,short:24:1,normal:24:1,daily16:16:1")
    if i>=4:env["STABLE"]="1"
    with (d/(tag+".log")).open("xb") as log:
        sp.run([bin_dir/([a,b][j]+".exe"),"--ignored","scale_run","--nocapture"],env=env,stdout=log,stderr=sp.STDOUT,check=True,timeout=60)
    rows=out.setdefault(j,[])
    for r in csv.DictReader((d/(tag+".csv")).open()):
        if int(r["rep"]):rows.append(dict(**r,block=i,restore="external" if i>=4 else "owner"))
for j,rows in out.items():
    with (d/(label+str(j)+"-paired.csv")).open("w",newline="") as f:
        w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)

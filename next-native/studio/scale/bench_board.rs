#[cfg(test)]
pub mod scale_bench {
    use super::*;
    use std::time::Instant;
    fn root()->PathBuf {PathBuf::from(std::env::var_os("LAB").unwrap())}
    fn evidence()->PathBuf {std::env::var_os("NEXT_EVIDENCE").map(PathBuf::from).unwrap_or_else(root)}
    pub fn setup(n:usize)->Vec<V>{
        let mut v=vec![json!({"op":"identity","id":"work","version":"v1","prompt":"独立核对事项，按授权提议修改并检查。"})];
        for who in &["A","B","C","D"][..n] {
            let s=format!("live{who}");
            v.extend([json!({"op":"create_session","id":who,"identity":"work"}),
            json!({"op":"activate","session":who}),
            json!({"op":"scope","id":s,"goal":"检查当前模块的边界条件","steps":250,"files":[format!("{s}.rs")],"ceiling":RIGHTS}),
            json!({"op":"assign","session":who,"scope":s,"brief":"仅修改目标模块"}),
            json!({"op":"grant","id":s,"session":who,"scope":s,"rights":RIGHTS})]);
        }
        v
    }
    pub fn reply(id:&str,path:&str,body:&str)->V{json!({"text":"","model":"replay","completed":true,"events":1,"calls":[{"id":format!("call-{id}"),"command":{"op":"propose","id":id,"path":path,"base":"new","text":body}}]})}
    fn action(b:&mut Board,h:&Path,s:&str,w:&str,k:&str,path:&str,text:&str)->Result<()>{
        b.reserve(h,Request{ticket:k,who:w,scope:s,prompt:"实现分配的模块，在当前职责范围内做好测试。",budget:16384,pull:&[],trigger:None})?;
        let id=format!("a{k}");
        let answer=b.record(h,k,&reply(&id,path,text))?;
        ensure!(answer["tools"][0]["result"]["result"]["id"]==id,"failed {k}");
        Ok(())
    }
    fn dump(h:&Path,b:&Board,name:&str)->Result<()> {
        let j=serde_json::to_vec(b)?;
        let mut raw=b"NEXTDB02".to_vec();raw.extend(Sha256::digest(&j));raw.extend(j);
        let n=b.items.values().filter(|i|i.kind=="artifact").count();
        let edges:usize=b.items.values().map(|i|i.deps.len()).sum();
        println!("{name},{n},{},{},{edges},{},{}",b.flights.len(),b.items.len(),raw.len(),hash(&raw));
        fs::write(h.join(format!("{name}.db")),raw)?;
        Ok(())
    }
    #[test]
    #[ignore]
    pub fn scale_seed()->Result<()> {
        let h=root().join("fixture");
        init(&h,None)?;
        for (label,lanes,history) in [("blank",1,0),("tiny",1,1),("short",1,4),("normal",1,9),("daily16",1,16),("zero",4,4)]{
            let mut b=load(&h)?;
            for cmd in setup(lanes){b.execute(&h,USER,&cmd)?;}
            for w in &["A","B","C","D"][..lanes]{
                for i in 0..history{
                    action(&mut b,&h,&format!("live{w}"),w,&format!("t-{w}-{i}"),&format!("live{w}.rs"),&format!("pub fn sample()->usize{{ {i} }}"))?;
                }
            }
            dump(&h,&b,label)?;
            if label!="zero"{continue}
            let mut files=fs::read_dir(root().join("Atlas"))?.filter_map(|f|f.ok().map(|x|x.path()))
              .filter(|p|p.extension().is_some_and(|x|x=="rs")&&p.file_name().unwrap()!="main.rs").collect::<Vec<_>>();
            files.sort();ensure!(files.len()==56,"need Atlas source");
            let mut seq=b.seq;
            for i in 1..=100{
                let mut fragment=Board{seq,identities:b.identities.clone(),sessions:b.sessions.clone(),..Default::default()};
                for (j,w) in ["A","B","C","D"].iter().enumerate(){
                    let scope=format!("case{i:03}{w}");
                    let names=(0..14).map(|n|format!("{scope}_{n}.rs")).collect::<Vec<_>>();
                    for c in [json!({"op":"scope","id":scope,"goal":"Atlas 历史独立工程","steps":100,"files":names,"ceiling":RIGHTS}),
                         json!({"op":"assign","scope":scope,"session":w,"brief":"检查历史模块"}),
                         json!({"op":"grant","scope":scope,"session":w,"rights":RIGHTS,"id":scope})]{fragment.execute(&h,USER,&c)?;}
                    for l in 0..14{
                        let content=fs::read_to_string(&files[14*j+l])?;
                        action(&mut fragment,&h,&scope,w,&format!("job-{scope}-{l}"),&names[l],&format!("// Project {i:03}\n{content}"))?;
                    }
                }
                seq=fragment.seq;b.seq=seq;
                b.areas.append(&mut fragment.areas);b.grants.append(&mut fragment.grants);b.items.append(&mut fragment.items);
                b.flights.append(&mut fragment.flights);b.events.append(&mut fragment.events);
                if [1,10,100].contains(&i){dump(&h,&b,&format!("x{i}"))?;}
            }
        }
        Ok(())
    }
    #[test]
    #[ignore]
    pub fn scale_run()->Result<()>{
        let h=root().join("fixture");let tag=std::env::var("TAG")?;
        let plan=std::env::var("CASES")?;
        let mut file=File::create_new(evidence().join(format!("{tag}.csv")))?;
        writeln!(file,"case,rep,lanes,lane,setup,prepare,commit,total,wire,root_bytes,pack_bytes,rss,head_added")?;
        for pair in plan.split(','){
            let p=pair.split(':').collect::<Vec<_>>();
            let (label,n,lanes)=(p[0],p[1].parse::<usize>()?,p[2].parse::<usize>()?);
            let mut template=vec![];
            let cold=label=="cold";
            if !cold{
                template=fs::read(h.join(format!("{label}.db")))?;
                atomic(&h.join("board.nx"),&template)?;
                let start=Instant::now();
                let converted=super::bench_convert(&h)?;
                println!("open {label}: converted={converted} us={}",start.elapsed().as_micros());
                if converted {template=fs::read(h.join("board.nx"))?;}
            }
            for rep in 0..=n{
                let home=if cold {root().join(format!("cold-{tag}-{rep}"))}else{h.clone()};
                if !cold {
                    let path=home.join("board.nx");
                    if std::env::var_os("STABLE").is_some(){
                        let tmp=home.join("other-process.tmp");
                        fs::write(&tmp,&template)?;
                        fs::rename(&tmp,&path)?;
                        let _=fs::read(&path)?;
                    }else{atomic(&path,&template)?;}
                }
                let pack=||fs::metadata(home.join("pages.nx")).map_or(0,|m|m.len());
                let before=pack();
                let start=Instant::now();
                if cold{init(&home,None)?;batch(&home,USER,&setup(1))?;}
                let setup_time=if cold{start.elapsed().as_micros()}else{0};
                let mut tuples=vec![];
                if lanes==1{tuples.push(crate::agent::scale_once(&home,"A")?);}
                else {
                    let barrier=std::sync::Barrier::new(lanes);
                    std::thread::scope(|s|->Result<()>{
                        let mut handles=vec![];
                        for who in &["A","B","C","D"][..lanes] {handles.push(s.spawn(||{barrier.wait();crate::agent::scale_once(&home,who)}));}
                        for handle in handles {tuples.push(handle.join().unwrap()?);}
                        Ok(())
                    })?;
                }
                let all=start.elapsed().as_micros();
                let len=fs::metadata(home.join("board.nx"))?.len();
                for (lane,(pre,commit,wire)) in tuples.into_iter().enumerate(){
                    writeln!(file,"{label},{rep},{lanes},{lane},{setup_time},{pre},{commit},{all},{wire},{len},{},{},{}",pack()-before,rss(),len.saturating_sub(template.len()as u64))?;
                }
                if rep==n {
                    let check=load(&home)?;
                    for who in &["A","B","C","D"][..lanes]{
                        ensure!(check.items.contains_key(&format!("target{who}"))&&check.flights[&format!("ticket{who}")].status=="completed","lost result");
                    }
                    println!("{label} {lanes} lanes OK items={} root={len}",check.items.len());
                }
            }
        }
        Ok(())
    }
    #[test]
    #[ignore]
    pub fn scale_walk()->Result<()>{
        let tag=std::env::var("TAG")?;
        let mut file=File::create_new(evidence().join(format!("{tag}-walk.csv")))?;
        writeln!(file,"rep,round,prepare,commit,total,wire,selected,refs,answers,root")?;
        for rep in 0..=12{
            let home=root().join(format!("walk-{tag}-{rep}"));
            init(&home,None)?;batch(&home,USER,&setup(1))?;
            let mut rows=vec![];
            for turn in 1..=if rep<=4{40}else{16}{
                match crate::agent::scale_step(&home,"A",&turn.to_string()){
                    Ok((pre,c,wire))=>rows.push((turn,pre,c,wire,fs::metadata(home.join("board.nx"))?.len())),
                    Err(e)=>{println!("stopped {rep} {turn} {e}");break}
                }
            }
            let b=load(&home)?;
            for (turn,pre,c,wire,root) in rows{
                let f=&b.flights[&format!("ticketA{turn}")];
                ensure!(f.status=="completed"&&b.items.contains_key(&format!("targetA{turn}")),"missing");
                let m=&f.manifest;
                let refs=m["references"].as_array().unwrap().iter().filter(|n|n["kind"]=="artifact").count();
                let receipts=m["included"].as_array().unwrap().iter().filter(|n|n["kind"]=="answer").count();
                writeln!(file,"{rep},{turn},{pre},{c},{},{wire},{},{refs},{receipts},{root}",pre+c,m["materialBytes"])?;
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    fn rss()->u64 {
        #[link(name="psapi")]
        unsafe extern "system"{fn GetProcessMemoryInfo(process:isize,p:*mut usize,size:u32)->i32;}
        let mut counters=[0usize;10];let len=std::mem::size_of_val(&counters) as u32;
        unsafe{GetProcessMemoryInfo(-1,counters.as_mut_ptr(),len);}
        counters[2]as u64
    }
    #[cfg(not(windows))] fn rss()->u64{0}
}

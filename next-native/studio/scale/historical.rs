#[cfg(test)]
#[test]
fn atlas_previous_envelopes()->Result<()>{
    use std::io::Write;
    let root=std::path::PathBuf::from(std::env::var_os("ATLAS_PROBE").unwrap());
    let bytes=fs::read(root.join("snapshots/047-00171.nx"))?;
    let state:V=serde_json::from_slice(&bytes[40..])?;
    let read=|v:&V|->Result<String>{
        let sha=field(v,"sha")?;
        let raw=fs::read(root.join("objects").join(sha))?;
        ensure!(hash(&raw)==sha,"corrupt");
        Ok(String::from_utf8(raw)?)
    };
    let output=std::path::PathBuf::from(std::env::var_os("NEXT_EVIDENCE").unwrap());
    let mut log=fs::File::create_new(output.join("repaired.csv"))?;
    writeln!(log,"lane,original_overage,digest_verified,before_compaction,wire,limit,uri,sha")?;
    let mut count=0;
    for f in state["flights"].as_object().unwrap().values(){
        let lane=field(f,"session")?;
        if f["status"]!="unknown"||lane=="C"{continue}
        let mut packet=f["manifest"].clone();
        let prompt=read(&packet["user"])?;
        packet["tests"]=state["areas"][field(f,"scope")?]["must"].clone();
        packet["user"]=json!(prompt);
        let expected=packet.as_object_mut().unwrap().remove("packetSHA256").unwrap();
        packet.as_object_mut().unwrap().remove("trigger");
        for r in packet["included"].as_array_mut().unwrap(){
            let id=field(r,"id")?;
            r["text"]=json!(read(&state["items"][id]["data"])?);
        }
        ensure!(expected==hash(serde_json::to_vec(&packet)?),"mismatched packet: {lane}");
        let (payload,s)=checked_request(packet,"gpt-6.2-sol",12,12,&prompt,16384)?;
        let sent=serde_json::to_vec(&payload)?.len();
        let original=match lane{"A"=>672,"B"=>528,"D"=>289,_=>bail!("unexpected lane")};
        ensure!(sent<=24576 && s["uri"]!=0,"expected compacted envelope");
        writeln!(log,"{lane},{original},true,{},{sent},24576,{},{}",s["before"],s["uri"],s["sha"])?;
        count+=1;
    }
    ensure!(count==3,"missing case");
    Ok(())
}
#[cfg(test)]
#[test]
fn atlas_sequence()->Result<()>{
    use std::io::Write;
    let root=std::path::PathBuf::from(std::env::var_os("ATLAS_PROBE").unwrap());
    let jobs:Vec<V>=serde_json::from_slice(&fs::read(root.join("stock.json"))?)?;
    let bytes=fs::read(root.join("snapshots/004-00034.nx"))?;
    fs::write(root.join("board.nx"),bytes)?;
    let output=std::path::PathBuf::from(std::env::var_os("NEXT_EVIDENCE").unwrap());
    let mut log=fs::File::create_new(output.join("atlas.csv"))?;
    writeln!(log,"round,lane,before,wire,success")?;
    let suffixes="series policy budget compare edge scenario quality view gate bundle demo check".split_whitespace().collect::<Vec<_>>();
    for round in 1..=12{
        for job in &jobs{
            let who=field(job,"session")?;
            let scope=field(job,"scope")?;
            let ticket=format!("t-{}-{who}-{round}",now());
            let (payload,stats)=admit(&root,job,"gpt-6.2-sol",&ticket,round,12)?;
            let id=format!("{scope}_{}",suffixes[(round-1)as usize]);
            let result=json!({"text":"","calls":[{"id":format!("call_{round:032}"),"command":{"op":"propose","id":id,"path":format!("{id}.rs"),"base":"new","text":format!("{who}{round}{}","x".repeat(8192))}}]});
            let x=board::commit_reply(&root,scope,&ticket,&result)?;
            ensure!(x["tools"][0]["result"]["result"]["id"]==id,"no proposal");
            let size=serde_json::to_vec(&payload)?.len();
            writeln!(log,"{round},{who},{},{size},true",stats["before"])?;
        }
    }
    Ok(())
}

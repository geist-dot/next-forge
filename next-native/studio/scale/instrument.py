"""Inject test-only probes in two private build trees. Neither uses the network."""
from pathlib import Path
import os,sys,shutil
lab=Path(os.environ['LAB']);here=Path(__file__).resolve().parent
base=sys.argv[1]=='base'
d=lab/('base' if base else 'trial')/'studio'
original=Path(os.environ.get("NEXT_ORIGINAL",here.parents[2]/'next-native'))
root=original if base else here.parents[1]
assert d.resolve()!=here.parent.resolve() and d.resolve()!=(original/'studio').resolve()
for dest,src in [(d,root/'studio'),(d.parent,root)]:
    shutil.copytree(src/'src',dest/'src',dirs_exist_ok=True)
    for k in ['Cargo.toml','Cargo.lock']:shutil.copyfile(src/k,dest/k)
src=d/'src'
with (src/'board.rs').open('a',encoding='utf8') as f:
    f.write('\n'+(here/'bench_board.rs').read_text(encoding='utf8'))
    f.write('\n#[cfg(test)] fn bench_convert(home:&Path)->Result<bool>{'+('let _=home;Ok(false)' if base else 'store::partition(home)')+'}\n')
agent=(src/'agent.rs').read_text(encoding='utf8')
if base:
    block=agent[agent.index('let mut packet = transaction('):agent.index('let (publisher, view)')]
    block=block.replace('let op = (|| -> Result<V> {','')
    commit='transaction(home,|b|b.record(home,&ticket,&reply))?'
else:
    block='let (payload,_)=admit(home,job,model,&ticket,round,rounds)?;'
    commit='board::commit_reply(home,scope,&ticket,&reply)?'
with (src/'agent.rs').open('a',encoding='utf8') as f:
    f.write("""
#[cfg(test)]
pub fn scale_once(home:&Path,who:&str)->Result<(u128,u128,usize)>{scale_step(home,who,"")}
pub fn scale_step(home:&Path,who:&str,suffix:&str)->Result<(u128,u128,usize)>{
    let s=format!("live{who}");
    let scope=s.as_str();
    let budget:usize=16384;
    let prompt="对照样例补充异常输入测试并交付。";
    let model="gpt-6.2-sol";let (round,rounds)=(1u64,1u64);
    let job=&json!({"session":who,"scope":scope,"prompt":prompt});
    let ticket=format!("ticket{who}{suffix}");let pull:Vec<String>=vec![];
    let reply=board::scale_bench::reply(&format!("target{who}{suffix}"),&format!("live{who}.rs"),"pub fn checked(x:u32)->u32{x.saturating_add(1)}");
    let timer=std::time::Instant::now();
    """+block+"""
    let pre=timer.elapsed().as_micros();
    let timer=std::time::Instant::now();
    let receipt="""+commit+""";
    let elapsed=timer.elapsed().as_micros();
    ensure!(receipt["tools"][0].get("error").is_none()&&receipt["late"]==false,"failed commit {receipt}");
    Ok((pre,elapsed,serde_json::to_vec(&payload)?.len()))
}
""")

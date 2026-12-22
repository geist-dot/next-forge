"""Explicitly authorized four isolated engineering workers. No automatic integration."""
from forge_test import Test,key,root
from pathlib import Path
import sys,shutil,json,time,hashlib
assert sys.argv[1:]==['--real-codex','--workers=4']
jobs=[
('admission','src/dispatch.rs','完善受理调度。定位高优先级连入导致的饥饿或重复全表扫描，设计兼顾稳定排队、有限等待和批量查询成本的改进。不得改变固定轮次依赖、独占、暂停或权限制约。保留原函数签名，新增调度字段必须兼容 serde 缺省。新增单测。'),
('request','src/report.rs','完善 Context 逐请求对账，尤其是索引中断、非法位置、角色错配、相同摘要不同意图、旧轮引用或压缩后无法证明的情况。保留当前 API 和旧数据兼容，避免把未知说成已证实。加有针对性的单测。'),
('tools','src/guard.rs','检查本机工具控制的并发、时限、权限衰减、陈旧决定、秘密预览和取消竞态。选最重要的实际问题修复，确保失败时不授权，不影响真实受控补丁。控制协议和其它文件接口不变。加有针对性的单测。'),
('delivery','src/workspace/deploy.rs','完善生效和故障恢复。重点解决写入暂存文件时中断遗留半份文件导致无法自动恢复。只处理能证明归属和内容的文件，未知内容保留并拒绝，绝不扩大可写范围。兼顾大项目和兼容旧记录，保留全部 cfg(test) 故障点。加有针对性的单测。')]
common="""你是 NEXT Forge 独立承包的一个施工子任务。只读当前副本内提供的源码，按下方职责独立实现，结果由主控复核后决定是否合入。其它子任务同时在不同副本工作。
只可修改指定的一个源码文件以及新建 REVIEW.md。先读关联代码。用最小可维护改动确保生产可用，不引入新依赖。按既有 Rust 风格补充单测。当前只是源码副本，禁止运行 cargo、构建或安装，也不要访问副本外部、联网、调用服务、使用其他智能体、读取凭据或更改设置。可用本机文件查看命令、apply_patch 与 rustfmt --edition 2024 --config skip_children=true 指定文件。
在 REVIEW.md 用中文完整写明缺陷、复现方式、修复、局限、待主控运行的验证。不要声称未运行的测试通过。最后只返回 REVIEW.md 的路径。
"""
def digest(p):return hashlib.sha256(p.read_bytes()).hexdigest()
with Test('engineering',NEXT_FORGE_PARALLEL='4') as t:
    stage=t.dir/'input'
    stage.mkdir()
    shutil.copytree(root/'src',stage/'src')
    shutil.copytree(root/'observer/src',stage/'observer/src')
    shutil.copyfile(root/'Cargo.toml',stage/'Cargo.toml')
    shutil.copyfile(root/'upstream/codex-rs/core/src/forge_trace.rs',stage/'core_reference.rs')
    for name,path,task in jobs:(stage/f'{name}.md').write_text(common+f'\n指定文件 {path}\n{task}\n',encoding='utf8')
    r=t.rpc
    r('pause')
    roster=[]
    for name,path,task in jobs:
        work=r('new',mode='copy',confirm=True,project=str(stage),profile='仅处理当前受托源码副本。不要再分派子任务。禁止发布和原项目写回。',prompt=f'请阅读当前副本内的 {name}.md 并按其要求完成施工。完成后仅返回复审文档路径。',guard=dict(generationLimit=48,maxTools=110),timeLimitMs=540000)['id']
        roster.append(dict(name=name,work=work,path=path,base=digest(stage/path)))
    (t.dir/'roster.json').write_text(json.dumps(roster))
    r('resume')
    prev={}
    while True:
        states={e['id']:e['status'] for e in r('state')['works']}
        if prev!=states:
            print({x['name']:states.get(x['work']) for x in roster},flush=True)
            prev=states
        if len(states)==4 and all(s in ['done','stopped','failed','unknown'] for s in states.values()):break
        time.sleep(2)
    for x in roster:
        w=r('get',x['work'])
        v=r('calls',x['work'])
        print(x['name'],w['status'],w['error'][:130],v['source']['state'],len(v['requests']),len(v['calls']),[e['path'] for e in r('changes',x['work']) or []],flush=True)


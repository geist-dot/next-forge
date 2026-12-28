# 反重力桌面原对话通知 · 可选配件

在 Windows 上，把一项已有 Forge 委托的提醒送到你指定的一个反重力桌面对话。默认未安装、未启用。需要 Antigravity App、配套 Forge 0.9 预览版、Windows PowerShell 5.1、Python 3.11 或更新版，无第三方 Python 依赖。若系统管理策略禁止运行脚本，请先按本机规定审核。

**适用情形**　你在反重力里继续做自己的工作，Codex 独立施工。需要补交成果、遇到阻塞、候选待验收或已交还时，原对话才会收到短提示。提示形如 `NEXT Forge 〈委托编号〉 v4 Awaiting acceptance`。它既不会转发工程正文或问题原文，也不会替你作决定。唤醒反重力可能消耗账号额度。

## 本机配对

1. 选一项新建的 `--external` 或 `--peer` 委托，记下 `mission status` 中的委托编号。可以用 `--held` 先暂缓。打开明确要接收通知的桌面对话，核对其链接中 `/c/` 后的完整 UUID。不要填项目编号、工作编号或反重力 CLI 的会话编号。
2. 将配件目录放到可信安装位置。以下示例假定它在 `D:\Tools\NEXT-Forge\antigravity`。用同一个 Windows 账号和相同的 Forge 数据目录完成全部步骤。若自定义了 `NEXT_FORGE_HOME`，确保本地命令、MCP 和 Sidecar 指向同一目录。
3. 核对下面两处编号后，在本机 PowerShell 执行一次配对。它会通过 `forge mission bind` 签发该委托的新凭证，使旧凭证失效。已有 MCP 连接应先停用，再用下面的 Mcp 模式接入。**不要另外执行 bind，也不要将凭证写进对话、配置模板或项目文件。**

```powershell
Set-Location 'D:\Tools\NEXT-Forge'
$mission = '这里填32位小写十六进制委托编号'
$conversation = '这里填带连字符的原对话小写UUID'
.\antigravity\start.ps1 -Mode Pair -Forge 'D:\Tools\NEXT-Forge\forge.exe' -Mission $mission -Conversation $conversation
```

本机脚本仅将当前用户 DPAPI 加密后的凭证保存在 `%LOCALAPPDATA%\NextForge\Notifications`。MCP 和通知进程按需从该处读取，凭证只经进程环境 `FORGE_MISSION_TOKEN` 交给 Forge。发送进程排除此环境变量。请保护这个 Windows 账号，同一账号下其他程序仍有可能访问保存的凭证。

## 启用

1. 编辑 [Sidecar 示例](sidecar.example.json) 的副本。填入相同的两个编号，替换为本机 PowerShell、脚本、`forge.exe` 和实际 `python.exe` 的绝对路径。每个参数各占一项。将改好的副本保存为 `%USERPROFILE%\.gemini\config\sidecars\next-forge-notify\sidecar.json`。请使用独立目录，保留既有配置。
2. 希望原对话能查收依据或继续发出决定时，按 [MCP 示例](mcp.example.json) 新增对应的本机服务，保留原来的其他服务。填入相同的两个编号和路径。仅使用通知时可以跳过此步。MCP 服务按委托绑定，能使用该服务的对话共享所授能力。`-Conversation` 只用于选择本机凭证和通知收件人，不能证明 MCP 调用方的对话身份。请限制该服务的可用范围。
3. 在反重力桌面版的“自动化”里检查并启用`NEXT Forge · 单项通知`。确认是正确的对话后再开始施工。通知器只查询 `forge_mission_status`，不派工、不启动暂缓委托、不使用 `--as-user`。按钮启用后可能马上通知当前状态。收到提醒时先核对最新 `epoch`、候选和证据，再决定下一步。

[Google Sidecar 说明](https://antigravity.google/docs/sidecars/#agentapi)介绍了 App 提供的发送环境。此配件使用本机已验证过位置的 `%USERPROFILE%\.gemini\antigravity\bin\agentapi.bat`。普通终端和独立 CLI 不能替代该环境。模板使用 `restart_policy=never`，已交还、已取消或出现连接错误后进程会结束。

## 在原对话稍后处理求助

使用配套新版 Forge 和本目录的通知器。已完成绑定时重启相关进程读取新版即可，无须为升级重新签发凭证。通知可选，答复需要该委托的 `mission-mcp`。只有 `--external` 主控能直接答复，单独的 `--peer` 仅能提交自己的材料、查询或留言。

收到 `Decision requested Check mission status when available` 时可以先做完手头工作。通知不含问题正文，也不会触发答复、返工或批准。忙完在**原对话**调用 `forge_mission_status`，查看 `help.id`、`help.request`、`help.attempt`、`reviewDecisions`、`checks` 及 `help.remaining`。只处理当前 `owner=external`、`phase=blocked` 且 `help.canAnswer=true` 的待办。没有收到通知时也可这样回查。

- `help.kind=review` 时，用 `forge_mission_advise` 提交 `{"op":"change-42-a","epoch":9,"seq":42,"text":"请按旧版输入复测边界值"}`。用刚查到的 `epoch`、`help.seq` 和新操作号替换示例值。成功后会使用一次剩余返工，原工作重新封存并复核。
- `help.kind=lead` 时，用 `forge_mission_answer` 提交 `{"op":"input-b","epoch":8,"text":"使用旧版输入"}`。替换决定版和操作号，不扣返工。
- 自己的交付仍用 `forge_mission_submit`。首次提交后重新查询，不能沿用提交前的决定版。`forge_mission_post` 可说明稍后处理。两种操作均不能消除求助。若答复回执丢失，先查状态，仅用相同操作号和原参数重试。凭证、决定版或主控已变时，重新核对权限和待办。

详见[主动求助操作与离线演练](../自主工作使用说明.md#处理主动求助)。

若 `help.blocker` 指出某项工作结果未知，须由本机核查该工作并记录结论。问题仍可查，暂时不能答复。通知器此时不登记或发送决定提醒，核查后即使决定版没变，同一问题也可在实际能答复时提醒一次。

负责人派发后中断时，先查 `forge_mission_status`。若 `lead.status=unknown` 或 `lead.execution=unconfirmed`，请本机操作者按[负责人核查步骤](../自主工作使用说明.md#稍后查收和冲突处理)确认是否开工和是否已停止。只登记派发、没有回执或目录内容未变都不足以作决定。无法确认就保持停止。你仍可在原对话处理其他工作，无须移交主控。

本机确认后重查状态和新决定版。若 `lead.status=stopped` 且 `execution=not_started`，须恢复开工前的成果，未换版时原答复会随明确退修一同交给负责人。若为 `started`，保留本轮实际成果，明确写出下一步要求。核查不派工、不扣次。遇到文件计量阻塞时先按下段办理。若有求助则按最新 `help` 作答。没有待答问题且仍为 `blocked`、有剩余预算时，核对当前附件，用最新 `epoch` 和新操作号调用 `forge_mission_rework`，使用一次返工。旧决定版不会生效。

若 `help.blocker.status` 或 `reworkBlocker.status` 为 `files.unavailable`，本轮收尾计量失败。请本机操作者按[核查副本步骤](../自主工作使用说明.md#稍后查收和冲突处理)对照可信证据，用 `check-copy` 查验，确认无误后才用 `confirm-copy` 记录结论。恢复可读、留言和交付都不能解除这个阻塞。核查不会代答、退修或切换主控。忙完后在原对话重查 `forge_mission_status`，用核查后的新决定版和新操作号处理原问题。没有独立依据时保持停止。

若 `questionStop` 有内容，提问已超限。核对 `phase=blocked`、`needsAnswer=false`、`reworkBlocker` 为空、停止原因、`submission`、`checks` 和剩余预算。决定继续且仍有返工次数时，直接调用 `forge_mission_rework`，例如 `{"epoch":12,"op":"repair-12-a","text":"保留原附件，补测旧格式"}`。换成当前决定版、新操作号和实际决定。出现新超限事项时要重新核对并作决定。退修用一次预算，不增加提问机会。答复或退修已绑定原附件的轮次在排队、执行或结果未知期间不能换版，暂停后也一样。

施工答复会核对已计量的独立成果和已有附件。核验失败时原问题仍在，请本机核查副本，恢复原件后重新查询再答。

若已受理，排队期间施工文件变化会在发送指令前停止。自主返工、追加返工、整合交付或协查结果也核对上轮成果。用 `forge_mission_status` 查 `lead.status`、`lead.error`、`submission.version` 和预算。重放旧操作只取回原回执。请本机对照可信记录恢复原成果，无法核清时保持停止。

恢复后若为 `blocked`、`failed` 且仍有预算，核对当前附件后用新操作号和最新决定版调用 `forge_mission_rework`。未换版时，此前未发出的决定仍会随本次退修送到负责人的 `controllerAnswer.previous`，以本次说明为准。已换版则须写清新附件下的决定。换版和退修各用一次返工，换版无法跳过施工副本核验。

## 送达和异常

- 每 15 秒左右查询一次当前状态。发信前再确认编号、版本和状态。出现短暂过渡、App 关闭或进程离线时可能漏掉中间状态。Forge 看板仍是核对依据。不能把该通道当成紧急停止信号。
- 本机 SQLite 按委托绑定收件人和凭证指纹。可答复的求助在同一账本按 `help.id` 只主动尝试一次，暂停再恢复、首次提交材料或重启不重复提醒。`--pending` 对这类记录显示 `request` 和提问序号，提醒正文中的 `v` 仍为发送前的决定版。其他状态按同一决定版和状态去重。调用前先持久登记 `pending`。命令成功只说明发送程序接受了请求，标记为 `accepted`。异常、退出或超时保留 `pending`，重新启动也不会自动重发。核对桌面对话和当前委托后，人工决定是否需补充说明。
- 在安装目录执行以下命令，只读列出结果不明的尝试，无需凭证，也不会发信。没有输出表示没有此类记录。若通知器尚未初始化，则没有可查的账本。

```powershell
python -I -B .\antigravity\notify.py --mission $mission --pending
.\forge.exe mission status $mission
```

- 更换收件人或凭证前，先在反重力暂停通知并停用相关 MCP。若需要收回旧授权，执行 `.\forge.exe mission revoke $mission`。此操作会把主导权交回本机并暂停未完成的委托。不要仅为关闭通知而撤权。旧凭证失效或本地绑定不匹配会停止发送，但无法追回已经提交的消息。受限凭证不能自动转投另一会话。
- 需要重新配对时，先核对待办，在停用两个进程后，单独归档该委托的 `.sqlite` 与加密 `.dpapi` 文件，保留旧记录，再确认当前委托仍允许外部接入。重新配对会建立新账本，当前状态可能再提醒一次。

## 本版验证范围

求助通知可在隔离副本根目录运行 `python -B .\next-forge\tests\notify_help.py`。受管模拟包含原有通知用例和新增的等待、决定版变化、同一问题重启去重、超时与权限检查，记录写入 `target`，不会调用真实反重力。

上一轮已在本机 App 的新测试对话实测官方接口能在忙时追加工作、空闲时唤醒。**本配件只做了离线模拟和 PowerShell 语法检查。** 从 sui 根目录用 `python -B .\next-forge\qa\mission_notify.py` 运行受管模拟，覆盖固定消息、权限失效、发送前版本变化、重复轮询、失败和超时后重启去重。未真实启用这个配件，未向任何对话发送消息，未验证本机实际配对、启动器与新凭证下的端到端送达。

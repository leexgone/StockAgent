# 0034 · 消费子智能体：默认开启的委派能力，委派面收窄为只读

- **状态**：接受
- **日期**：2026-12-20
- **决策者**：主人拍板（「子木也需要支持子智能体能力，默认开启，可以配置关闭」），Claude 协作设计与实现
- **关联**：robit `docs/robit-rfc-subagent.md`（框架侧设计件）、`backend/Cargo.toml` 0.17.0 版本注记、ADR-0012 / 0013（写账本纪律）、ADR-0014（标准工具面与无沙箱）、ADR-0024 / 0025（模型可见面纪律）、ADR-0011（通知帧不落档）、ADR-0022（对照：那一批选了「已发布不消费」）、`07` R25（本项新登记的框架侧诉求）、`07` C13（Web 确认闸同族缺口）

## 背景

robit 0.17.0（2026-12-20 发版）落地子智能体：主智能体可把**自包含的子任务**派给后台运行的子 Agent（`subagent` 派发 / `subagent_status` 查看 / `subagent_wait` 等待 / `subagent_kill` 终止），子在独立上下文里跑完，报告经既有的异步任务通路回灌主会话；子的进展以新事件 `AgentEvent::SubagentUpdate` 冒泡（自带 `parent_tool_call_id` 归属键），Web 侧对应新帧 `subagent_update`，确认帧加可选 `origin`（区分「父在问」与「子在问」）。框架侧还把 `ToolRegistry` 的 `Box<dyn Tool>` 换成 `Arc`，为的是**镜像**父的工具面给子（RFC C10）——不克隆实例、不重建注册表，宿主追加的领域工具自然随分身继承。缺省方向是**开**（robit D4，与 `[app.schedule]` 的缺省假刻意相反）。

对子木来说这不是「白捡一个功能」。框架给子的能力面是**父的完整镜像**（只减六族：孙智能体 / 长期记忆 / 会话检索 / 计划任务 / `send_file` / 生图），也就是**含 write / edit / bash 与子木全部 16 件领域工具**。三条既有纪律当场撞上：

1. **ADR-0012 的记账纪律在子那一端无法成立**——写账本五件的前提是「数字来自用户明示、先试算复述、落账后宣读收据」，而子**看不到这段对话**、不能问用户任何问题（robit 的 `subagent.md` 明写「the user will not answer you」）。把 `record_trade` 交给子，等于开了一条不需要用户明示就能改账本的旁路。
2. **子没有子木的人格**——`build_child`（robit `subagent.rs:1459`）用框架内置的 `SUBAGENT_SYSTEM_PROMPT` 走 `custom_prompt`，**绕过 `AGENTS.md` 与宿主人格**（框架 D5 的有意设计）。ADR-0014 的「工具无沙箱、纪律是唯一软约束」在子那一端拿不到那套纪律：禁读 `.env`、不碰程序自身数据、破坏性操作须主人明示——一条都不在子的系统提示词里。
3. **ADR-0025 的「模型可见面零服务信息」同样覆盖不到子**——子照样持有 `market_status` 等工具，但其人格不是我们入库评审过的那份。

另一面是实打实的收益：行情核验、多标的横向对比、长日志/大表格的事后统计，这类「要读很多才能回答」的活儿中间产物不该留在主上下文里，正是子智能体的设计目标（RFC §5）；三路 IM 与 Web 会话都已具备异步回灌通路（0.9.0 的 `AsyncToolCompleted` + 0.10/0.14 的回合反馈），不需要新机制。

## 决定

1. **D1 · 全家升 0.17.0 并同批消费，缺省开启随库，配置单点可关**。不走 ADR-0022 那种「已发布不消费、另案拍板」：本批主人已明示要这个能力，且「关闭」与「开启」的代码成本相同——差别只在 `[app.subagent] enabled` 一个键。开关**三入口同源**：三路 IM 由 `ChatbotManager::spawn_session_agent` 按各自 `load_config` 的同一节自动接线（robit 内部，宿主零代码）；Web 桥与 CLI 由 `AgentCore::subagent_context()` 显式接线，该构造点先经 `robit_ai::config::resolve_subagent_enabled` 判定——**不手抄 `unwrap_or(true)`**，缺省方向归 robit，抄一份迟早和上游漂移（同 0.9.0 `max_steps` 三处同源的教训）。
2. **D2 · 委派面收窄为只读七件，裁剪落在注册表层**。装配线在领域件之后用同名装饰件 `ReadOnlyDelegation` 顶替 `subagent`：转发派发与确认姿态不变，只把交给子的 `SubAgentContext.parent_tools` 换成七件查询工具的镜像（`market_status` / `get_quote` / `get_holdings` / `simulate_trade` / `get_trades` / `calc_diagnosis` / `get_watchlist`）。三个具体取舍：
   - **为什么裁剪而不是照框架原样继承**：上面背景 1/2 两条。写账本与自选变更要的是「用户明示 + 复述 + 收据」这条链，链的入口在主智能体与用户的对话里，不在子的产出里；文件与 shell 要的是子木人格的禁凭据纪律，子拿不到那份人格。
   - **为什么是 registry 剔除而不是扣运行期句柄**：robit RFC §5.3 说清了——只让句柄缺席，工具照样出现在发给模型的 schema 里，模型「看得见、必失败」，白烧 token 还会重试。剔除之后子的模型可见面就是干净的七件。
   - **为什么用同名顶替而不是自建 `SubAgentContext`**：派发的并发令牌（每会话一份 `SubAgentGroup`）、取消句柄、超时、完成回灌全在框架里，自建等于复刻一套运行时并接上两条会漂移的真相。装饰件只改**镜像源**这一个输入，其余交回框架；`CHILD_TOOLS` 单源在 `assembly.rs`，与工具描述里那句「In this host children are read-only」同处一地，改一处不会漏另一处。
   - 顶替带来的第三处收益：Web 与三路 IM 共用同一个 `Arc<ToolRegistry>`，所以**四端裁剪口径天然一致**（子木既有事实「能力面渠道无关、嘴不同手相同」，ADR-0011），不需要按通道重建注册表。
3. **D3 · 事件面按穷举 match 补臂，但 Web 档案不入库、前端只作在线通知**。`zimu-agent-cli` 加 `AgentEvent::SubagentUpdate => {}` 空臂（里程碑不是主回合正文，拼进 stdout 会把子的话混进父的回答）；`chat_record.rs` 把 `WebEvent::SubagentUpdate` 归进**不入库组**（与 `SkillTriggered` / `ScheduledTaskFired` / `ContextInfo` 同批，ADR-0011「thinking 与通知两处都不入档」）——它是过程信号，报告本身经异步回灌进 history，落两次等于把陈旧中间态存进档案。前端 `src/lib/subagent.ts` 把框架的六个英文相位译成中文、渲染成一行通知，**未知相位原样透传**（静默回落成某个已知标签就是说谎），并配 vitest 钉住映射表。
4. **D4 · 人格加一条委派纪律，位置在 `agent.md` 而不是技能模板**。这条与 ADR-0024「未来对模型的行为调整一律经 SKILL.md 引入，人格只留安全底线」不冲突：写的是**能力边界与授权边界**（子只有查询件、要落账改文件得主智能体自己做、子不面向用户、报告须核验后采信），任何技能都得在这条边界内运作，属于底线不是调优。措辞避开 `MODEL_SURFACE_BANNED` 禁词单源扫描（不点名库文件、端点、地址、环境变量）。
5. **D5 · 框架侧普适诉求登记 `07` R25，不在子木侧做补丁**。robit 注入父提示词的 `## Subagents` 段是按「子继承父的完整能力面」撰写的（含「children can modify files with your same permissions」），宿主把子裁剪成只读之后，**提示词说的与模型实际能派出的不一致**；框架没有覆写该段的钩子（`with_subagent` 无条件追加）。这是所有裁剪委派面的宿主共同的形状，修法（段落可覆写 / 从 registry 实际能力生成）归 robit 拍板。子木侧只补测试留证据（`delegated_run_only_exposes_read_only_tools_and_returns_report`：起本机 mock 模型，断言子那次请求的 `tools[]` 恰为七件、报告确实经异步通道回灌）。同族另一条如实记：Web 的确认槽位上游已改成按 `tool_call_id` 索引的并发 map，**本仓前端仍是单格 `pending`**——`auto_approve = true` 下这条路不走，重开确认前须先补（与 `07` C13 一并处理）。
6. **D6 · 连带项三条**。① `deploy/config.example.toml` 新增 `[app.subagent]` 节（`enabled = true` + `max_parallel` / `timeout_secs` / `dump_transcripts` 注释，含「这个 0 = 未配置、那个 0 = 不限」的反直觉对照）；**既有 NAS 卷的 config 播种永不覆盖**，升级即默认开启——要关得手工改卷内文件再重启，这条写进 `docs/08` §6。② `server.Dockerfile` 的登录 CLI 随 lib 同步 0.17.0：0.14.0→0.17.0 之间 `login.rs` / `state.rs` 无格式变化 ⇒ **卷内 `wechat-state.json` 无需重扫**。③ 0.16.0 起 robit 全仓 edition 2024 + `rust-version = 1.91`，改的是构建门槛不是 API（本地 rustc 1.100、CI 走 stable）；0.15.0 起提示词查找 `AGENTS.md` 优先、旧名 `agent.md` 仍兼容——本批**不改名**，但新增一条运维纪律：同一目录若放 `AGENTS.md` 会压过 `agent.md`，别让人格文件出现第二份。

## 后果

- **正面**：多标的核验、长日志与对账单统计、需要读很多文件才能回答的问题，可以派给后台的子去做，中间产物不占主上下文；同一轮可并行派多个（每会话缺省 4 个在途）。三入口一口径、一个开关，Web 与 IM 都能看见子的进展行。
- **负面与边界**：
  - **委派只能派只读活儿**。需要落账、改自选、读写文件、跑命令的协作只能由主智能体串行自己做——这是有意接受的代价，不是待修的缺陷。要放宽就动 `CHILD_TOOLS` 一处（见下）。
  - 父的 `## Subagents` 提示词段仍宣称子能写文件（R25）。实际能力由 registry 兜住，所以后果是「模型可能派一个注定做不成写活的子」，不是越权。
  - 子的里程碑**不入会话档案**：刷新页面后只剩主线程文本与那条 `subagent` 工具卡，过程行不回看（与思考段同一取舍）。
  - `subagent_wait` 会冻结当前回合（上游文档明写：等待期间用户的下一条消息与其他后台完成都排在后面）。人格里没有禁止使用它，但提示词与工具描述都在引导「派发后收尾回合」——这条路归框架口径，子木不另立规矩。
  - 现网 NAS 升级即生效（缺省开），无人值守的计划任务回合因此**具备了派子能力**：ADR-0022「自主回合不扩张授权」的口径由 D2 的只读裁剪结构性兜住——自主回合里子也拿不到写工具。
- **要改回来得动哪里**：
  - 放宽只读面 = 改 `backend/crates/zimu-agent/src/assembly.rs` 的 `CHILD_TOOLS` 单源（同一处记得同步那条工具描述句与 `tests/tools.rs` 里那纸七件断言）；但背景 1/2 两条纪律约束不会因此消失，动它得连带重议 ADR-0012/0014 在子那一端的成立方式。
  - 彻底停用（零代码）= 卷内 config `[app.subagent] enabled = false` 重启：四件不注册、会话不挂上下文、提示词段不再追加、Web 与 IM 的模型可见面同时干净。
  - **只删接线不删配置是错的**：删掉 `subagent_context()` 调用而配置仍判开，会得到「工具在册但句柄缺席 → 每次调用报 not enabled」的形态，正是 RFC §5.3 点名要避免的样子。要退回不消费，两侧一起动。

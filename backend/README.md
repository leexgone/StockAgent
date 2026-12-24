# backend · 子木 Rust 服务

ADR-0005 定案：axum REST + SSE 托管 React SPA，内网部署，默认不开公网入站。
当前包含：`zimu-server`（主服务：`/api/health` + `frontend/dist` 静态托管 +
Agent SSE 会话 + 持仓录入 API + 行情 API + 预警/快照 API + OpenAPI 契约，
P2-T3/P4-T1/P4-T4/P4-T5/P4-T7；P2-T5 起桥体消费 robit `robit-web` crate；bin 侧
启动调度与预警引擎）、`zimu-agent`（P4-T6/T7 agent 应用层：领域工具 16 件（含 ADR-0012/0013 写账本五件、P7-T10 诊断取数 calc_diagnosis、ADR-0025 自选三件 get/add/remove_watchlist；ADR-0024 起纪律出链，calc_discipline 退役）+ robit 标准工具面（ADR-0014，确认关闭自动执行）+
Skill 模板加载 + 与 HTTP API 共用的刷新链服务 + 调度预警引擎 `scheduler`，
server 与 CLI 共同消费）、`zimu-agent-cli`（Agent 调试 REPL：P2-T2 spike 起，
P4-T6 换装与 server 相同的领域工具面与 Skill）、`zimu-domain`（P3-T3 领域纯函数库：
`docs/03` 全部数字口径的 Rust 实现，含 P4-T6 打分模块 `advice` 与 P4-T7 预警
判定 `alert`，`cargo test -p zimu-domain` 跑 `fixtures/golden/` 黄金向量）、
`zimu-store`（P4-T1/T2 存储层：SQLite schema + 迁移 + 录入事务 + 建议/预警/
快照/推送日志读写，校验复用 zimu-domain，`cargo test -p zimu-store`）与
`zimu-market`（P4-T4 行情适配器：datafetch sidecar 的**唯一消费入口**——类型化
契约、降级三分类、市场时钟、当日 bar 合成、行业映射缓存 `SectorMapCache`（P7-T6），
`cargo test -p zimu-market`）。

## 运行 zimu-server

生产形态（单服务单端口，前端构建产物由后端托管）：

```powershell
cd ..\frontend
npm install          # 首次
npm run build        # 产出 frontend/dist
cd ..\backend
cargo run -p zimu-server   # → http://127.0.0.1:8080
```

开发形态（前端热更新，两个进程）：

```powershell
cargo run -p zimu-server               # 后端 :8080
cd ..\frontend; npm run dev            # 前端 :5173，/api 已反代到 :8080
```

浏览器访问 `http://127.0.0.1:5173`（开发）或 `http://127.0.0.1:8080`（生产形态）。
workspace 里有多个 bin，`cargo run` 必须带 `-p` 指明。

停止服务：控制台按 **Ctrl+C** 即优雅关闭——先中止预警调度器，再逐通道停 IM
supervisor（QQ/微信/飞书，notify + 等退出 + WAL flush），最后断开全部 SSE 长连接，
等在途请求完成后退出（数据库连接与 Agent 会话随进程释放）。

## 会话端点（P2-T3 SSE 桥）

Agent 随服务启动装配（装配线在 `zimu_agent::assembly::AgentCore`——Web 桥、
QQ/微信/飞书通道与 zimu-agent-cli 共享同一 `LlmClient`/`ToolRegistry`/`SkillRegistry`
三 Arc，ADR-0011/T1；`CliFrontend` 换成 robit-web 的 `WebFrontend`：`WebEvent`
broadcast 扇出 + 单槽位确认，P2-T5 起由 robit 提供）。宿主侧只剩 axum 接线
（SSE 编码、`connected` 首帧——P4-T6 起含 `skills` 键、POST → `WebBridge` 路由，
见 `main.rs`）与桥接线（`agent_bridge.rs`）；工具面与 Skill 模板在 `zimu-agent`
crate（见下节）。找不到 robit 配置时服务照常起、静态首页可用，仅 `/api/chat*`
降级 503。会话真值在服务端（T3/T4）：用户消息**先落 `chat_messages` 再注入**、
事件流经 recorder 状态机归档（thinking 不入档）、启动时 `Agent::with_history`
复活回灌；`GET /api/chat/history` + `POST /api/chat/reset` 进契约。边界更新：
Web 通道仍是单会话（多 Web 会话不是本轮义务），IM 通道按 chat_id 独立会话。
例外一条（ADR-0030）：`/context` 命令**不落档案**——Agent 自己吞掉它、不产 assistant 行，
落库只会留永久孤行并在复活时被当成主人说的话回灌；判定与 Agent 拦截集合逐字对齐
（大小写敏感、带附件不跳过；`/stop` 等 Manager 层命令 Web 桥没有拦截、照普通消息落档）。

Web 文件上传（ADR-0015）：`POST /api/chat` 走 multipart/form-data，`chat_upload.rs`
流式落盘 `working_dir/media/`（与 QQ 同根；消毒文件名 + 防覆盖 `-1/-2` 后缀 +
`[app.context] max_media_bytes` 缺省 20MB 守卫，超限 413 删半截），经
`AgentBridge::submit_user_input` 注入——档案存「原文 + 标注行」、模型收原文 +
attachments（**robit 零改动**：图像本地优先 vision、非图像路径标注由标准工具
read/bash 自动解析，ADR-0014）。落盘卫生规则复刻 robit-agent media.rs 私有 fn
（R12 诉求上游公开）；axum 因此启用 `multipart` feature。

QQ IM 通道（P7-T2/T5，ADR-0011）：`[zimu.channels].qq = true` 时 zimu-server 内
挂 `ChatbotManager<BoundOnly<QqPlatformAdapter>>`（robit-chatbot 库面消费，版本真值在
`Cargo.toml`；
robit-qq 二进制不复用）——缺省停用 fail-closed；入站过绑定白名单（`channel_bindings`
表，未绑定静默丢弃 + 日志留 chat_id），出站推送（T6：预警 + 15:05 净值摘要，
文案过 QQ markdown 清洗、逐目标 push_log）；重连归 adapter 内置 supervisor，
宿主循环只兜残余退出。health 透出 `qq_online`。

微信 IM 通道（P6-T2，ADR-0017 / C4 关闭）：`[zimu.channels].wechat = true` 时挂
`ChatbotManager<BoundOnly<WechatPlatformAdapter>>`（robit-wechat 库面消费，版本真值在
`Cargo.toml`；协议层 weixin-agent 已 in-crate vendored，子木不再见到该 crate）——
微信官方 **iLink AI Bot**（1:1 私聊，chat_id 恒 `private:{ilink_user_id}`；出站
长轮询**无需公网回调**）。与 QQ 同 working_dir 共 robit.db，会话按
`(chat_id, source, namespace)` 隔离（R8④ 收口，不拆目录——人格/记忆跨通道同源）；
入站过同一绑定白名单（装饰器零改动换词汇；**待绑定观察队列** D3 补记：未绑定
来消息丢弃时自动入列，`GET /api/channel_bindings/pending` 透出、绑定卡一键绑定，
绑定成功即移除——观察自动化、授权仍人工，内存态重启清零），出站推送共用 **caps 参数化链**
（`channel_push.rs`：通道词汇 = `T::platform_name()`、清洗 = `T::capabilities()`，
**全文透传不自截**——长度守卫归 robit adapter（ADR-0020，微信 ≤3 段分段 / QQ 单条截断+省略号 / 飞书整卡原地编辑 + 续卡，逐通道口径见 `docs/03` §12）；
复合 pusher 逐通道顺序 OR，`SchedulerCore` 签名不动）；
**忙碌状态信号（typing）**随 robit 0.10.0 落地并由 `BoundOnly` 转发出站（ADR-0032）——
微信端回合进行中显示「正在输入」，10s 自动续亮、回复/取消即灭、drain 硬 abort 由
manager 代灭；关闭 = 卷内 `[channels.wechat_bot] typing = false` 重启生效
（播种永不覆盖，docs/08 §6）。**飞书端自 robit 0.14.0 吃到同一个钩子**：该平台没有
typing 端点，`set_typing` 渲染成触发本轮那条消息上的一枚**表情回复**（回合开始加、
回合结束按返回的 `reaction_id` 撤；缺省 600s TTL 兜底，硬 kill 可能残留），不占出站
额度、零新增权限（`07` R24 / ADR-0033 补记三）——本仓**零接线代码即亮**，靠的就是
`BoundOnly` 那两条 typing 转发，关闭 = 卷内 `[channels.feishu_bot] typing = false`。
QQ 不受影响（`supports_typing = false`）。
health 透出三通道 `qq_online`/`wechat_online`/`feishu_online` 与对应 `*_enabled`（启动开关
快照，界面只读区分「未启用」与「离线」，拍板⑤⑥；`feishu_online` 语义 = 链路已起，
不等于握手完成，ADR-0033 D4）。

**登录 = 部署侧 CLI 扫码（停服约定，硬需求）**：

```powershell
# 先停 zimu-server——WechatState::save 非原子整文件覆盖且运行中无互斥，
# 健康期并发登录写入的新 token 会被 adapter 旧内存快照覆盖（ADR-0017 D3 / R13④）
cargo install robit-wechat --version 0.10.0   # 或 robit 仓 cargo run -p robit-wechat -- login
robit-wechat -w e:\Github\StockAgent\backend login   # 终端二维码 + 配对码，一次性换长期 token
# 0.3.1 起 login 支持 Ctrl+C 取消（不写半成品 state 文件）
# 产物 backend/.robit/wechat-state.json（含 bot_token 凭据，已被 **/.robit/* gitignore
# 覆盖，**勿加豁免**）；再翻 config.toml [zimu.channels] wechat = true → 起服
```

**token 失效（errcode -14）是终态**：无自动重登录。supervisor 停止快速重建
（同 token 重建无意义），error 日志给重扫指引，转 **60s 低频只读探测**
（重解析 `WechatConfig::from_config` 比对 bot_token）——变化即自动重建
（重扫后 ≤60s 零接触恢复；失效态 adapter 静默无 state 写，**不停服重扫安全**）。
局限如实记：同值重登录 / config override 未更新不可检测。凭据闸门：
`[channels.wechat_bot].bot_token` override 含 `${` 残留 → 拒绝并退避（state
文件来的扫码 token 不会含占位符）。robit 缺口批见 `docs/07` R13（入站媒体绕过
`max_media_bytes` 守卫 / silk 语音不可消费 / Image MIME 恒 jpeg / state 非原子），
子木零绕过（白名单限缩风险面 + 停服约定承接）。

飞书 IM 通道（P7-T29，ADR-0033 / `docs/07` R23）：`[zimu.channels].feishu = true` 时挂
`ChatbotManager<BoundOnly<FeishuPlatformAdapter>>`（robit-feishu 库面消费，版本真值在
`Cargo.toml`；它的独立 bin 没有 `login` 子命令，也不复用）。**三 manager 同 working_dir** 共
robit.db，会话按 `(source="feishu", namespace, chat_id)` 隔离——人格/技能/记忆/`media/` 与
QQ/微信同源（ADR-0017 D2 同形，绑定表与推送链零迁移）；入站过**同一个 `BoundOnly`**
（`channel = "feishu"`），待绑定观察队列同享。会话键前缀即寻址：单聊 `user:{open_id}`、
群聊 `chat:{chat_id}`；**群聊首发不放行绑定**（`docs/07` C26 / ADR-0033 D6，后端 `kind` 词汇
仍向前兼容不拒 `feishu+group`，契约测试零动）。

**入站 = 长连接事件模式**，无公网入站：3s ack 与 `event_id` 幂等去重都在 adapter 内
（同步 handler 立即回 ack + 投无界队列，刻意零背压——丢 = 已 ACK），宿主侧零代码。
**生命周期两层，职责不同别混**：adapter 自带 supervisor 重连（退避 2s→60s；服务端
`ReconnectCount` 耗尽的 `Unreachable` 已被框架按可重试接手）；`feishu_channel.rs` 的宿主循环
只兜残余退出路径——**1s→30s 退避重建**，外加一条终态腿：`manager.run` 返回 `Ok` 且 stop
未置位时查 `adapter.supervisor_fatal()`，为真 = 长连接被**永久拒绝**（凭据/权限/应用停用）
⇒ **停止重建** + error 指引人工改配置后重启（同凭据重建必然同样被拒），**不配**微信那型
60s 只读探测腿（ADR-0033 D4：fatal 的成因是配置或权限，NAS 上「改完重启」是部署常态）。

**凭据形态与三道闸门**：`[channels.feishu_bot]` 的 `app_id` / `app_secret`（整串
`${ZIMU_FEISHU_APP_ID/…}` 占位，容器 = 根 `.env`）——**无扫码、无 state 文件**，租户 token
由框架缓存并提前自刷新，故 ADR-0017 D3 停服约定与 D4 探测恢复在这条通道上都不存在。
闸门：开关未启用根本不 spawn → `app_id`/`app_secret`/`domain` 任一残留 `${` 拒连退避
（`credential_gate`，点名字段但不回显取值）→ 入站照旧过绑定白名单。启动 INFO 打 `app_id`
+ `app_secret_fp`（FNV-1a 六位短指纹，非密码学，`app_secret` 本体永不入日志）+ 出站预算
生效值，让「两个环境是不是同一份凭据」当场可辨（`docs/07` C23⑤ 第二半在飞书侧先落）；
**同 `app_id` 单实例是运维纪律不是代码闸门**（`DirectoryLock` 在 robit 自己的 bin、库层
`connect()` 不持锁，嵌入消费没有进程间互斥，docs/08 §2）。出站面：主动推送**无会话新鲜度
窗口**，`NotReady` 族的处置文案按平台分流（`channel_push.rs` 的 NotReady 分支，ADR-0033 D10）；
长度与续卡守卫归 robit（`docs/03` §12）。health 透出 `feishu_online` + `feishu_enabled`
（启动开关快照，口径同 `wechat_*`）。

| 端点 | 说明 |
|---|---|
| `GET /api/chat/stream` | SSE 事件流：首帧 `connected`，随后 `text_delta` / `thinking_delta` / `tool_call` / `tool_result` / `skill_triggered` / `async_tool_completed` / `context_info`（`/context` 自省报告，ADR-0030：宿主就地渲染且不写会话档案）/ `confirm_request` / `turn_complete` / `error`（形状见 `agent_bridge.rs` 的 `SseEvent`） |
| `POST /api/chat` | multipart/form-data（`text` 字段可空 + `files` 文件字段多选）→ 202，回复经 SSE 流出；附件落盘 media/ 注入 Agent（ADR-0015），超限 413 |
| `POST /api/chat/confirm` | `{"tool_call_id":"…","approved":true}` 回填工具确认 |
| `POST /api/chat/cancel` | 取消进行中的回合（`Agent::turn_cancel()` 句柄，ADR-0031）：202 已停止 / 409 当前没有进行中的回合 / 503 Agent 未退出——按实际结果分档，不再无脑承诺「已取消」；同时发 `FrontendMessage::Cancel` 停异步长跑任务。如实边界：正在执行的那批工具会跑完 |

「智能问答」视图的会话面板（`frontend/src/components/ChatPanel.tsx`，工作台首页点
侧栏「智能问答 / 问一句」或对应入口卡进入，P2-T4 起）即消费这组端点；
它是 spike 级 UI，正式 chat 屏 P5 按 `design/chat.html` 重做。

curl 冒烟——**Windows 终端里中文 payload 必须走 UTF-8 文件**，内联会被编码搞坏
（服务端报 `invalid unicode code point`）：

```powershell
'请调用 get_holdings 工具报告持仓概况' | Out-File -Encoding utf8NoBOM msg.txt
curl.exe -sN http://127.0.0.1:8080/api/chat/stream   # 另开窗口看事件流
# 纯文本（multipart 仅 text 字段；< 从 UTF-8 文件读字段值，避免 Windows 内联编码问题）
curl.exe -s -X POST http://127.0.0.1:8080/api/chat -F "text=<msg.txt"
# 带附件（ADR-0015：text + files，落盘 media/ 后 Agent 自动解析）
curl.exe -s -X POST http://127.0.0.1:8080/api/chat -F "text=<msg.txt" -F "files=@positions.csv;type=text/csv"
```

## zimu-agent（P4-T6/T7 agent 应用层：领域工具 + Skill 模板 + 调度引擎）

server（SSE 会话）与 CLI（调试 REPL）共用的公共 crate——P2 期 echo 工具两处
重复的债在此收敛。边界：**数字口径只在 `zimu-domain`**，工具只做取数
（zimu-store / zimu-market）→ 调领域函数 → 组装 JSON；行情只经 `zimu-market`
（sidecar 唯一消费入口）；**写账本五件（ADR-0012/0013）**：`record_trade`（成交
录入，与界面录入同一 store 事务，note 自动追加来源标记）/ `adjust_cash`
（现金绝对值校正）/ `get_trades`（流水只读）/ `upsert_holding`（持仓快照校正，
整行覆盖 + holding_edits 留痕 + 三不动，03 §13）/ `remove_holding`（删行，流水
保留、删除前对话内两步确认）——自动落账 + 读回纪律（数字必来自用户明示、先试算
后落账并宣读收据、流水只增不改错账冲正、整行覆盖先读后改）；系统不对接交易系统，
「永不代下单」是表述纪律。`simulate_trade` 仍只试算不落库。

| 工具 | 性质 | 说明 |
|---|---|---|
| `market_status` | 只读 | 市场时钟（03 §9）+ sidecar 在线 + 日历可用性；永不失败 |
| `get_quote` | 只读 | 实时行 + 按 03 §2 拼装 `limit_up/limit_down`（domain price_limit）；裸代码查持仓 mkt，非持仓必须带 sh/sz 前缀（B7） |
| `get_holdings` | 只读 | 组合全景（store.portfolio → recalc）；ADR-0024 起返回不携带纪律块 |
| `simulate_trade` | 只读 | 试算（费用/摊薄/整手/涨跌停拦截，03 §1–§4），不落库 |
| `refresh_quotes` | 写行情字段 + 补空串行业 | 与 `POST /api/market/refresh` **同一条链**（`service::refresh_portfolio`，P4-T6 抽取；行业补全 P7-T6/ADR-0016，契约 wire 零变化） |
| `calc_advice` | 写 advice_history 数字列 | `zimu-domain::advice::score_advice`（03 §10 生产口径）出数 → 数字列直接留档（B9：`generated_at` + `data_version=adv-v1\|k=…\|q=…`；`discipline_refs` 列为 v5 化石列，ADR-0024 起新行恒空）→ 返回 advice_id 与全部数字；**结论纯得分链，纪律零参与**（ADR-0024，取代 ADR-0023 参考线口径）；日线拿不到**拒绝出该条**；**支持批量**（ADR-0029）：`code` 或 `codes[]`≤10，一只一行、各有独立 advice_id，行情合并一次请求 + 日线逐标串行，逐条独立不连坐，同标（裸码/前缀）折叠 |
| `finalize_advice` | 写 advice_history 文案列 | 模型文案只回填 reason/risks（risks 至少一条，03 §10）——**数字不经模型转写**（ADR-0007 结构性保证）；**支持批量**（ADR-0029）：单条 `advice_id` 或 `items[]`≤10 整批回填（同 id 折叠取最后一条），某条不合规则只拒那一条 |
| `calc_diagnosis` | 只读 | 诊断报告取数（P7-T10）：equity_snapshots(250) → `bench::align_bench` 基准归一（03 §7）+ `perf` 四窗口（all/20/45/90 尾部截断）+ 最新快照原值 + 最近 5 条建议摘要；基准降级（sidecar 挂/窗口空/对齐失败）`bench.available=false` 不拒绝，净值样本 <2 诚实报错 |
| `send_file` | IM 出站 | 发本地文件/图片给用户（ADR-0017 D9，robit-chatbot SendFileTool）：平台扩展自守卫——QQ 真实 CDN 上传、微信 SDK send_media；Web/CLI 无平台扩展调用如实报错，无副作用 |
| `schedule_create` | 写任务库（仅 IM） | 创建提醒/周期任务（ADR-0022，robit 0.7.0 M1）：once/interval/cron 触发器、任务级 IANA 时区；主人明确要求才创建、创建后宣读回执；auto_approve 下直接执行 |
| `schedule_edit` | 写任务库（仅 IM） | 修改/暂停/恢复/删除任务（乐观并发令牌 `expected_updated_at`，冲突如实报错） |
| `schedule_list` | 只读（仅 IM） | 列当前会话归属的任务（状态过滤/分页，输出含并发令牌） |
| `schedule_view` | 只读（仅 IM） | 任务详情 + 最近 10 条执行审计（task_runs） |

计划任务四件随 `[app.schedule] enabled` 条件注册（缺省关；子木 config.example 缺省启用，ADR-0022），不受 `enabled_tools` 白名单影响（系统工具语义）；**仅 IM 通道有调度上下文**——Web/CLI 调用如实报不可用（robit 0.8.0 的 M2 Web 接线件不消费，ADR-0022 补记）。IM 直管命令 `/schedule [list|pause|resume|delete <id前缀>]`；口径见 docs/03 §12 计划任务小节。

Skill 系统模板在**仓库根 `skills/`**（robit SKILL.md 约定：YAML frontmatter +
Markdown 正文；`/触发词` 命中时正文以临时 system message 注入本轮），是
**产品文案资产**（内嵌 03 口径引用、免责边界、「文案数字必须原样取自工具
返回」硬规则），必须入库评审。**ADR-0021 起仓库 `skills/` 任播种源**：应用
初始化（AgentCore 装配）把系统技能播种进 `<workdir>/.robit/skills/`（robit
项目级技能目录约定），**加载单源 = 该目录**——缺则播种永不覆盖（粒度 = 技能
子目录，根目录已含用户技能时仍逐个补缺系统技能），用户可在该目录自增技能；
`.robit/` 整目录被 gitignore，用户技能不入库。`ZIMU_SKILLS_DIR` 覆盖播种源
（容器烘焙 `/app/skills`）：

| Skill | 触发 | 流程要点 |
|---|---|---|
| `post-market-review` 盘后复盘 | `/review` `/复盘` | market_status → refresh_quotes（失败降级库存值）→ get_holdings；四段输出 + 免责（ADR-0024 起纪律体检段改组合结构事实段） |
| `pre-market-watch` 盘前关注 | `/watch` `/盘前` | market_status → get_holdings → get_quote（涨跌停价只取工具返回）→ 关注点 |
| `generate-advice` 建议生成 | `/advice` `/建议 <代码>` | refresh_quotes → calc_advice（拿 results[] 每条的 advice_id + 全部数字；**多只一次给 `codes` ≤10**）→ 逐条三段式文案（结论/为什么/怎么做 + 失效条件）→ **finalize_advice 一次整批归档后才算完成**（v1.3.0 新增批量口径段，ADR-0029） |
| `diagnosis-report` 组合诊断报告（P7-T10） | `/diagnosis` `/诊断` | market_status → calc_diagnosis（净值 KPI 四窗 + 基准对齐降级不拒绝 + 最近建议摘要）→ get_holdings；六段输出 + 免责（ADR-0024 起纪律参考线段改集中度画像事实段）；与 /复盘 分工 = 区间体检 vs 当日归因；Web 诊断屏「生成诊断报告」深链 `/chat?q=/诊断&send=1` 同触发 |

```powershell
cargo test -p zimu-agent   # 19 项集成（全离线）——tools 10 项：黄金向量 av-bull-add 同款输入端到端
                           #（日线 24 根 + 当日 bar 实时合成 → score 73/conf 0.9/加仓 → 留档逐位一致）、
                           # 文案回填不动数字、risks 空被拒、B7 裸代码拒绝、限价与 domain 同源、
                           # sidecar 挂时 refresh 报错不写库 / market_status 不瘫、Skill 触发词唯一 + tools_required 已注册；
                           # scheduler 9 项见下节
```

注意：工具输出经 JSON 文本往返后与内存值可差 1 ulp（serde_json 浮点解析
fast path 的双舍入），测试比对与 03 附录同款按容差（1e-9），不做 Value 精确相等。

## 调度与预警引擎（P4-T7，03 §12）

`zimu-agent::scheduler`——**纯编排**，预警判定的数字口径全在
`zimu-domain::alert::eval_alerts`（8 类判定序：涨跌停/跌破成本/止损/止盈/
放量/强赎/临近到期，黄金向量 `alerts.json` 17 例），调度器只组装事实、去重、
落库。核心是 `SchedulerCore::tick(now)`——**时刻注入**，测试用模拟盘中直接
驱动（验收「模拟盘中可触发」），生产由 `run()` 薄壳每 60s 调一次
（`now_shanghai()`）。server 的 bin 侧启动（`main.rs`），`ZIMU_SCHEDULER_DISABLE=1`
停用；复盘触发经 `ReviewTrigger` 回调接 `WebBridge::send_user_text("/复盘")`——
本 crate 不依赖 robit-web，CLI/测试传 None。

一轮 tick 的行为（全部降级如实、不伪造）：

| 时机 | 动作 |
|---|---|
| 非交易日 | 空转，不打 sidecar（市场时钟 §9 判定） |
| 交易日 live（集合竞价/早盘/午盘） | 刷新链（`service::refresh_portfolio_detailed`，与 HTTP refresh 同链）→ 判定 → 同日 (code,type) 去重 → 落 `alerts`；**行情失败该轮不判定**（不用库存旧价）。自选（B13）：与持仓不重叠的自选代码另行合并一次 `quote`（**不回写库**）按无持仓形态判定，失败只降级自选侧 |
| 每交易日首轮 | `/cb_list` 一次（持仓**或自选**含转债时；重请求不进分钟级轮询）；持仓与自选各标的日线拉近 20 根量窗口缓存（同一缓存，当日失败 → 放量类今日不参与） |
| 交易日 ≥15:05 且当日无快照 | 最终刷新 → `equity_snapshots`（date 主键 upsert 幂等，数字 = recalc agg 原值不舍入）→ `/复盘` 注入会话 → `push_log` 留痕；刷新失败整链顺延（宁缺不写旧数）；重启后当日缺失自动补跑 |

stop/target_hi 取该标的**最近一条 `advice_history` 留档**（无留档 → 止损/止盈
类不参与）；限价按 §2 由 `price_limit` 拼装（数据层配置优先，未配置推断）。
**自选按「无持仓形态」判定**（03 §12，B13 定稿）：cost/stop/target_hi 一律
不喂 → 序 3/4/5 不参与（即便该标的恰有建议留档）；序 1/2/6/7/8 与持仓同款，
判定函数零差别——范围扩展全在编排层。持有中的代码重复进自选只按持仓形态判一次。

```powershell
cargo test -p zimu-agent --test scheduler   # 9 项（全离线，FakeApi + 注入时刻）：
    # 模拟 10:30 触发跌破成本+止损（判定序）并同日去重 / 非交易日与午休空转不打 sidecar /
    # sidecar 挂降级不判旧值且恢复后自愈 / 15:05 快照手算锚点 + 复盘回调恰一次 + push_log /
    # agent 缺席快照照写 ok=0 / 刷新失败快照顺延补跑 / cb 强赎+放量触发与日级缓存计数 /
    # 自选无持仓形态（跌停+放量触发、留档 stop 不喂、行情不回写、同日去重）/ 持仓重叠自选不双判
```

## 预警与净值快照 API（P4-T7）

内容由调度引擎判定落库，端点只读取与归档（`alerts_api.rs`，不生成不改写）：

| 端点 | 说明 |
|---|---|
| `GET /api/alerts?done=&limit=` | 预警列表，新在前；`done=true/false` 过滤归档态，缺省全部（默认 100，上限 500） |
| `POST /api/alerts/{id}/done` | 归档（done=1，不删行，重复归档幂等）；id 不存在 → 404 `no_alert` |
| `GET /api/equity_snapshots?limit=` | 净值快照，**date 升序**（净值曲线输入形态）；limit 取最近 N 条（默认 120，上限 500） |
| `GET /api/push_logs?limit=` | 推送/触发留痕，新在前（P5-T2 补读端点，B13）；`ok=1` 只表示请求已被受理（03 §12），index 时间线与 wechat 屏推送日志共用 |

## 建议留档 API（P5-T2）

`advice_history` 的读端点（`advice_api.rs`）；写入在 agent 工具链（P4-T6，ADR-0007——数字列 = 规则函数产出直接落库，reason/risks 由 `finalize_advice` 回填模型文案）：

| 端点 | 说明 |
|---|---|
| `GET /api/advice?code=&limit=` | 建议留档行，新在前（generated_at DESC）；`code` 缺省全部标的（默认 50，上限 500）；`reason` 空串 = 文案未回填，前端如实展示 |

## 自选 API（P5-T2，B13 定稿）

`watchlist` 表（schema v2 建表，**v6 起 `mkt` 取值域 = SH|SZ|BJ**，ADR-0027）的 CRUD（`watchlist_api.rs`）。自选 = 观察标的（非持仓，无 shares/cost）；预警判定范围已扩到自选（03 §12 无持仓形态，调度器分钟级拉行情**不回写本表**——展示价前端走 `/api/market/quote`）：

| 端点 | 说明 |
|---|---|
| `GET /api/watchlist` | 自选全量，加入时间序（added_at, code） |
| `POST /api/watchlist` | `{"code","name","mkt","kind","limit_pct"?,"sector"?,"note"?}` → 200 行。按 code **upsert 幂等**（重复添加 = 更新元信息/备注，added_at 保留首次值）；市场码非法/名称空 → 400 `bad_input`（B7 显式 mkt） |
| `DELETE /api/watchlist/{code}` | 移除，返回被移除行；不存在 → 404 `no_watchlist_item`。只动自选表——持仓、预警历史与留档不受影响 |

**智能体半边（ADR-0025，2026-11-30）**：同一张表另有对话入口——`zimu-agent` 领域工具 `get_watchlist` / `add_watchlist` / `remove_watchlist`（`tools/watchlist.rs`）经**同一 store 方法**读写，零新增端点、零契约变更。写侧**支持批量**（`items[]` / `codes[]`，单批 ≤20 按去重后计，`code` 与 `items` 混给拒绝；逐条独立不连坐、缺名称/类型的标的合并一次行情请求、返回 `results[]` 逐条回执；**批内同标的折叠**——同码重复给合并为一条、后给字段覆盖先给、只落库一次，`codes` 去重免假失败）。两处语义差异按 03 §12 成文：界面整行覆盖，工具层**读-合并-写**（未提供的字段保留原值，防 `limit_pct`/`sector` 被顺手清零 → 该标的涨跌停判定无声降级）；`mkt` 永不猜（前缀形态或显式字段，BJ 拒），`name`/`kind` 缺省可由行情行显式字段补齐并在返回 `sources` 标注；写自选 = 预警判定范围变更（非账本），批量移除的确认 = 复述全部待删行 + 一次同意覆盖整批。链式验收：`agent_watchlist_tools_change_alert_scope`（工具记入 → 下一轮出预警；工具移除 → 不再拉行情，历史留档不动）。

## 持仓录入 API（P4-T1，手工逐笔先行）

录入流程的后端半边（ADR-0006：手工逐笔先行，CSV 导入是 P4 后续增强单独立项）。
校验与派生**全部走 `zimu-domain` 纯函数**（整手、涨跌停、费用、摊薄、仓位、
现金充足性——即黄金向量锁死的那套口径），`zimu-store` 只负责事务组织：
`BEGIN IMMEDIATE` → 校验 → 试算 → 持仓/流水/现金三写 → `COMMIT`，任一步失败整体回滚。

| 端点 | 说明 |
|---|---|
| `GET /api/holdings` | 组合全景：存储行 + `recalc()` 的逐笔派生（`per`）与汇总（`agg`）、账户现金 |
| `POST /api/holdings/trade` | `{"code","side":"buy\|sell","qty","price","note","meta":{...},"fees":{"commission","stamp_tax","transfer_fee","source"}}` → 201 收据（trade 行 + 变动后持仓 + 试算预览 + warnings）；卖出与已有标的加仓可不带 `meta`；`fees` 可选但**必须整包**（三项 + 实收来源 `broker_statement\|user_input`，缺项 400、负值 400、半包 400，03 §3.1）|
| `PUT /api/holdings/{code}` | **直接维护 upsert**（ADR-0009 / 03 §13 快照校正）：`{"name","mkt","kind","sector","shares","cost","limit_pct"?,"note"?}` → 200 维护后组合全景。整行覆盖、允许奇零股、跳过 lot/涨跌停（校正不是委托）；**不动现金、不写 trades**，留痕进 `holding_edits`；与现有行逐位一致 = 幂等 no-op；代码非 6 位/市场码非法/shares<1/cost<0 → 400 |
| `DELETE /api/holdings/{code}` | **直接删除**：→ 200 删除后组合全景。trades 历史保留、累计已实现不回滚、现金不动；不存在 → 404 `no_holding` |
| `GET /api/holding_edits?limit=N` | 维护留痕（最新在前，默认 50 上限 200）：op = create/update/delete + before/after 行快照 + note（「维护记录」卡数据源；交易录入不产生本表记录） |
| `GET /api/trades?limit=N` | 委托/成交流水，最新在前（默认 50，上限 500） |
| `POST /api/account` | 首次配置/调整账户：`{"cash":200000}` 即可（缺失字段保持原值）；现金为负拒绝 |

拒绝的语义分层：`400` 输入问题（数量非整手、超可卖、负现金）；`404` 持仓里没有该
标的；`422` 业务规则拦截（涨跌停越界带 `limit_down/limit_up/decimals` 字段、现金不足带
`cash_after`）；`500` 存储内部错误（细节只进日志）。「单票占比超 25%」**既不拒绝也不提示**——
ADR-0024 补记（2026-11-28）：纪律判定不进记账链，收据 `preview.warnings` 只剩
奇零股等交易校验事实；界面抽屉的超限提示由前端本地现算，与服务端收据无关。

```powershell
# 端到端走一遍（现金 → 首笔 → 全景）
$body = '{"code":"600519","side":"buy","qty":100,"price":1600.0,"note":"首笔","meta":{"name":"贵州茅台","mkt":"SH","kind":"stock","sector":"食品饮料","prev":1580.0,"limit_pct":10}}'
Invoke-RestMethod http://127.0.0.1:8080/api/account -Method Post -ContentType "application/json" -Body '{"cash":200000}'
Invoke-RestMethod http://127.0.0.1:8080/api/holdings/trade -Method Post -ContentType "application/json; charset=utf-8" -Body ([Text.Encoding]::UTF8.GetBytes($body))
Invoke-RestMethod http://127.0.0.1:8080/api/holdings
```

前端「持仓管理」抽屉接这组端点是 P5-T2 的事；在此之前 `design/` 原型仍是录入交互的验收基准。

## 行情 API（P4-T4，zimu-market 适配器）

sidecar（`datafetch/`，默认 `http://127.0.0.1:8300`）的**唯一消费入口**：
类型化契约（serde 模型对齐 `datafetch/README.md`）、错误三分类（`Unavailable`
不可达 → 降级信号 / `Upstream` 错误契约透传 / `Contract` 版本漂移 → 502）、
市场时钟（`03` §9 生产口径：恒 Asia/Shanghai、交易日历取代工作日启发式）、
当日 bar 合成（`04` 附录 B）。**sidecar 不在也能起服务**——行情端点 503
`market_unavailable`，持仓/录入/会话/静态托管照常，时钟退工作日启发式并如实
标注 `calendar_degraded`。

| 端点 | 说明 |
|---|---|
| `GET /api/market/status` | 市场时钟（state/dot/live/next_event/next_at/next_trade_day）+ sidecar 在线状态 + 日历可用性；**永不失败**（sidecar 全挂也 200） |
| `GET /api/market/quote?codes=sh600519,…` | 实时行情透传（含 `degraded`/`attempts` 降级可观测字段） |
| `GET /api/market/kline/{symbol}?kind&start&end&with_today` | 日线透传；`with_today=true` 用实时行情合成当日 bar（响应带 `today_synthesized`，盘中该 bar 随行就市非定稿） |
| `GET /api/market/cb_list` | 转债列表（现券 + 强赎）透传 |
| `GET /api/market/calendar?start&end` | 交易日历透传（默认窗口今天 ±180 天，适配层缓存 1h） |
| `POST /api/market/refresh` | 拉全部持仓实时行情 → 回写 `price/prev/name` + `limit_pct` 推断（仅未配置时，ETF 不推断）→ **补空串行业**（P7-T6：遍历全部持仓含停牌退市，股票查 `/sector_map`、ETF=基金/转债=转债，手工值不覆盖、映射失败不阻断）→ `recalc()` 全量重算并返回组合全景；无行情标的（停牌/no_data）保持库存旧值并进 `skipped` |

数字口径链路：`/api/market/refresh` 与 `/api/holdings` 的 `per/agg` 只出自
`zimu-domain::recalc`（黄金向量锁死）；无行情降级按 `03` §5（`prev` 缺失视为
等于 `price`，dayChg/dayVal 取 0，**不伪造盈亏**）。集成测试
`crates/zimu-server/tests/market_api.rs` 断言 API 数字与 domain 输出逐位一致。

```powershell
# 联调：先起 sidecar 再起服务（sidecar 缺席时行情端点降级 503）
cd ..\datafetch; uv run uvicorn zimu_datafetch.server:app --host 127.0.0.1 --port 8300
cargo run -p zimu-server
Invoke-RestMethod http://127.0.0.1:8080/api/market/status          # 时钟 + sidecar 在线
Invoke-RestMethod -Method Post http://127.0.0.1:8080/api/market/refresh  # 行情回写 + 重算
cargo test -p zimu-market -p zimu-server   # 适配器 29 项 + server（集成 8 + 契约 3 + bin 单测 1，全离线）
```

## API 契约（P4-T5，OpenAPI + serde 同源）

**前后端类型同源**：API 响应/请求全部是类型化 serde 结构体（`json!` 临时拼装
已清除），在定义处 `#[derive(ToSchema)]`（zimu-domain / zimu-store /
zimu-market / zimu-server 四 crate），`src/openapi.rs` 的 `ApiDoc`（utoipa 6）
汇编成 OpenAPI 3.1 → **`docs/api/openapi.json`**（52 schema、29 路径；文档
永不手改）。前端 `npm run gen:api`（openapi-typescript）生成
`src/api/schema.d.ts`，P5-T1 的 API client 直接消费。运行时
`GET /api/openapi.json` 提供同一文档。

契约测试（验收「样例响应过 schema 校验」，`tests/contract.rs` + jsonschema
draft 2020-12）三连：

1. 仓库 `docs/api/openapi.json` 与代码生成**逐字节一致**（改契约忘了再生成
   会直接红）；
2. seeded 测试服务（FakeApi 注入，`tests/common/` 共享装置）全端点**实时
   响应**过其声明的响应 schema，含 422/404/400/503 错误契约；
3. **`fixtures/api/` 37 份提交样例**过同一校验（样例永不腐烂，前端可当 mock）。

health/chat 实现在 bin（依赖 robit 装配），契约在 `openapi.rs` 以 doc-stub
声明、类型定义在 lib 供 bin 消费；bin 单测断言 `Health` 序列化键集 == schema
键集（无漂移盲区）。SSE wire schema 归 robit-web（`WebEvent`）。

```powershell
# 改契约结构体/标注后，再生成两个工件（然后 git diff 审样例变化）：
cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json   # docs/api/openapi.json
$env:ZIMU_REGEN_API_SAMPLES='1'; cargo test -p zimu-server --test contract; Remove-Item Env:ZIMU_REGEN_API_SAMPLES
cd ..\frontend; npm run gen:api                                        # src/api/schema.d.ts
```

## zimu-store（P4-T2 存储层）

SQLite 单文件（C9 已决：rusqlite bundled，备份 = 拷文件；`.db` 在 `.gitignore`，
**真实持仓永不入 git**）。v1 schema 六表：`account`（单例行，现金源头）、
`holdings`（`shares` 为普通整数——奇零股存得下，B12 存储前提）、`trades`（费用三分项
留档可审计；`holding_code` **不是外键**——流水必须在清仓后仍留档）、
`advice_history`（`generated_at + data_version`，B9 正式解；**P4-T6 起写入**——
`insert_advice` 数字列 → `finalize_advice` 只回填 reason/risks 文案列，数字
不可改写，ADR-0007）、`alerts` / `equity_snapshots` / `push_log`（**P4-T7 起
写入**——调度引擎落预警行与去重查询 `alert_exists_on`、15:05 盘后链 upsert
快照（date 主键幂等，`from_agg` 只搬运 recalc 原值）与 push_log 留痕）。
**v2（B13 定稿 2026-10-29）**：`watchlist` 自选表——观察标的静态属性
（holdings 静态列同款 + `note`，无 shares/cost；code 主键 upsert 幂等），
03 §12 预警判定范围扩到自选；七表读写齐备。
**v3（ADR-0009 定稿 2026-11-01）**：`holding_edits` 持仓维护留痕表——直接维护
（快照校正）的审计痕（op = create/update/delete + before/after 可编辑字段快照 JSON +
note）；纯增表，v2 老库自动前进、旧数据无损（`watchlist_migrates_v1_db_to_v2` 覆盖）；八表齐备。
**v4（T2/ADR-0011，2026-11-07）**：`chat_messages` Web 会话档案（服务端真值，工具行只供展示
与审计、复活不回灌）+ `channel_bindings` IM 入站白名单（fail-closed 闸门）；十表齐备。
**v5（ADR-0023→0024 化石列，2026-11-26）**：`advice_history.discipline_refs`
（`ALTER ADD COLUMN` 先例；ADR-0024 起纪律出智能体链，新行恒写 `[]` 仅供历史留档渲染）。
**v6（ADR-0027，2026-11-30）——仓库首个非纯增列迁移**：`holdings` / `watchlist` 的 `mkt`
CHECK 由 `SH|SZ` 放宽到 `SH|SZ|BJ`（北交所完整支持）。SQLite 不能 `ALTER ... DROP CONSTRAINT`，
只能重建表：新表 → `INSERT SELECT` → `DROP` → `ALTER ... RENAME`，整版在 `migrate()` 的
**同一事务**内执行（任一步失败整体回滚，老库原地不动）。两张表都无外键引用（`trades.holding_code`
刻意不是 FK）、无二级索引（只有 PK），故重建无级联风险；`account` / `trades` 完全不进重建范围。
验收 `v5_db_rebuilds_mkt_check_and_accepts_bj`：先断言合成 v5 老库确实因 CHECK 拒 BJ，
再重开 → 版本前进到 v6 + 旧行逐字段保留（含 `price`/`prev`/`limit_pct`/`added_at`）+ 现金不动 +
BJ 三条写入路径（直接维护 / 自选 / 交易建仓）全通。
**v7（ADR-0035，2026-12-24）回到纯增列**：`trades.fee_source`（`model_estimate\|broker_statement\|user_input`）
记费用数字来源。可空 + **零回填**：历史行 NULL 读回兜底为 `model_estimate`（v5 `discipline_refs` 的
NULL → `[]` 同款处理，API 消费面永远拿到枚举）；账本只增不改，老行那些数当时就是这么算的（03 §3.1）。
`rule`（default/profile/override）**不落库**——它是计算时属性，历史行不重算，`fee_source` 已足够回答
「这数是券商给的还是我估的」。**回卷纪律**：三个「合成老库降版重开」测试的回卷批次必须补
`ALTER TABLE trades DROP COLUMN fee_source`（否则重放 v7 撞 duplicate column）——加版迁移一律照此同步。
旧代码读 v7 库安全（`trades()` 用显式列清单）⇒ 回滚只回代码不回 DB。

迁移机制：`PRAGMA user_version` 逐版前进，每版一个事务；已发布版本的 SQL 永不修改，
新迁移在 `MIGRATIONS` 尾部追加。rusqlite 版本必须与 robit-agent 对齐（0.43，随
robit 0.5.1 从 0.42 升）——`libsqlite3-sys` 的 links 约束全依赖图只允许一份 libsqlite3。

```powershell
cargo test -p zimu-store   # 46 项：录入事务/校验拒绝/回滚/重启不丢数据/行情回写（P4-T4）/建议留档（P4-T6）/
                           # 预警去重与归档、快照 upsert 幂等与升序读取、push_log（P4-T7）/
                           # watchlist upsert-删除-校验 + 直接维护六项（ADR-0009）/
                           # v1→v2 与 v5→v6 迁移（合成老库降版重开自动前进，旧数据不丢、mkt CHECK 放宽可证）
```

`portfolio_input()` 是领域输入的**唯一组装点**（03 §5 无行情降级语义：price
缺失以成本顶替、prev 缺失视为 price）——`recalc`、`discipline::check` 与
agent 工具全部从这里取输入，杜绝第二份降级拼装。

行情回写（P4-T4）：`apply_quotes` 批量更新 `price/prev/name/limit_pct`，
COALESCE 语义——`None` 字段保持原值（数据层配置的 ETF `limit_pct` 永不被覆盖）；
有效性过滤与推断在 server 适配层，存储层不定义口径。

`Connection` 非 `Sync`：zimu-server 用 `Arc<Mutex<Store>>` 串行化，录入是同步短事务，
处理跨 `.await` 持锁被禁止（当前持仓处理器无 await）。

## 运行 zimu-agent-cli（调试 REPL）

robit 七个 crate 统一消费 crates.io 正式版 `0.17.0`（2026-12-20）。本版到货**子智能体**
（robit `docs/robit-rfc-subagent.md`，子木消费拍板 ADR-0034）：**缺省开启**，开关单点
`[app.subagent] enabled`——三路 IM 由 `ChatbotManager` 读自己那份 config 自动接线（本仓零代码），
Web 桥与 CLI 经 `AgentCore::subagent_context()` 显式接线（判定只走
`robit_ai::config::resolve_subagent_enabled`，缺省方向归框架、不手抄 `unwrap_or`，同 0.9.0
`max_steps` 那条三处同源纪律）。**子木把委派面收窄为只读**：`assembly.rs` 的
`ReadOnlyDelegation` 同名顶替 `subagent` 工具，子的镜像源换成 `CHILD_TOOLS` 那七件查询工具
（`market_status` / `get_quote` / `get_holdings` / `simulate_trade` / `get_trades` /
`calc_diagnosis` / `get_watchlist`），写账本五件、自选两件、文件四件与 bash **一律不下放**
（ADR-0012 的「数字须用户明示」与 ADR-0014 的人格纪律在子那一端拿不到——子看不到这段对话、
不能问用户、robit `build_child` 用框架内置人格**绕过 `AGENTS.md`**）。裁剪刻意落在**注册表层**
（robit RFC §5.3：只扣运行期句柄 = 模型「看得见、必失败」）；派发的 group / 并发令牌 / 取消 /
超时 / 完成回灌仍归框架，Web 与三路 IM 因共用同一 `Arc<ToolRegistry>` 而口径天然一致。
事件面：`AgentEvent::SubagentUpdate` / `WebEvent::SubagentUpdate` 两处穷举补臂，Web 档案
**不入库**（ADR-0011 通知帧不落档），前端只渲染一行通知（ADR-0034 D3 / `02` 展示口径段）。
已知缺口登记 `07` R25：robit 注入的 `## Subagents` 提示词段按「子继承父的完整能力面」撰写，
与本仓只读裁剪不同源，框架暂无宿主覆写钩子——本批不 fork 该文案。
构建门槛两条：0.16.0 起 robit 全仓 edition 2024 + `rust-version = 1.91`（**门槛**不是 API 破坏，
CI 走 stable）；0.15.0 起提示词查找 `AGENTS.md` 优先、旧名 `agent.md` 仍兼容——本仓播种文件
**不改名**，但**同一目录不得出现第二份 `AGENTS.md`**，它会压过 `backend/.robit/prompts/agent.md`
那份人格（`persona_asset` 锁的是几何关系，管不住这个优先级）。

历史适配：0.12.0 = 第十轮回路 R22 闭环（即下面那段）、0.13.0 = 飞书前端到货
（`07` R23 / ADR-0033 / `06` P7-T29）、0.14.0 = 飞书回合回执表情（`07` R24 / ADR-0033
补记三——本仓**零接线代码**即生效，编译连带只有 `FeishuConfig` 测试夹具补三字段，另加
一枚 caps 钉子与启动 INFO 的 `typing_*` 三字段；`Cargo.lock` 零依赖漂移、
`wechat-state.json` 兼容 ⇒ **NAS 不必重扫码**）。0.12.0 那一轮：`ret=-2` 按 `errmsg`
**分族**——需求件 `robit/docs/robit-rfc-outbound-error-families.md`
由本仓 12-07 真机数据一手促成。新 `AgentError::ConversationNotReady { reason }`
（`NeedsInbound` / `SessionExpired` / `MalformedRequest`，变体不带 `non_exhaustive`——
带上别的 crate 就无法构造，实测 `E0639`）+ `is_conversation_not_ready()`；
**唯一宿主可见行为变更 = `is_rate_limited()` 覆盖面收窄**（会话族返回 `false`；
`AgentError` 枚举本身 `#[non_exhaustive]` ⇒ 加变体不破下游穷举 match）。robit 自查出的
更要一处：原 `map_send_error` 对**任何** `-2` 一律起 120s 冷却 ⇒ 一次"该 peer token 过期"
压停整个进程的出站预算（含此刻完全可写的其他会话），现在只有突发族起冷却
（`reject_action` 决策表；`prepare failed` 两族共用同一 errmsg，故本地窗口成为分类输入：
窗口满 ⇒ 突发、窗口空 ⇒ 会话不可写）。读口两面刻意分开：`outbound_state()` 答"我能不能发"
（0.11.0），新 `conversation_state(chat_id) -> ConversationState { token_present,
token_age, not_ready }` 答"这个人能不能收"（0.12.0）；`state.rs` 加平行 map
`context_token_ms`（serde default ⇒ 旧 `wechat-state.json` 照常加载、新字段缺失读作
`None`，不把 unknown 报成 0；**NAS 不必重扫码**）。另加 not-ready 闸门（新入站清除、
`-14` 重登清空、刻意不持久化）与多段部分失败 WARN 补 `chat_id`/`segments_*`
（0.11.0 记的 R16 残留观察自此可分）。**子木适配面一处**：`channel_push` 的结局分类补
`SendOutcome::NotReady` 臂 + 守卫测试 `send_outcome_splits_conversation_family_from_rate_limit`
（否则新族落到"永久失败"文案，丢掉"要主人先发消息激活"这句可执行指引）；留痕 `detail`
随 Display 变（无 fixture 钉该文本，样例种子只含"已送达"与注入说明），ADR-0011 不重试不变。
上一版 0.11.0（2026-12-04 发版，**第九轮回路 R3 补记 / R21 /
R20②⑥ 收口**：宿主侧日志可见性与出站诊断三组，**子木零接线**——三入口签名与返回类型
未变、无新事件变体、无 trait 默认方法新增、`AgentError` Display 逐位不变（⇒ push_log
留痕文本零漂移）、rusqlite 维持 0.43、`docs/api/openapi.json` 零动。两条行为变化都是
本仓所求：① 未点名的 `robit_*` crate 由「只剩 ERROR」变为按 `[app] log_level` 放行
（内置 `ROBIT_CRATES` 补 `robit_wechat` / `robit_qq` ＋ 一条 `robit` 前缀兜底；`LOG_TARGETS`
点名自此是双保险，守卫测试两面都断）；② 文件日志按**本地日期真轮转**（自组
`RotatingLogFile`，命名与清理规则不变、清理随每次轮转再跑）⇒ 按日期取日志自此可信。
诊断面：`-2` 事故 warn 带七个字段（`recent_sends_in_window` 对 `window_sends`、
`segments_sent` / `segments_total`、`context_token_present` 是布尔 ⇒ token 值在类型上
落不了盘），`-14` 补 `context_token_peers` / `sync_buf_len` 并与 `-2` 并排成对照表，
只读入口 `WechatPlatformAdapter::outbound_state()`（刻意不做成 trait 默认方法——失效
形状与 R19 同族）。**`-2` 的计数键作用域当时仍未证实**（该版配套的探针 P-A–P-D 建立在
「-2 只有一族」之上，已被 0.12.0 判定作废——先分族，才谈得上测作用域；`07` R20 仍开）。
上一版 0.10.0（2026-12-02 发版，**R13⑦ 全链收口**：
微信原生「正在输入」落地 + weixin-agent 协议层 in-crate vendored）。该版上游
`robit-agent` / `robit-web` / `robit-qq` **源码零改动**（纯版本跟随）→ 子木无新事件
变体要补穷举 match 臂、SSE wire 不变、robit.db 无迁移、`docs/api/openapi.json`
零动（契约测试 `checked_in_openapi_json_is_up_to_date` 原样过）。公开 API 纯新增：
`ChatbotFrontend::notify_turn_aborted()`（manager drain 第 3 级 `task.abort()` 不给
回合发 `TurnComplete` 的机会，适配器的刷新循环会永不停止——真机实测 87s 常亮，
现由 manager 代灭灯并复位 busy）、robit-ai `WechatBotConfig` 的 `typing` /
`typing_refresh_secs`、robit-wechat `WechatConfig` 的 `typing` / `typing_refresh`
（该结构体不是 `non_exhaustive` → 子木测试字面量一次性编译失败，本批**唯一硬错**，
见 `wechat_channel.rs::tests::cfg`）。**typing 已消费（ADR-0032，2026-12-03）**：
微信侧缺省即开（真机探针定案客户端渲染该状态、走独立 sendtyping 端点不占消息
反刷配额、10s 节律刷新、连续 3 次失败熔断降级），而子木交给 manager 的是
`BoundOnly` 装饰器——trait 默认 `set_typing` 是 no-op、默认 `typing_enabled` 读
`capabilities()`，两条都不转发就等于**灯从不点亮且无视 `[channels.wechat_bot]
typing = false` 的显式关闭**（升级期零日志零报错，纯静默）。现
`channel_adapter.rs` 补两方法转发，守卫测试 `boundonly_forwards_typing` 用
「caps 宣称支持 + 实例报关闭」的矛盾对把两侧各自钉住；QQ 不受影响
（`PlatformCaps::qq().supports_typing = false`），推送链直调 `send_message`
与 typing 无关（不产消息、不经入站白名单）。依赖连带：weixin-agent 由 registry
依赖转 vendored → `Cargo.lock` 净减五包（`weixin-agent` / `system-configuration(-sys)`
/ `core-foundation 0.9` / `windows-registry`，即 native-tls 平台胶水整体出图），
**零新增包**（aes / ecb / cipher / md-5 / dashmap / rand 0.9 / serde_repr / url /
urlencoding 原已随其入图）；reqwest 多 `gzip` feature；rusqlite 维持 0.43 无连带。
镜像内登录 CLI 同步 0.8.0→0.10.0（修既有漂移；`state.rs` 未动 → 卷内
`wechat-state.json` 格式兼容，**NAS 不必重扫码**）。

上一版 0.9.0（2026-11-30 发版，**第八轮回路 R18 收口**，
事故驱动：子木 NAS 微信端实吃「❌ Error: Agent internal error: Max iterations
reached (20)」而 `[app] max_steps` 配了毫无效果）：`[app] max_steps` **自此真正生效**
——该键此前被解析、被文档推荐却全仓零读取点，回合上限硬编码在 `run_agent_loop` 与
`run_skill_turn` 两处裸字面量 20。新公开面：`Agent::with_max_steps(Option<usize>)`
（builder 范式同 `with_retry_settings`）+ `max_loop_iterations()` getter +
`DEFAULT_MAX_LOOP_ITERATIONS = 20`；主循环 / 技能循环 / `/context` 报告分母三处同读
一个字段；`None` 与 `Some(0)` 都回落 20（`0` 按笔误处理并 warn，刻意不解释成「无限」）。
**两处行为变更**：① 写了 `max_steps` 的部署回合长度随之改变（子木 NAS 卷现值 20 =
旧硬编码同值，升级无感；要抬得手改卷内 config，播种永不覆盖）；② 触顶不再发
`AgentEvent::Error`（旧形态即那条 ❌），改为与 `max_tool_calls_per_turn` 分支同构的
正常收尾——中文提示（已消耗步数 / 工具调用数 + 「回复『继续』」指引）+ `TurnComplete`，
并补 `warn`（步数 / 调用数 / session / 上限来源）与 `Agent started` info 带当时生效
上限（此前该分支零日志，远端部署事后无从查起）。两闸关系由 robit 文档钉死：每步只调
一个工具先撞步数上限，每步并行调多个工具才可能先撞 `[app.context]
max_tool_calls_per_turn`（缺省 30）。同批新能力（公开 API 纯新增、无签名变更）：
`/context` 上下文自省（`ContextReport` 全族 + `Agent::context_watcher()` 本地读快照
主路径 + `AgentEvent`/`WebEvent::ContextInfo` 兜底帧）与**回合取消** `TurnCancel`
（`Agent::turn_cancel()`；TUI `Ctrl+D` / GUI 停止按钮 / Bot `/stop` 自此真掐断当前回合，
此前三个前端的"停止"只是往 `message_rx` 队尾塞消息、最长要等整回合跑完）——两者**均已消费**：`/context` 见 ADR-0030 / `docs/07` C18 关闭（下段），回合取消见 ADR-0031 / C19 关闭（Web 侧此前是**假按钮**：端点与「取消」都在，发的却是必然排队的 `FrontendMessage::Cancel`；本项改真停并按 202/409/503 分档回显）。另有
`robit-chatbot::shutdown` 三来源终止（console event / stdin `0x03`·`0x1c` / SIGTERM，
第二次请求强退）、出站媒体下载超时（connect 10s / read 90s）、`legacy_truncate`
轮次口径修复。子木适配面 = 两处穷举 match 补臂（zimu-agent-cli `ContextInfo` 打印
robit 侧渲染结果 / zimu-server chat_record `ContextInfo` 归不入库组）+ `max_steps`
接线（装配线 `AgentCore::max_steps()` 一处、构造点三处：Web 桥两处 + CLI 一处；IM 侧
ChatbotManager `spawn_session_agent` 内部已接线零改动）；rusqlite 维持 0.43 无连带。

**`/context` 上下文自省的消费面（ADR-0030，2026-12-01，`docs/07` C18 关闭）**：三个通道现在都有出口且
语义一致。**IM（微信/飞书/QQ）零改动白送**——robit-chatbot `manager.rs:438-441` 把 `/context [summary|detail|json]`
拦在「Manager 本地读 `ContextWatcher` 快照」主路径上（0ms、不等回合、Agent 正忙照样答、**不写对话档案**）。
**Web** 走命令回执：Agent `run()` 拦下命令（不触达 LLM、`rounds` 不动）→ `AgentEvent::ContextInfo` →
robit-web additive 帧 → 本服务 SSE **原样转发**（帧清单见 `openapi.rs`，已补 `context_info`）→ 前端
`ChatPanel` 渲染「上下文快照」卡。两处宿主侧改造：① `agent_bridge::submit_user_input` 对纯 `/context`
命令**跳过档案写入**（判定逐字对齐 robit `parse_context_command`：先 `trim`、整串或带参前缀、**大小写敏感**；
带附件不跳过——文件已落盘不能没记录；`/stop` `/cancel` `/help` 等 **Manager 层**命令 Web 桥没有 Manager，
会原样进模型，故一律照普通消息落档），修掉「命令留永久孤行 + 复活时被当成主人说的话回灌」；
② 报告是**给主人的 UI 事实**，一个 token 也不进模型，与 ADR-0025「模型可见面零服务信息」不冲突。
不做半边：常驻占用指示器（要 `Agent::context_watcher()` 句柄得把 `Agent` 构造挪出 `tokio::spawn`，
与 C19 Web 半边同一处结构改动；且 `WebFrontend` 的 broadcast `Sender` 私有、宿主塞不进自定义帧，
投递面只剩新增 REST 端点）；`zimu-agent-cli` 侧仍打印 robit `render()` 结果（0.9.0 到货时已接）。

**回合取消 `TurnCancel` 的消费面（ADR-0031，2026-12-01，`docs/07` C19 关闭）**：这是**补洞**不是加功能——
落地 C18 时发现 `POST /api/chat/cancel` 与 chat 屏「取消」按钮早已存在，走的却是
`FrontendMessage::Cancel`（robit `cancel.rs` 模块文档自陈：`run_turn()` 期间 `message_rx` 根本不被读取），
且无论有无回合都回 202「已请求取消当前轮次」——一个做不到的公开承诺。改法：`spawn_agent` 把
`Agent::new/with_history` **挪出 `tokio::spawn`**（构造同步，挪出零成本；句柄必须在 Agent 被 move 进任务前取）
→ `AgentBridge.turn_cancel` → `cancel_turn()` **两层都停**：`TurnCancel::cancel()` 停回合（不再发起下一次
LLM 调用、不再执行尚未开跑的工具批次、已流出正文保留）+ 继续发 `Cancel` 停异步长跑任务（生图那类，
`TurnCancel` 只管回合循环碰不到）。端点按 `cancel()` 的 `bool` 分档 **202 / 409 / 503**；前端
`src/lib/chatTurn.ts` 出 `cancelNotice`（逐档文案，202 必带「这批工具会跑完」）与 `turnInFlight`
（按钮可用性取自线程状态：未定稿正文段 / 未闭思考段 / 无结果工具调用——盘后链注入的 `/复盘` 与
第二个标签页的回合都是 `busy=false` 但流在走）。档案侧 `chat_record.rs` 两条规则：半截正文带框架标记
`[⏹ 已取消本回合，未继续调用工具]` **一起留档**，整轮只有标记则**不落 assistant 行**（不是模型说的话，
回灌会造话）。**真实边界（与框架一致，不许在文案里抹平）**：正在执行的那批工具会跑完——`bash` 没有
进程级 kill、工具也不轮询 `cancel_token`；流式中途中断时未执行的 `tool_calls` 一律丢弃（OpenAI 协议纪律，
否则整会话下轮 400）。确认挂起期间取消仍不可达（robit 的 `request_tool_confirmation` 不 select token；
zimu 因 ADR-0014 `auto_approve=true` 不承重，洞本身记 `07` C13 / R11⑨）。


上一版 0.8.0（计划任务 M2/M3（GUI/Web 接线 +
GUI 管理面板，TUI 取消）+ LLM 请求挂起修复，2026-11-25 发版）：传输层 reqwest
超时（connect 10s / read 90s / pool_idle 15s / keepalive 30s）+ 调用层首包 60s、
SSE chunk 90s 空闲守卫转 `LlmError::Timeout` 释放卡死循环 + `[app.retry]` 配置节
**自此真正生效**（`robit_agent::retry` 指数退避，默认 3 次 1s→30s 封顶，已流式
输出后不再重试；宿主经新增 builder `Agent::with_retry_settings` 接线）。IM 侧
ChatbotManager 内部自接 `[app.retry]`（宿主零代码），Web 桥/CLI 经
`AgentCore::retry_settings()` 接线。计划任务面 additive：新变体
`AgentEvent`/`WebEvent::ScheduledTaskFired`、`FrontendMessage::ScheduledInput`、
wire 帧 `scheduled_task_fired`；robit-web 官方 Web 接线件
`WebBridge::send_scheduled_input` / `schedule_delivery()`——**M2 接线件不消费**
（ADR-0022 补记 2026-11-25：IM-only 口径不变，Web 扩展另案拍板）；
`with_schedule` 起向系统提示词幂等追加计划任务纪律段（IM 会话生效）。子木适配面 =
两处穷举 match 补臂（zimu-agent-cli 事件渲染 / zimu-server chat_record，0.1.28
补臂先例）+ retry 接线（装配线 accessor 一处、构造点三处）；rusqlite 维持 0.43、
无新增传递依赖；**运行时行为有别于 0.7.0**——挂起请求不再永久卡死而是超时报错
（2026-11-25 robit-qq 线上事故的修复方向，非配置门控）。
上一版 0.7.0（计划任务 M1：核心调度 + Bot 接线，2026-11-24 发版，设计件
`robit/docs/robit-rfc-scheduled-tasks.md`——SQLite v8 + once/interval/cron
触发器 + schedule_* 四件系统工具 + `/schedule` 直管命令；不配置 `[app.schedule]`
时行为与 0.6.0 逐字节一致）同日已启用消费（**ADR-0022，仅 IM 通道**）：
config-only——`[app.schedule] enabled=true`（config.example 缺省启用；既有 NAS
卷手工补节，播种永不覆盖），ChatbotManager 官方接线自启停调度器/逐会话挂上下文，
宿主零代码；Web/CLI 工具注册但无调度上下文如实报不可用；任务触发 = 无人值守
自主回合，信任边界明示于 ADR-0022（绑定白名单 + 人格纪律承接，自主回合不扩张
授权）；口径见 docs/03 §12 计划任务小节。
上一版 0.6.0（Bot 忙碌状态信号（typing）
统一抽象 + PlatformCaps 一次性破坏加固，2026-11-23 发版，设计件
`robit/docs/robit-rfc-bot-typing-design.md`：chatbot 层 typing 钩子 trait 新方法
带默认 no-op 实现——**运行时行为零变化**，无平台启用；微信 typing 实际实现
依赖上游 weixin-agent 0.4.0（SDK PR #4），robit `feat/wechat-typing` 分支等
上游发版后合并，不含在本版（R13⑦ 框架侧落地、实现待上游）。`PlatformCaps`
加 `#[non_exhaustive]` + `Default` 保守基线——crate 外结构体字面量构造一次性
编译失败，子木唯一迁移点 = 测试 mock caps 字面量 → `default()` + 字段覆写
（channel_adapter.rs），此后增补能力字段永久非破坏；rusqlite 维持 0.43 无连带。
上一版 0.5.1（子木第七轮移交 R17 落地，
2026-11-22 发版，交接件 `robit/docs/robit-rfc-im-table-projection.md` T1+T2+T3
全收（0.5.0），0.5.1 为维护版（rusqlite 0.42→0.43 上游 use-after-free 修复 +
CI Node 24，无 API/行为变化）：**T1 表格线性化**——`render_table` 空格对齐
伪表格（比例字体原理性错位）替换为 `linearize_table`：两列表逐行 `键: 值`、
N 列表逐记录 `首列 — 表头: 值 · …`（>5 列宽表记录内拆多行、空单元格跳过），
输出无管道残留、二次投影幂等，`features.tables=true` 直通激活死标志；
**T2 纯文本平台也过投影**——`flush_buffer` 删除 `supports_markdown=false`
跳过分支，微信输出与 caps 宣称一致（表格线性化、加粗/栅栏/标题标记去除、
引用去 `> `），降级尊重 features（QQ 字面 `**`/`~~` 去除、链接保留 URL）；
**T3 直调透明投影**——`prepare_outbound` 扩展为「内容投影 + 长度守卫」统一
出站准备（先投影后分段），直调 `send_message` 不调清洗器也自动获得投影，
与 R16 长度守卫完全同构。纯文本快速通道：无 Markdown 触发字符的文本逐字节
直通——预警/摘要 Clip 形态与系统通知行为逐位不变。子木纯升版零适配：推送链
显式清洗器调用保留（adapter 侧二次投影幂等），IM 表格展示缺口修复；
rusqlite 连带 0.43（与 robit 公共 API 交换 Connection/Error 类型须同线）。
上一版 0.4.1（子木第六轮移交 R16 落地，
2026-11-22 发版，交接件 `robit/docs/robit-rfc-outbound-length-guard.md` 方案 A
透明封装：robit-chatbot 公开 `outbound` 模块 `prepare_outbound`（分段/截断规则
单源化，`flush_buffer` 改调同一实现，≤cap 幂等直通）+ robit-wechat
`send_text_inner` 节流前透明分段（≤3 段每段独立过 `SendLimiter`，部分失败
放弃余段返回已发段 msg_id）+ robit-qq `send_message` 截断守卫（编辑平台
单条截断+`…` 省略号，不分段）。`send_message` trait 文档写明长度守卫契约
（实现方按 caps 强制、调用方不应自截）。子木纯升版零适配——P7-T8 chat_push
透传链零 diff 获得长文分段，预警/摘要 Clip 形态 ≤cap 直通行为逐位不变）。
上一版 0.4.0（子木第五轮移交 R14 落地，
2026-11-20 发版，交接件 `robit/docs/robit-rfc-wechat-outbound-ratelimit.md`
W1–W4 全收：robit-chatbot 通用 `throttle` 模块（**本进程**发送预算 = 最小间隔 +
滑动窗口 + 冷却 + 快照持久化，微信缺省启用：2s 间隔 / 10 条·180s 窗口 /
-2 冷却 120s，快照随 wechat-state.json 跨重启；该版自称「账号级预算」，0.11.0 起
口径校准为「本地节流只管本进程、服务端惩罚跨进程存续且计数键未证实」，见 `07` R20）
+ `AgentError::RateLimited`
（-2 瞬态码类型化，`#[non_exhaustive]`）+ `HintPolicy` 进度提示策略（微信缺省
off）+ `send_message_best_effort` + 无编辑平台长回复分段不再静默截断。
v0.3.1 同批：Ctrl+C 优雅退出重做——`ChatbotManager::run` 与双 adapter `connect`
的 shutdown 参数 `Arc<Notify>` → `CancellationToken`（电平触发不丢信号）、退出前
等流式回复收尾最多 15s、`robit-wechat login` 可 Ctrl+C 取消。子木适配面：
`channel.rs`/`qq_channel.rs`/`wechat_channel.rs` 关停管线换 `CancellationToken`
+ `WechatConfig`/`PlatformCaps` 字面构造补新字段（测试）；微信出站节流/-2 语义/
冷却持久化对宿主直调 adapter 自动生效，子木零绕过）。
上一版 0.3.0（微信 iLink Bot 渠道接入，2026-11-17 发版，ADR-0017 / C4 关闭：
新 crate `robit-wechat`（微信官方 iLink AI Bot，协议 SDK weixin-agent 0.3）+
`PlatformCaps::wechat()` / `MarkdownFeatures::wechat()` + manager 附件契约
（local_path 已设跳过通用下载）。全 additive：trait/签名不变、robit-web 零 diff
（wire 不变）、存储 v7 零迁移、rusqlite 0.42 无连带——QQ 消费代码零适配。
子木消费面：`wechat_channel.rs` 双 manager 接线 + `channel_push.rs` caps 参数化
推送；缺口批 R13 登记移交，零绕过）。
上一版 0.2.1（M1 收尾，2026-11-14 同日发版：附件
标注行携带本地保存路径——`describe_with_local` 相对 working_dir 显示，
非图数据文件对模型从「能发现、够不着」变为路径可见；内容读取仍需宿主
注册收读工具，子木另案。纯 additive 无签名变化，子木纯升版）。
上一版 0.2.0（子木第四轮移交全量落地，2026-11-14 发版：R10 附件批 M1–M7 + R8 宿主形态 H1–H6，交接件
`robit/docs/robit-rfc-qq-media-and-host-feedback.md`——附件本地路径注入 +
vision 本地优先、标注恰一份、文件名消毒去重、20MB 缺省上限、media 保留策略、
`inject_message` 注入 API、source 参数化、cleanup 实装 + 僵尸自愈、
`(source, namespace)` 会话隔离、memory 跟随 global_storage、custom_prompt
人格注入；robit-web 零 diff，wire 不变。子木最小适配：Agent 两构造补
`custom_prompt=None`、`MessageData.source=None`、`ToolContext.memory_dir`、
BoundOnly/MockPlatform 补 `platform_name()` 转发；连带 rusqlite 0.41→0.42
对齐。新能力 inject_message/人格注入/保留策略本轮不消费，另案拍板）。
上一版 0.1.29（R9 chatbot 思考日志刷屏收口：ThinkingDelta 每帧一条 trace →
回合收口汇总计数，子木 QQ 真机走查反馈，无 API 变化；含 P7-T2 起新消费的
`robit-chatbot`/`robit-qq`；共同演进回路第三轮：子木 R7 思考过程输出需求文档 →
robit `feat/thinking-output` 落地发布 2026-11-05——robit-ai 双路径捕获
`reasoning_content`（模型级 `thinking = auto|on|off`）、`AgentEvent::ThinkingDelta`、
robit-web `thinking_delta` wire 帧、R6 空白 text_delta 发射端收口；连带
rusqlite 0.40→0.41 对齐，zimu-agent-cli 穷举 match 补臂）。
CLI 的 ThinkingDelta 以 ANSI 暗体流式渲染（调试 REPL 兼作链路人工核验面）。
上一版 0.1.27（2026-10-31，回路第二轮：子木
R2–R5 宿主形态需求 → robit `feat/host-ergonomics-r2-r5` 落地发布）。子木切换情况：
**R3 日志可组合原语已消费**——`build_log_filter(host_targets)` + `log_file_layer` +
`install_panic_hook`，server/cli 单一初始化路径（删「有无 robit 配置」二选一分支，
宿主 workspace 全 crate 日志可见，CLI 顺带修正自身 crate 未被放行的旧 bug）；
**控制台时间戳已对齐本地时间**（2026-11-23：宿主 fmt 层复用 robit 公开
`local_utc_offset()` + 与 robit `local_timer` 同格式的 `OffsetTime`，与文件层逐位
一致——此前文件层已是本地时间而控制台缺省 UTC；NAS 容器 TZ=Asia/Shanghai）；
**R4 额外技能目录已消费**——`load_zimu_skills` 内部切 `load_skills_from_dirs`
（ADR-0021 起目录策略演进：加载 `<workdir>/.robit/skills`，系统技能应用初始化
播种、缺则播种永不覆盖，用户可自增；仓库 `skills/` 改任播种源）；
**R5 有意不消费**（存储错误维持脱敏话术不用 cause 链直传）；**R2 经 ADR-0014
整体推翻**（2026-11-14：标准工具面全量消费——`create_tools_from_config_with`
内核 + 领域注册，skill 单源主权保留；确认关闭自动执行 `auto_approve=true`，
信任边界扩张明示于 ADR-0014）——决策记录见 `docs/07-backlog.md` R 系列与代码注释。第一轮回路（R1/robit-web，
v0.1.26，2026-10-30）：git pin → registry 切换收口。后续升级版本前先对齐 robit
发布节奏（约定见 CLAUDE.md）；开发期可临时改回
`git = "https://github.com/leexgone/robit", tag/rev = …` 消费未发布改动。

前置：`~/.robit/config.toml` 已配置 OpenAI 兼容 provider（本机为阿里云网关
DashScope compatible-mode 的 qwen），api_key 可写 `${ENV_VAR}` 并从
`~/.robit/.env` 解析——密钥永不入库。持仓库与 sidecar 地址走与 server 相同的
`ZIMU_DB_PATH` / `ZIMU_MARKET_URL`（sidecar 不在也能起，行情工具如实报错）。

```powershell
cargo run -p zimu-agent-cli
# > /复盘                ← 触发盘后复盘 Skill（P4-T6）
# > /建议 600519         ← 建议生成：calc_advice 出数 → 文案 → finalize_advice 归档
# > 请调用 get_holdings 报告持仓   ← 工具链验证（P4-T6 起，不依赖行情）
```

P4-T6 起 CLI 与 server 是**同一份工具面与 Skill**（`zimu-agent::assembly::AgentCore`：
robit 标准面内核 + `tools::register_domain_tools` + `skills::load_zimu_skills`，
ADR-0014），差别只在 Frontend（CliFrontend vs WebFrontend）。
运行时会话库/记忆写在 `<cwd>/.robit/memory/`（已在仓库 `.gitignore` 忽略）。

## zimu-domain（P3-T3 领域纯函数库）

数字口径（`docs/03-domain-rules.md` 正文 + 附录）在 Rust 侧的唯一实现处：
手数/数量校验/快捷档位、费用、摊薄试算、recalc 汇总、纪律四条 + 降仓数量、
净值指标、波动合成、涨跌停（比例推断 / 整数单元限价 / 委托价校验，P1-T2
定稿）、**分析结论打分**（`advice`，P4-T6：03 §10 生产口径——信号票制、
中性维 60、70/55/45 三带、得分定 action 纪律零参与（ADR-0024 取代 ADR-0023
参考线口径，纪律输入/输出键全退役）、target/stop 锚现价 half-up；ADR-0007
「数字归规则」的唯一实现，TS 共享层镜像 `frontend/src/domain/advice.ts`）、
**预警判定**（`alert`，P4-T7：03 §12——8 类判定序、含边界压线语义、数据缺失
不参与不伪造、text 展示层模板；镜像 `frontend/src/domain/alert.ts`，自然日差
用 days_from_civil 纯算不引 chrono）——
全部纯函数无 I/O，输入输出 serde 结构体的字段名与
`fixtures/golden/*.json` 键一一对应。测试即验收：

```powershell
cargo test -p zimu-domain   # 35 个单测 + 黄金向量 runner（11 组 126 用例；pending 组自动跳过，现全部 active）
```

改口径的顺序：**先改 `docs/03` 与 fixtures，再改实现**。TS 共享层
（P3-T4 ✅：`frontend/src/domain/`，`npm test` 跑 vitest）跑同一份
fixtures，两边实现永不互相「对拍」，只对黄金向量。
`price_limit` 组已随 P1-T2 定稿（2026-10-28）**两侧同步**补齐实现与用例。

## 环境变量

| 变量 | 默认 | 说明 |
|---|---|---|
| `ZIMU_ADDR` | `127.0.0.1:8080` | 监听地址；LAN 部署可改 `0.0.0.0:8080`，公网入站默认禁止（ADR-0005） |
| `ZIMU_STATIC_DIR` | `frontend/dist`（按编译期 manifest 定位） | 静态目录，部署时可指向任意构建产物 |
| `ZIMU_DB_PATH` | `zimu.db`（启动目录，即 `backend/`） | 持仓 SQLite 路径；`.db` 已被 .gitignore 覆盖，真实数据永不入库（C9/ADR-0005） |
| `ZIMU_MARKET_URL` | `http://127.0.0.1:8300` | 行情 sidecar 基地址（P4-T4；不可达时行情端点降级 503，服务照常） |
| `ZIMU_MARKET_TIMEOUT_MS` | `10000` | sidecar 请求超时（毫秒） |
| `ZIMU_SKILLS_DIR` | `仓库根/skills`（按编译期 manifest 定位） | 系统技能**播种源**（P4-T6；ADR-0021 起语义从加载目录改为播种源——应用初始化播种进 `<cwd>/.robit/skills`，加载单源是该目录，用户可自增技能） |
| `ZIMU_SCHEDULER_DISABLE` | 未设置（调度器随服务启动） | 设任意值停用调度与预警引擎（P4-T7，开发/测试用；手动 refresh 与 agent 工具不受影响） |
| `RUST_LOG` | 未设置时按 robit config `log_level`（缺省 info，含 tower_http=debug 与 `zimu_agent`/`zimu_market` 同级放行） | 设置了则优先于 robit 配置；有 robit 配置时日志由 `init_logging` 接管（控制台 + `<cwd>/.robit/logs`），无配置时回落服务自己的 tracing_subscriber。**注意**：robit 的过滤器只放行 target crate 与 robit 系 target，宿主其余 crate 必须走附加 directive 显式放行（P4-T7 已接 `zimu_agent={level}` `zimu_market={level}`——调度器日志否则被默认底线静默吞掉，R3，见 `docs/07-backlog.md`） |

## 目录

```text
Cargo.toml                  workspace（robit crates 消费 crates.io 正式版，当前 0.17.0 七件含 robit-feishu；其余依赖版本与 robit workspace 对齐）
crates/zimu-server/         主服务：health + 静态托管 + Agent SSE 会话 + 持仓录入/直接维护 API + 行情 API + 预警/快照/留痕 API + 建议留档 API + 自选 API + OpenAPI 契约（Ctrl+C 优雅关闭）
                            ├─ lib.rs            /api/* 业务路由装配（api_router + /api/openapi.json，集成测试同一入口）
                            ├─ main.rs           启动接线（store/market 先于 Agent 装配——工具与 HTTP 同句柄；调度器 spawn + 复盘回调接 WebBridge，P4-T7；robit 配置缺失时优雅降级；bin 侧契约键集单测）
                            ├─ agent_bridge.rs   Agent 装配（工具面/Skill 来自 zimu-agent；WebBridge 接线）
                            ├─ channel.rs        ChannelHandle（QQ/微信/飞书 supervisor 共享句柄：request_stop + join WAL flush，ADR-0017）
                            ├─ qq_channel.rs     QQ 通道 supervisor（T5：退避重建 + 占位符凭据闸门；ActiveAdapter 泛型槽别名）
                            ├─ wechat_channel.rs 微信通道 supervisor（ADR-0017：iLink Bot + token 失效终态 60s 探测恢复 + 凭据闸门）
                            ├─ feishu_channel.rs 飞书通道 supervisor（ADR-0033：长连接事件模式 + 1s→30s 退避重建 + supervisor_fatal 终态停止重建 + `${` 凭据闸门 + app_secret 短指纹 INFO）
                            ├─ channel_push.rs   caps 参数化推送链（lib：ActiveAdapter<T> + push_to_bound<T> + 文案组装 + 复合 pusher，ADR-0017 D5）
                            ├─ channel_adapter.rs BoundOnly 入站白名单装饰器（lib，通道无关；fail-closed；trait 默认方法逐条转发，含 typing 两方法 ADR-0032、`send_message_best_effort` + `hint_policy` 两方法 ADR-0033 D7）
                            ├─ channel_bindings.rs /api/channel_bindings GET/POST/DELETE（lib，绑定关系界面管理拍板⑤）
                            ├─ testutil.rs       lib 单测共享装置（MockPlatform 宏 + 临时 store，#[cfg(test)]）
                            ├─ holdings_api.rs   /api/holdings* 录入流程（P4-T1）+ 直接维护 PUT/DELETE + /api/holding_edits 留痕读取（ADR-0009）；错误→状态码映射，utoipa::path 契约标注
                            ├─ market_api.rs     /api/market/*（P4-T4：status/quote/kline/cb_list/calendar；refresh 处理器 P4-T6 起薄壳调 zimu-agent::service）
                            ├─ alerts_api.rs     /api/alerts* /api/equity_snapshots /api/push_logs（P4-T7 + P5-T2：调度引擎落库内容的读取与归档，不生成不改写）
                            ├─ advice_api.rs     /api/advice（P5-T2：建议留档读取；写入在 agent 工具链，ADR-0007）
                            ├─ watchlist_api.rs  /api/watchlist*（P5-T2，B13：自选 CRUD，upsert 幂等；行情不回写自选表）
                            ├─ openapi.rs        OpenAPI 3.1 汇编（P4-T5：ApiDoc + ApiError/Health 等共享契约类型 + 再生成入口）
                            └─ tests/            market_api.rs 8 项集成（口径等价 + 降级）· contract.rs 3 项契约（文档新鲜度 + 实时响应/28 份样例过 schema）· common/ 共享装置（FakeApi/seed）
crates/zimu-agent/          agent 应用层（P4-T6/T7）：领域工具 + Skill 加载 + 应用服务 + 调度预警引擎（server/CLI 共用）
                            ├─ lib.rs            AgentDeps（store + market + 日历缓存）与 crate 边界说明
                            ├─ tools/            领域 16 件（mod.rs register_domain_tools；market/portfolio/advice/diagnosis/watchlist 五组，portfolio 含 ADR-0012/0013 写账本五件，diagnosis 为 P7-T10 诊断报告取数，watchlist 为 ADR-0025 自选三件（工具层读-合并-写 + 模型面零服务信息，禁词单源 mod.rs MODEL_SURFACE_BANNED），advice 两件支持一次调用多标的（ADR-0029 批量 ≤10、逐条独立不连坐、同标折叠、统一 results[] 信封）；ADR-0024 纪律出链后 calc_discipline 退役；robit 标准面经 assembly 内核叠加，ADR-0014）
                            ├─ service.rs        refresh_portfolio 刷新链（HTTP 与工具同链；P4-T7 增 detailed 变体供调度器复用——多回 quote 原始行，wire 契约不变）+ SkippedRow/RefreshResponse（server 再导出，契约组件名不变）
                            ├─ scheduler.rs      调度与预警引擎（P4-T7 + B13，03 §12 纯编排：tick(now) 时刻注入可测、盘中轮询判定落 alerts（持仓 + 自选无持仓形态）、日级缓存（kline 量窗口/cb_list）、15:05 快照 + /复盘 触发 + push_log）
                            ├─ skills.rs         Skill 播种源解析（ZIMU_SKILLS_DIR → 仓库根 skills/）+ 应用初始化播种进 <wd>/.robit/skills（缺则播种永不覆盖，ADR-0021）+ robit loader 接线
                            └─ tests/            tools.rs 61 项（黄金向量端到端/留档/降级/Skill 完整性 + 播种五例（ADR-0021：用户自增/永不覆盖/幂等/源缺失/附属文件）/写账本九例/注册面组成 + schedule 注册（ADR-0022）+ calc_diagnosis 四例（P7-T10：四窗对齐 domain 直算/基准降级三形态/样本不足诚实报错/建议摘要）+ 自选十六例（ADR-0025：空态/行序与 held/前缀拆市场/字段合并保 added_at/行情补齐标来源/缺市场拒/行情挂只判依赖条/坏市场与坏代码拒/重叠如实/批量四例（补齐只打一次行情·坏条目不连坐·批内同码折叠·上限与混给拒）/移除批量与去重与缺席指路/软门禁/模型面零服务信息扫描）+ 北交所三例（ADR-0026/0027：get_quote 挂 ±30% 限价带 / calc_advice 前缀直通出结论并留档 / 入自选与批量移除全通）+ **建议链批量八例（ADR-0029：单标与批量逐字段对拍 / 行情合并一次请求 + 日线逐标计数 / 日线缺失不连坐 / 同标折叠 / 上限与混给与空元素拒 / 整批失败仍报失败态且 content 是信封 / 批量回填逐条归档与坏条隔离 / 同 advice_id 折叠）**）· scheduler.rs 17 项（模拟盘中触发/去重/空转/降级/盘后链幂等/自选无持仓形态/重叠不双判/工具写自选改变判定范围 + **北交所自选按 ±30% 带出跌停预警**，全离线）
crates/zimu-agent-cli/      Agent 调试 REPL（P2-T2 起；P4-T6 与 server 同工具面/Skill）
crates/zimu-domain/         领域纯函数库（P3-T3）：lot/fees/dilution/recalc/discipline/perf/bench（P7-T10 基准对齐）/vol_synth/price_limit/advice（P4-T6 打分）/alert（P4-T7 预警判定）
                            └─ tests/golden.rs     黄金向量 runner（读仓库根 fixtures/golden/，11 组 126 用例）
crates/zimu-store/          存储层（P4-T1/T2/T7 + B13 + ADR-0009）：SQLite 十表（v2 增 watchlist，v3 增 holding_edits 维护留痕，v4 增 chat_messages/channel_bindings；v5/v7 纯增列）+ user_version 迁移 + 录入事务 + 直接维护（upsert_holding/remove_holding/holding_edits——快照校正：不动现金、不写 trades、留痕同事务、幂等 no-op）+ 行情回写（apply_quotes）+ 建议留档（insert/finalize/list_advice，P4-T6）+ 预警/快照/推送日志（insert_alert/alert_exists_on 去重/mark_alert_done、upsert_equity_snapshot 幂等/from_agg、insert_push_log，P4-T7）+ 自选 CRUD（add/remove/watchlist，upsert 幂等）+ 费用覆盖（TradeRequest.fees 整包透传 domain，fee_source 落库，ADR-0035）
                            └─ tests/store.rs      51 项集成测试（含重启不丢数据、COALESCE 回写、留档数字不可经文案回填改写、预警同日去重与归档、快照 upsert 幂等、watchlist upsert/校验（含 BJ 入账，ADR-0027）、直接维护六项（奇零股/幂等/行情字段保留/三不动/删除留痕/坏输入）、v1→v2 与 v5→v6 表重建迁移、费用覆盖六项（派生跟随/来源读回/整包与负值拒/四项校验不被绕过/差值警告/ v7 迁移逐位不变））
crates/zimu-market/         行情适配器（P4-T4）：sidecar 唯一消费入口
                            ├─ client.rs         MarketApi trait（注入点）+ HttpMarketClient（错误三分类映射）
                            ├─ models.rs         类型化契约（quote/kline/cb_list/calendar/healthz/错误体）
                            ├─ clock.rs          市场时钟纯函数（03 §9 生产口径：恒 +8、日历优先、启发式降级）
                            ├─ calendar.rs       日历缓存（1h；sidecar 挂后退旧缓存再退启发式）
                            ├─ synth.rs          盘中当日 bar 合成（04 附录 B）
                            └─ symbols.rs        B7 前缀拼装（显式 mkt → sh/sz，拼不出即拒绝）
```

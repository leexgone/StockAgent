# 0033 · 飞书通道接入：robit 0.13.0 消费与主通道定向（`07` R23 对账 / C25 前置）

- **状态**：接受（2026-12-12 主人拍板 D1/D6 并开工，当日代码落地；**入站面与 S8 主动推送本地真机已跑通**（补记二 / 补记四），S2/S4/续卡与错误码映射仍未验；补记三 = 同晚升 0.14.0 消费飞书回合回执表情，`07` R24 框架侧收口；随 v0.2.0 发版）
- **日期**：2026-12-12
- **决策者**：主人（D1 只接线 + 并行观察、D6 群聊不开闸已拍；C25 主面归属留观察期后另拍）· 助手协作探查与实施

## 背景

`07` C25（2026-12-08 定向「倾向 飞书为主、微信降备用」）的唯一依赖是 `07` R23——robit 缺一个真飞书 adapter。**该依赖已到**：robit `v0.13.0`（2026-12-11 发版，crates.io `robit-feishu 0.13.0` 同日发布，唯一版本）新增第三个平台前端 crate，与本仓消费的 0.12.0 之间只隔这一个 minor。C25 的登记理由（微信 iLink 三道结构性限制：主动推送要 peer 新鲜入站 ≈24h 窗口 / 无鉴权 + state 非原子 + 停服扫码 / 同凭据双实例互抢）在飞书侧前两条**不存在**：`im/v1/messages` 主动发无会话窗口，凭据是 `app_id + app_secret` 换 `tenant_access_token`（框架缓存 + 提前 300s 自刷新，`robit-feishu/src/token.rs:51`），**无扫码、无 state 文件、无顶号**——ADR-0017 D3/D4 那一整族运维纪律在这条通道上不适用。第三条以新形态回归：**长连接是集群模式不广播**，同 `app_id` 多实例只有其一收到事件（`platform.rs:760-764` 只打一条启动 WARN，库层不持锁，见 D5）。

R23 四条需求逐项对账（✅ 兑现 / ⚠️ 形状与需求不同 / ❌ 未做）：

| 需求 | 实况 | 判定 |
|---|---|---|
| A 出站主动发 + 错误码分族 | `POST /im/v1/messages`（`receive_id_type` 按 `user:`/`chat:` 前缀自动选，`protocol.rs:95-107`）；分族四臂 `RateLimited` / `NotWritable`→`ConversationNotReady{SessionExpired}` / `TokenInvalid`→清缓存重取重试一次 / `Permanent`→`InternalError`（`protocol.rs:304-365`、`outbound.rs:619-671`） | ✅ 分族到位；⚠️ 需求里的「权限不足 / 用户不在可用范围」折进 `Permanent`（`99991661/62/64`），宿主只能从 message 文本分辨，`push_log.detail` 会退化成未分类失败 |
| B 入站长连接 + 3s ack + 幂等去重 | 事件泵同步 handler 立即回 `{"code":200}` 后投**无界**队列（`inbound.rs:76-106`，队满即丢=已 ACK 故刻意无背压，设计 §6.2:143）；`on_event` 无 await/无 unwrap 由形状测试钉住（`inbound.rs:270/297`，后者把禁用词扫描铺到入站依赖模块）；去重键是 **`header.event_id`（回落 `uuid`）**、TTL 7h + 容量 4096（`dedup.rs:16-24`） | ✅ 3s ack 真解决；⚠️ 去重键与 R23 写的 `message_id` 不同源（重投是同一 event_id，等价可用，但子木侧任何按 message_id 设计的兜底都无处安放） |
| C 能力面复用预留 caps | `capabilities()` 字面转发 `PlatformCaps::feishu()`，但**三项实值与 0.6.0 预留值不同**：`max_message_length` 30000→**7400 字符**（卡片正文穿两层 JSON 转义，UTF-8 最坏 4 字节的算术推导）、`progress_hints` Always→**BestEffort**（提示可丢、不占 per-chat 额度）、`max_upload_size` 50MB→**30MB**（图片上传另按 10MB 本地预检）；新增公开能力位 `edits_in_place=true`（整卡原地替换式流式） | ⚠️ C25 原文「框架预留 caps 已是 30000 字」的预期作废，容量规划按 7400 算 |
| D 交付形态 | 新 crate 只依赖 `robit-chatbot` trait 面 + `robit-ai`，与 qq/wechat 平行；`ChatbotFrontend`/`outbound.rs` 基座现成未改语义（只加 `flush_in_place` 全量累积与错误族处置配套）；独立 bin `robit-feishu`（仅 `--workdir/--global-storage` 两 flag，**无 login 子命令**） | ✅ 完全照需求；子木照 ADR-0017 惯例只消费 lib 面 |

**成熟度真相（本 ADR 最重要的一条）**：robit 侧 208 个测试函数全离线可跑（`wiremock` + 进程内假飞书服务端，无 `#[ignore]`、无凭据依赖），但 `docs/robit-plan-feishu-smoke-checklist.md` 附录 A 的 **16 项真机冒烟结果全是空占位**，设计文档状态行仍是「待批准」，错误码↔HTTP 映射、30KB 进制、`x-ogw-ratelimit-reset` 语义、open_id 长度界、卡片回传帧 `type` 五处代码注释自陈「以真机为准」。**子木就是这条通道的第一个真机消费者**——接入方案必须把一轮真机冒烟当成首批交付物，而不是上线后的补充验证。

升级面已逐行核验：`git diff v0.12.0 v0.13.0 -- robit-chatbot/src/adapter.rs` 只加一个 caps 字段（`PlatformCaps` 本就 `#[non_exhaustive] + Default`，非破坏）；robit 0.13.0 的 `rusqlite` 仍是 0.43 → **子木零连带**；`edits_in_place` 对 qq/wechat 取 `Default=false`，CHANGELOG 升级提示明记「纯升版零行为变化」。真正的行为变更全在飞书侧与编辑路径配套。

## 决定

1. **D1 · 范围 = 只接入、不定向**（**✅ 已拍板 2026-12-12**）：第一批（`06` P7-T29）做「升 0.13.0 + 飞书通道接线（缺省 `feishu = false`）+ 真机冒烟 + 与微信并行观察一个交易周」，**主通道归属不动**（微信仍主面）；C25 的 ①/②/③ 由观察期的 `push_log` 双通道成功率数据再拍。理由：C25 倾向 ②，但 ② 的前提是「飞书真机跑得住」而 robit 从未验过；先接线后定向，改判成本只是 `Vec<ChannelPush>` 的一行顺序 + 界面主次文案 + `08` runbook 分族，**零 schema、零端点、零迁移**。反过来说，若先拍 ② 再接线，冒烟一旦不过就是一次作废决策。
2. **D2 · 形态照 ADR-0011/0017 骨架，零迁移**：lib 面消费 `robit-feishu`（不用它的 bin），第三个 `ChatbotManager` 同 `working_dir`、共 `AgentCore` 三 Arc（`assembly.rs:53-67`，能力面渠道无关、嘴不同手相同），入站过同一个 `BoundOnly` 装饰器（`channel: "feishu"`）。`channel_bindings.channel` 与 `push_log.channel` 是自由字符串（`zimu-store/src/lib.rs:189-197` 无 CHECK），会话按 `(source="feishu", namespace, chat_id)` 三元隔离——**绑定表、推送链、调度器 trait、四个绑定端点全部零改动**，这是 ADR-0017 D5 参数化的既定红利。
3. **D3 · 凭据 = env 单通道，且新增一条「无登录步骤」的运维事实**：`[channels.feishu_bot] app_id = "${ZIMU_FEISHU_APP_ID}" / app_secret = "${ZIMU_FEISHU_APP_SECRET}"`（`${VAR}` 逐字段替换非递归，`robit-ai/src/config.rs:601-608`）；容器凭据照旧只走根 `.env`，**卷内不放 `.robit/.env`**（robit `set_var` 无条件覆盖容器 env，ADR-0018）。与微信的差别要写进 `08`：飞书**没有登录步**、没有 `wechat-state.json` 那种含凭据的 state 文件要备份，但**没有 `deny_unknown_fields`**——键名打错即静默停用，排障第一步查日志而非查界面。
4. **D4 · supervisor = QQ 退避 + 一条 fatal 终态腿，不做低频探测**：`connect()` 返回 `Ok` ≠ 已连上（握手在后台），凭据/权限被永久拒时 supervisor 投 `Disconnected`、`manager.run` 以 `Ok(())` 收尾，库侧唯一区分手段是 `adapter.supervisor_fatal()`（`platform.rs:826`）。策略：`run_once` 返回 Ok 且 stop 未置位 ⇒ 查 fatal，真 = 判永久离线（error 一条指引人工改配置后重启，停止重建——同凭据重建必然同样被拒），假 = 视同优雅停止走 1s→30s 退避重建。这是微信 D4 的飞书同构件，但**不配探测腿**：飞书 fatal 的成因是配置或应用权限，NAS 上「改完重启」是部署常态，为一个只在人为失误时出现的终态加只读重解析链不值当；`Unreachable`（服务端重连额度耗尽）已被框架按可重试接手（CHANGELOG 0.13.0 首段），长时间断网不会走到 fatal——若观察期发现相反证据，再按微信 D4 同形补。
5. **D5 · 单实例约束是运维纪律、不是代码闸门**：长连接集群模式不广播（每应用 ≤50 连接，其一随机收到），且 `DirectoryLock` 只在 robit 的 bin、库层 `connect()` 不持锁——**子木嵌入消费等于完全没有进程间互斥**。与 12-02 微信双实例互抢是同一种坑。决定：不自己造锁（跨机器也锁不住，假安全感），改为三重如实暴露——启动 WARN 已有（robit 侧）+ `08` 部署指南明写「一个 `app_id` 同一时刻只允许一个实例持有；调试要么另建应用，要么停生产容器」+ 飞书屏配置卡写明该约束。备选（卷上 flock）否：NAS 单容器常态下同 workdir 已唯一，跨机器场景它反而拦不住。
6. **D6 · 群聊绑定首发不开闸**（**✅ 已拍板 2026-12-12 = 不开闸**）：飞书单聊键 `user:{open_id}`、群聊键 `chat:{chat_id}`（`inbound_map.rs:82-91`）。**绑定一个群 = 群内所有成员都能驱动持有 bash/文件工具面且无沙箱的智能体（ADR-0014），而 `push_to_bound` 会把持仓预警发进那个群**——这不是渲染差异，是信任边界扩张。决定：后端词汇照旧向前兼容（`channel_bindings.rs:119` 只校验 `kind ∈ private|group`，不拒 `feishu+group`，契约测试零动），pending 队列照常列出群消息（`07` R23 观察自动化不变），但**前端不给飞书 group 一键绑定**——手工新增表单选飞书时 kind 锁 `private`（与微信 D6「选 wechat 锁 private」同形状），群聊放行留本条改判；改判时须同步补一句确认弹窗与 `02`/`03` 口径。倾向 = 观察期也只绑单聊：一个人用不着群推送。
7. **D7 · `BoundOnly` 两条缺失转发与飞书同批补（这是接入的前置修复，不是飞书专属）**：`PlatformAdapter` 的默认方法 `send_message_best_effort` 与 `hint_policy` 未被装饰器转发（`channel_adapter.rs:97-132` 清单）。后果实测可判定：`manager.rs:95` 的进度提示走 `send_message_best_effort`，不转发即落到 trait 默认「转调 `send_message`」——飞书侧就是 `WaitMode::Final`，**进度提示开始占 per-chat 发送额度、且失败硬报而非跳过**，正是 R23/CHANGELOG 刻意要避免的那件事；`hint_policy` 不转发即吞掉 adapter 的 instance 级配置覆盖（微信 `platform.rs:1272` 有；当前 `backend/.robit/config.toml` 未配 `progress_hint`，故转发后微信行为逐位不变——这一条要由测试钉住而非推断）。同批扩守卫测试，照 ADR-0032 / `07` R19 的既定纪律：**新增转发必配守卫**。
8. **D8 · 出站文案不分叉**：飞书 markdown 能力 13 位全开（含表格），微信全 false、QQ 只有 code_blocks——**不为飞书写第二套推送文案**。三条固定推送（`alert_batch_message` / `summary_message` / `chat_push`）文本一字不改，跨通道一个声音；分叉会造出三套口径且触碰 C15 已关的订阅式分叉旧路。已知代价如实记：飞书侧本可用卡片表格更好看地盘后摘要，本轮放弃。
9. **D9 · 长度与截断纪律不变**：7400 字符 + L1(29488B)/L2(30000B) 两道字节闸门全在 adapter 内（ADR-0020「守卫归 robit」边界不变），溢出走**续卡**（首行「（接上条）」，`MAX_TURN_CARDS = 3`，触顶仍剩尾巴则 WARN 后丢弃）。宿主侧照旧全文透传不自截，但**推送文案仍要一条内说完**——续卡是兜底不是设计目标，15:05 摘要与预警批的既有长度纪律不因换了通道而放宽。
10. **D10 · 契约面按 ADR-0017 D6 同形增两键**：`Health` 加 `feishu_online` + `feishu_enabled`（区分「未启用」与「离线」是 D6 当年买到的教训），同批再生成 `openapi.json` → `gen:api` → 手改 `fixtures/api/health.json`（CI 漂移守卫钉死三步顺序）。顺带清两处平台耦合泄漏：`channel_push.rs:212-213` 的 NotReady 文案写死「需主人先在**微信**发一句话」（飞书无该族，文案按 `T::platform_name()` 分流）、`chat_api.rs:185` 的「**微信/QQ** 通道均未启用」（fixture 钉着该串，要连样例一起改）。
11. **D11 · 接入即升版，连带一条 TLS 信任面变化要记账**：六 crate 0.12.0→0.13.0 + 新增 `robit-feishu = "0.13.0"`。连带影响两条如实记：① 飞书 vendored 长连接层把 `rustls-tls-webpki-roots` 带进共享 feature，**robit-qq 的信任库自此是 native ∪ webpki 并集**，且「OS 信任库为空即硬错」那条保护被编译掉（robit `docs/roadmap.md:113` 挂着给 qq 显式 `Connector::Rustls` 的待办）；② 依赖树新增 `prost` / `webpki-roots` / `rustls` / `tokio-tungstenite`（飞书无 SDK crate，HTTP 面 `im/v1`+`auth/v3` 全自写，只 vendored 协议层）。

## 选项与取舍

- **主通道策略**：先接入并行观察（**选**——C25 的三步里只有「接线」是无后悔动作，定向需要数据；真机风险未清就切主面等于把预警可靠性押在没验过的通道上）；直接按 C25② 切主面（否——同上，且 robit 冒烟清单全空）；微信退役 C25③（否——它仍是零安装的既有入口，且 ADR-0017 一整轮工作作废）。
- **消费形态**：lib 面嵌入 zimu-server（**选**——与 QQ/微信同构、共享 `AgentCore`、共用 `BoundOnly` 与关停链）；跑 robit 的独立 bin 作第二进程（否——第二进程 = 第二套工作目录与人格/记忆分叉，且 `ChatbotManager` 每进程独立会绕开绑定白名单这一层宿主闸门）。
- **fatal 终态**：停重建 + 人工重启（**选**，D4）；60s 只读探测重解析 config（否——飞书无「人工重扫即自愈」的信号源，探测腿收益只在改 config 不重启这一小众动作上，微信同件的价值来自扫码）；无脑退避重建（否——被永久拒的凭据退避重建是纯请求噪声 + 日志刷屏）。
- **群聊**：首发不开闸（**选**，D6）；开闸 + 二次确认（次选——若观察期主人确有需要群内驱动，改判成本只在前端一个确认分支）；后端直接拒绝 `feishu+group` 绑定（否——`channel` 词汇表是向前兼容的既有契约，端点加平台特判等于推翻 ADR-0017 D5 的参数化）。
- **文案形态**：三通道一套文案（**选**，D8）；飞书专用表格卡片（否——三套口径、触碰 C15 已关路线，且飞书表格有「单组件 ≤4 表 / 除表头每表 5 行分页」的硬限制 robit 代码零处理，静默切页比纯文本更危险）。
- **单实例**：文档 + WARN + 界面写明（**选**，D5）；宿主加 flock（否——库层无锁、跨机器锁不住，且会与 `/data` 卷上 SQLite 的既有互斥混成第二套真相）。
- **是否同批做 C23③ outbox 补投**：不做（**选**——它的根据是「微信主动推送发不出去」，飞书无新鲜度窗口 ⇒ 观察期正好验证「换通道」能否替代「补投队列」；现在建结构性补丁，可能为一条即将退居备用的通道白建一张表 + 一处 `03` §12 口径）。

## 后果

**正面**：预警与 15:05 摘要首次拥有「不需要主人每天先说一句话」的出站面（R22 的根因在飞书侧直接消失）；无扫码登录、无 state 文件、无停服约定 ⇒ 部署与备份链更短（`08` 微信登录那一节不需为飞书复制）；单条容量 7400 字符 + 原地编辑整回合单调增长 ⇒ 长回复的截断面大幅收窄（微信是 2000 字 × ≤3 段）；C25 从「依赖未到货」变「有数据可拍」；R23 框架需求闭环并可翻状态。

**负面 / 接受的成本**：
- **真机首跑风险由子木承担**：限额进制、错误码与 HTTP 映射、`x-ogw-ratelimit-reset` 语义、open_id 长度界、卡片回传帧类型五处「以真机为准」，robit 仓库零实测。缓解 = 按冒烟清单 P1–P8 → S13 → S1 → S3 → S2 → S4 → S8 顺序跑（S8 正是「无入站也能主动推送」——接入的全部理由，必须实测），结果回填 robit 附录 A 作为协作回馈。
- **一个静默卡死点**：飞书应用**不加「机器人」能力就收不到 `im.message.receive_v1`**，控制台不报错（robit `smoke-checklist.md:23`，README 原缺该步）；同理 `rate_limit` 段键名写错静默无效。首配排障成本落在子木侧。
- **入站两处静默降级**：附件下载在全局并发 3 / 含排队 120s 超时下**丢附件保留正文**（`platform.rs:354-377`，表现是「回了话但完全没看图」，只有 WARN）；`max_media_bytes = 0` 在这条路**不是"不限"**而是取 20MB 硬上限，与微信/QQ 口径相反（记 `07` R 系列诉求统一）。robit 两份 README 写媒体落 `<workdir>/.robit/media`、代码实为 `<workdir>/media`——以代码为准，本仓 `main.rs:578` 的 `UploadState.media_dir` 恰好同目录，无需改动（文档缺陷另案回馈 robit）。
- **长驻内存面新增无淘汰项**：入站队列刻意无界 + `last_inbound_msg` / `failed_creates` 两张 per-chat 表 robit 自陈「目前没有淘汰路径」（`platform.rs:105-112`，roadmap `:119`）。个人规模可接受，观察期看一次容器 RSS 曲线；真痛了走 `07` R 系列，不在宿主侧复刻淘汰。
- **尖括号正文会消失**：markdown 投影无 `Event::Html` 臂，`<...>` 与 raw HTML 被静默丢弃（robit 靠「`<at>` 拼在收缩之后」自绕，宿主文本没人绕）。观察期若出现丢字，按 ADR-0024 纪律经 `skills/*/SKILL.md` 引入行为调整（不用尖括号包内容），**不进人格**。
- **`is_rate_limited()` 二分不再够用**：飞书「写不进去」族报 `ConversationNotReady`，等与重发同样无效。本仓 `classify_send_error`（`channel_push.rs:106-114`）自 0.12.0 起已是三分族、先判会话族，**恰好已为此准备好**；但飞书侧 NotReady 的处置文案与微信不同（飞书不是"要先发一句话"），即 D10 的文案解耦。
- **手机端要装飞书**、NAS 需出站 `open.feishu.cn` 及其返回的动态长连接域名；换 `app_id` 或换 `domain`（飞书 ↔ Lark）后 **open_id 全部变**，旧绑定集体失效，重绑是唯一解——写进 `08` 排障表。
- **依赖与信任面**：见 D11 ①（robit-qq 信任库并集，非本仓可控，已记 robit 待办）。

**以后要改回来得动哪里**：C25 定向（飞书为主）→ 改 `main.rs:468-481` 的 `Vec<ChannelPush>` 收集顺序 + `02` 屏主次文案 + `08` runbook 分族，本 ADR 补记一条即可，不动 schema/端点；群聊放行 → 本条 D6 改判 + `WechatScreen.tsx` 绑定卡 kind 判定表（`channel → 可选 kind` 从硬编码三元改能力表）+ `mask.ts` 加 `oc_` 规则；微信退役 → 新 ADR 取代本条与 0017，且须先回答「零安装入口没了怎么办」；进度提示语义 → D7 的转发清单；自动恢复 fatal → 按 0017 D4 同形补探测腿；`prepare_outbound` 字节化 / `card.action.trigger` 按钮式确认 / 工具确认内联关键字的卡片化——三项都在 robit roadmap 挂着，到货后另案消费。

## 落地补记（2026-12-12，`06` P7-T29 代码批）

**落了什么**：六 crate 升 0.13.0 + 新增 `robit-feishu`（`backend/Cargo.toml`）；新 `feishu_channel.rs`（同构 supervisor + `${` 凭据闸门 + `supervisor_fatal()` 终态腿 + 启动 INFO 打 `app_id`/`app_secret_fp`/生效节流参数）；`main.rs` 三通道接线；`config_flags` 加 `feishu`；`BoundOnly` 补 `send_message_best_effort` + `hint_policy` 两条转发与两条守卫测试；`channel_push` NotReady 处置文案按 `T::platform_name()` 三分写、`chat_api` 无通道提示改通道无关（含 fixture 与契约断言）；`Health` 加 `feishu_online`/`feishu_enabled` 并全链再生成（openapi.json → `schema.d.ts` → `fixtures/api/health.json`）；`LOG_TARGETS` 加 `robit_feishu`（守卫三面齐断）；契约测试新增**飞书绑定回环段**（含 `feishu+group` 可存 = D6「闸门不在后端」的证据）；前端三行 IM 通道卡 + 配置卡按通道分节（微信/飞书/QQ 三节，含「推送窗口」对照行）+ 绑定卡走 `PRIVATE_ONLY_CHANNELS` 能力表 + 待绑定群聊置灰并说明；`mask.ts` 认 `user:`/`chat:`；`CHANNEL_LABEL` 加飞书；文档 `02`/`03` §12/`08`（§1–§3、§5、§7 两行排障、§9）/`README`/`backend/README`/`CLAUDE.md`/人格 `agent.md` 通道字样。门禁：`cargo test --workspace` 全绿、`--test contract` 全绿、clippy 无新告警（`too_many_arguments` 与 qq/wechat 同形处显式 allow 并注明理由）、tsc 干净、vitest **231 绿**（225 → 231）、`vite build` 通过。

**三处 ADR 文本之外的实况，如实补记**：
1. **`feishu_online` 的语义是「链路已起」不是「已握手」**——`connect()` 只装配客户端并 spawn 后台任务，首连失败在后台发生（D4 已述其后果，没述这一层观测差）。当前实现是：置在线 → 握手若被拒则秒级内经 fatal 腿翻回 false 并停止重建，界面不会长期谎报在线。robit 未暴露 `is_connected` 之类的真值读口（要精确语义得进 `07` R 系列）。已写进契约字段描述与 `feishu_channel.rs` 注释。
2. **顺带修掉一处既有的不诚实显示**：接入通道卡头徽章原为 `onlineCount / channels.length`，把「Web 工作台」行算进分母与分子——服务在跑时 Web 恒在线，故三条 IM 全离线也会显示「1 / N 在线」；第三通道到货后分母又静默从 3 变 4。现改为**徽章分母 = IM 三通道**（`N / 3 IM 在线`），Web 行照旧列出但计数无关（`02` 同步）。
3. **配置卡补了 QQ 小节**（D10 只要求微信/飞书两形态别混）——三节并列才能让人看见「三种凭据形态根本不是一回事」，这也正是本 ADR 主张分节写的理由。

**未做（余）**：**真机冒烟一条没跑**（P1–P8 平台准备 + S13→S1→S3→S2→S4→**S8**，结果须回填 robit `docs/robit-plan-feishu-smoke-checklist.md` 附录 A）——本批只证明编译期与离线行为面，`[zimu.channels].feishu` 仍缺省 false；观察期一个交易周的 `push_log` 双通道成功率统计（C25 定向的唯一数据依据）；C25 主面归属、C26 群聊改判、C27 屏 URL 命名；回馈 robit 四件（媒体目录文档与代码不符、`max_media_bytes = 0` 口径、两张 per-chat 表无淘汰、可用范围类错误码无独立臂）；镜像内 `robit-wechat` 登录 CLI 已随本版升 0.13.0（**飞书不需要 CLI**），随下一次发版生效。

## 补记二（2026-12-12 晚，本地调试实例真机首跑）

上文「真机冒烟一条没跑」**部分解除**——本地跑通了入站面与闸门面，出站主动推送仍未验。逐条按日志实录：

- **凭据闸门与不装在线都对**：`.env` 两个飞书键没填时，robit 自己的 `FeishuConfig::from_config` 先拦（`app_id is still an unresolved ${ENV_VAR} placeholder`），宿主循环每 30s 退避重试 + 一条 WARN，`/api/health` 报 `feishu_enabled=true / feishu_online=false` 且日志一致。两道闸门（框架 `from_config` + 本仓 `${` 检查）叠加有效，坏值不会拖到换 token 才炸。
- **启动 INFO 的运维判据成立**：填好后 `feishu: 正在接管 app_id=cli_a95e…` → `connected to feishu device_id=…` → 状态 `Connected`；`app_id` + `app_secret_fp`（6 位非密码学指纹）+ 生效节流参数一行齐出，「两个环境是不是同一份凭据」当场可辨——`07` C23⑤ 第二半在飞书侧的做法经真机确认。
- **绑定 fail-closed 与 D6 形态确认**：未绑定的三条来消息被静默丢弃并写入 pending（`未绑定会话来消息，丢弃：channel=feishu chat_id=user:ou_c151…`），界面上出现「待绑定会话」；绑定后同会话立刻建会话跑回合、答复上屏。会话键实测形如 `user:ou_{32 位 hex}`，`maskChatId` 的「留前 4」掩成 `user:ou_c****`——`ou_` 标记保留，单聊/群聊一眼可分，脱敏够用。
- **S1 形态得到一次实证**：一个回合内只有一条消息（首个工具调用先出提示卡，回合收尾**原地 PATCH** 成答复），无第二条、无 `编辑判死`/`瞬态失败` warn——整卡替换式编辑在真机上按设计工作。
- **仍未验**：S2 图片入站落盘、S4 出站文件/图片、**S8 无入站也能主动推送**（本通道接入的全部理由，至今没有实证，别把「能对话」当成「能推送」）、续卡溢出、错误码族与 HTTP 状态映射、卡片字节限额进制。

**一处观感缺口（新登记 `07` R24，含端点与权限核实）**：飞书端**没有输入状态指示**——`PlatformCaps::feishu()` 报 `supports_typing=false` 且 robit-feishu 未实现 `set_typing`，基座那套 0.10.0 的点亮/代灭灯钩子在飞书侧全程空转（该回合日志 typing 行 = 0）；而本 ADR 原以为的替代信号「卡片原地变长」也看不见，因为 `TextDelta` 缓冲到 `TurnComplete` 才 flush，单轮问答实测 12 秒静默后整卡出现（19:45:06 → 19:45:19）。已核实这不是「平台没有能力」：飞书官方的 message reaction 面可当指示灯用，且所需权限 `im:message` 早在 R23 的 P3 里开了——所以这是**能不能接**的问题。落点仍在 robit（trait 现成、`record_inbound` 已记 `message_id`、难点全在四道清除路径），**本仓不写绕过 trait 的补丁**（ADR-0005/0011 纪律）。子木侧到货成本 = 零代码：**正因为 D7 把 `set_typing`/`typing_enabled` 的转发与守卫提前补上了**，翻位即亮——这条纪律在同一个批次里兑现了两次（一次保住提示不烧发送额度，一次让未来的输入指示白送）。**→ 同晚兑现，见补记三。**

## 补记三（2026-12-12 深夜，robit 0.14.0 到货：升版消费与「零接线」的实证）

补记二末尾那条观感缺口当夜就在框架侧合上了：robit `v0.14.0`（2026-12-12 21:51 发版，crates.io 七件同日 21:52–21:54 发布）并入 `feat/feishu-ack-reaction`——`set_typing` 在飞书端有了真实渲染，`PlatformCaps::feishu().supports_typing` **false → true**（robit 自己按 C13 记为行为变更）。

**这一版为什么是「本仓零接线代码」的第一次可验证**：D7 那批提前补的两条 typing 转发（随 ADR-0032 落在微信轮）加上 `BoundOnly` 对 `capabilities()` 的原样转发，使 caps 一翻位徽章就亮；`PlatformAdapter` 在 0.13.0→0.14.0 之间**没有新增方法**（逐行核过 diff：`adapter.rs` 只改两处文档措辞 + 一个 caps 取值 + 那枚钉子断言），所以本批的编译连带只有一处——`FeishuConfig` 多三个 pub 字段且无 `Default`，测试夹具的字面量构造点补字段（正是 CLAUDE.md 记的「测试配置结构体补字段」那条典型迁移形状）。依赖面**零漂移**：`Cargo.lock` diff = 7 对纯 version + checksum 行，`rusqlite` 仍 0.43，`robit-wechat` 源码逐字节未动 ⇒ **卷内 `wechat-state.json` 无需重扫**，镜像内登录 CLI 同步升 0.14.0（`server.Dockerfile`）。

**渲染形态与我们登记时的设想有差，如实记**：官方**没有** typing 端点（robit 把 im/v1 方法列表逐条核对过，还否决了一条声称存在该端点的 issue——同文三连发 + 无文档链接），所以这一枚不是「输入框旁的正在输入」，而是**贴在触发本轮那条用户消息上的表情回复**（缺省 `Typing`）：回合开始 `POST /im/v1/messages/{id}/reactions`、回合结束按 POST 回来的 `reaction_id` `DELETE`（官方限制「只能删自己加的」，没有按 emoji 名撤的写法）。两点运维含义：① 它是**会话内可见的持久装饰**，不像微信 sendtyping 那样客户端自动过期——框架用 `typing_hold_secs`（缺省 600s）TTL + 优雅下线清扫兜底，**硬 kill / 断电仍会残留一枚**，根治（持久化 id 后下次启动补撤）挂在 robit roadmap；② 权限**零新增**、额度**零占用**——robit 真机实测 `im:message` 单独就够加/撤（我们登记时备的 `im:message.reactions:write_only` 不必申请），reactions 是第四个配额域（接口级 1000 次/分、50 次/秒），`arms_send_bucket = false` 有变异测试守着，所以徽章不会去挤占 per-chat 发送预算。D7 那条纪律第三次兑现。

**本批落了什么**（全部在飞书通道件与文档面，无 API 契约变化）：六 crate + `robit-feishu` 升 0.14.0（`backend/Cargo.toml` 版本注记块 + `CLAUDE.md` 消费面）；`feishu_channel.rs` 启动 INFO 加 `typing_on` / `typing_emoji` / `typing_hold_secs` 三字段（键面与 `[channels.feishu_bot]` 一一对应，排「怎么没有正在处理」时不必猜生效值）；测试夹具补三字段；新守卫测试 `feishu_typing_capability_survives_the_decorator` 钉住「框架宣称支持 + 装饰器不改宣称」两面——若上游把位翻回 false 或本仓将来给 `BoundOnly` 加能力裁剪，徽章会**静默消失**，症状离原因很远，所以让它在这条断言上响；`deploy/config.example.toml` 补三键注释（含 `Typing` 大小写陷阱：官方表情表混排，`TYPING` 是非法值，配错即 231001 且进程内熔断停用）；`docs/08` §6 动作条目 + §7 排障行；`docs/07` R24 转「框架侧已交付」并列清未验项；本 ADR 补记。门禁：`cargo test --workspace` 全绿、`--test contract` 全绿、clippy 在飞书通道件上零告警（其余为既有存量）。

**以后要改回来得动哪里**：临时关掉徽章 = 卷内 `/data/.robit/config.toml` 的 `[channels.feishu_bot]` 加 `typing = false` 重启（零代码，D7 转发的 `typing_enabled` 会如实读到它）；彻底退回不消费 = 降回 0.13.0（只需改 `backend/Cargo.toml` 七行 + 删夹具里那三行补字段 + 删那枚 caps 守卫测试，其余本仓改动全是文档与日志字段，无行为耦合）。真机走查项：子木租户里发一句触发多步工具的话，看徽章是否随回合出现、随回复消失，**并顺手验掉至今零实证的 S8 主动推送**——那仍是本通道接入的全部理由，typing 只是把它变得好交互。

## 补记四（2026-12-12 深夜，主人真机确认 S8 与回执表情；随 v0.2.0 发版）

补记二/补记三各留的头号未验项，主人在本地调试实例上验掉了：**回执表情徽章按回合点亮、回合结束熄灭**（补记三那枚「零接线即亮」的判断经真机成立），以及 **S8 主动推送正常**——后者是本通道接入的**全部理由**（微信那 24h 新鲜度窗口是 R22 实证丢过两天预警的根因），S8 一通，ADR-0033 的核心论断「飞书主动出站无会话新鲜度窗口」就从官方文档口径变成了本仓实测口径。

**照实留下未验的**（别把「两件通了」读成「冒烟过了」）：S2 图片入站落盘、S4 出站文件/图片、长回答溢出续卡（≤3 张「（接上条）」）、错误码族 ↔ HTTP 状态映射、卡片字节限额进制；群聊形态因 C26 首发不放行而无从验。观察期那一个交易周的 `push_log` 双通道成功率统计**仍按计划走**——S8 一次成功不等于一周稳定，C25 定向的数据依据没有提前成立。ADR 状态行与 `06` P7-T29 同步改口径，`07` R24 的子木侧真机走查项记为已过。

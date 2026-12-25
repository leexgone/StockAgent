# CLAUDE.md — 子木 · 股票智能助理（StockAgent）

个人股票助理程序。**产品形态 = 常驻 Web 服务（浏览器访问）+ IM（微信 / 飞书 / QQ）双向会话入口，不是桌面程序**——这一点与 robit（TUI/GUI 桌面端）有意区分，做架构决定时别把两者混同。

本文件只留**动手会用到的约定与边界**。历史、编年、理由一律不复述：进度在 `docs/06-roadmap.md`，问题与拍板在 `docs/07-backlog.md`，取舍理由在 `docs/decisions/`，服务端实现细节在 `backend/README.md`（「一个事实只写一处」——`docs/README.md` 写作规范）。

**当前状态**：P1–P6 全收官（MVP 垂直切片 2026-11-27 达成：NAS 容器连续 5 个交易日端到端实跑 + 无人值守一周），P5 前端七屏齐，`design/` 已冻结（2026-10-30），正在推 P7 增强线。版本线已发 **v0.3.1**（v0.3.0 = 子智能体接入 ADR-0034；v0.3.1 = 费用模型入参化 ADR-0035，Docker 双镜像 GHCR，`docs/08-release.md`；是否升 1.0.0 = `07` C16 待拍板）。黄金向量十一组 148 用例 Rust 与 TS 两边全绿（2026-12-24 随 ADR-0035 费用入参化 +11 例）。

## 现在这个仓库里有什么

```
backend/           Rust 服务（Cargo workspace，六 crate）：crates/zimu-server（axum：health + SPA 静态托管 +
                   Agent SSE 会话 + Web 文件上传 + 会话档案/重置 + 通道绑定管理 + 持仓/行情/预警/快照/建议 API +
                   OpenAPI 契约；bin 侧启动调度器 + 微信/飞书/QQ 三 IM 通道 + Ctrl+C 优雅关闭，逐通道）
                   crates/zimu-agent（领域工具 16 件 + robit 标准工具面 + send_file + Skill 加载 + 刷新链应用服务 +
                   调度预警引擎 scheduler + 唯一装配线 assembly::AgentCore（Web 桥/IM/CLI 共用三 Arc）+ 通道推送回调面）
                   crates/zimu-agent-cli（Agent 调试 REPL，与 server 同款工具面与 Skill）
                   crates/zimu-domain（`03` 数字口径的唯一 Rust 实现 + 黄金向量；含 advice 打分、alert 预警判定、
                   fmt 千分位纯排版；**领域纯函数库，保持零依赖**）
                   crates/zimu-store（SQLite 十表 + user_version 逐版迁移 + 录入事务 + 持仓直接维护留痕 + 行情回写 +
                   行业补全 + 建议/预警/快照/推送/自选/会话档案/绑定读写；只复用 domain 校验，**不新定义任何口径**）
                   crates/zimu-market（datafetch sidecar 唯一消费入口：类型化契约 / 降级三分类 / 市场时钟 /
                   当日 bar 合成 / 行业映射缓存）
                   细节、逐端点样例、robit 消费面：`backend/README.md`
skills/            Agent Skill 系统模板四份（/复盘 /盘前 /建议 /诊断，robit SKILL.md 约定）——产品文案资产，入库评审。
                   ADR-0021 起任**播种源**：应用初始化播种进 `<working_dir>/.robit/skills`（缺则播种、同版本永不覆盖；
                   镜像版本变化由 entrypoint 版本戳强刷整组系统技能），加载单源=该目录，用户可自增；ZIMU_SKILLS_DIR 覆盖播种源
frontend/          React + TS + Vite 生产前端（七屏全接真实数据）：手写 SVG 图表 components/charts/*、store 按域拆
                   src/store/<domain>.ts、加减仓抽屉、直接维护抽屉、Agent SSE ChatPanel（上传 / context 回执卡 / 取消按钮）、
                   诊断屏、微信助理接入屏；src/domain/ = 领域纯函数 TS 共享层（镜像 zimu-domain，跑同一份黄金向量，
                   **不用 Intl 等环境相关件**，与 Rust 逐字符同形）；src/api/schema.d.ts 由契约生成（npm run gen:api，不手改）；
                   令牌 src/styles/tokens.css
datafetch/         Python 行情 sidecar（uv + FastAPI + akshare/baostock）：`zimu_datafetch/` 包五端点
                   （/quote /kline /cb_list /calendar /sector_map）+ 兜底链/熔断/限频/缓存 + DfError 错误契约；
                   spike 探测脚本保留为复现入口；两阶段镜像（441MB，非 root），dev 组含 httpx（live_smoke 用）
deploy/            发布基建（ADR-0018）：docker/{server.Dockerfile, datafetch.Dockerfile, entrypoint.sh} +
                   config.example.toml（容器播种净化模板）；仓库根 compose.yaml / .env.example / .dockerignore
.github/workflows/ ci.yml（前端漂移守卫 + 后端全 workspace + datafetch 双架构 + image-build）；
                   release.yml（tag 驱动：版本守卫 → 双架构矩阵 → manifest 合并 → 容器冒烟 → GitHub Release）
design/            界面原型（**已冻结 2026-10-30**）：7 html + assets/{ui.css,data.js,charts.js}——设计参照与
                   像素/交互验收基准，只保留不新增功能；生产实现在 frontend/
fixtures/golden/   黄金测试向量：数字口径权威样例集，Rust 与 TS 跑同一份；schema 见 `03` 附录
fixtures/api/      API 响应样例：每端点一份，契约测试对其过 OpenAPI schema 校验（health.json 版本行是手写例外）
docs/              规格与工程规范（编号即阅读顺序，索引 `docs/README.md`）；docs/api/openapi.json 由代码生成永不手改；
                   docs/decisions/ ADR 决策记录
```

原型直接双击 `design/index.html` 可跑；本地服务：`python -m http.server 8000 --directory design`。

## 动手之前必须读的三份

| 要做什么 | 先读 |
|---|---|
| 改任何界面/文案/交互 | `docs/02-screens.md` + `docs/05-design-system.md` |
| 碰数字、指标、业务规则 | `docs/03-domain-rules.md`（口径唯一来源） |
| 改 `data.js` 或准备接真实数据 | `docs/04-data-contract.md` |

`design/README.md` 只保留「怎么打开原型」与指向 `docs/` 的导引表（规格单一来源 = `docs/`）。

## 工程约定

**技术形态（ADR-0005 定案：Rust + robit 基建 / React + Vite 前端 / Python 行情 sidecar；0002/0003 已被其取代）**
- `design/` 原型保持零构建（不引入打包器、框架、CDN、npm 包），已冻结：任何界面/规格改动走 `frontend/` 与 `docs/`。
- `design/` 原型只用演示样本（与 `fixtures/api/`、测试夹具那组**合成基线**同源：`600519` / `128136` / `290,362.30` / `1,437.00`，别当真实数据、也别拿它们去"脱敏"）。入库红线按可执行口径写（`07` B24，2026-12-25 拍板）：**账户级汇总数字（现金余额 / 总资产 / 仓位权重）、券商对账单原件、成串持仓名单、任何 API key 永不入库**；**单标的代码可入库**——讲清「哪只票触发哪个口径」离不开它，行情与交易规则本身是公开信息。区分线 = 是否构成组合画像：一只标的说明一条规则，一串标的就是一份仓位表（要写就改「十只标的」并注明判据在卷内 `push_log` 可复现）。真实行情自 P2 起经 datafetch sidecar 进入。
- 前端版本基准对齐 robit-gui（React 19 / Vite 6 / TS 5.6），后端 crate 版本对齐 robit workspace；**升级前先想两边**。
- **与 robit 共同演进**：框架级缺口先改 robit（`E:\Github\robit`，改动保持通用性、走它自己的发布流程），子木只消费其 crates.io 正式版（开发期可临时改回 git tag/rev pin）；痛点记入 `docs/07-backlog.md` **R 系列**，**不要写绕过 robit trait 的补丁**，领域逻辑不渗进 robit。当前消费 `robit-ai/robit-agent/robit-web/robit-chatbot/robit-qq/robit-wechat/robit-feishu = "0.17.0"`（单一真值 `backend/Cargo.toml`；`rusqlite` 对齐 0.43）。十轮回路的逐版落地内容、子木适配面与连带影响**记在 `07` R 系列与对应 ADR（0011/0014/0017/0021/0022/0030/0031/0032/0033 等），本文件不抄**；升级时的典型迁移形状 = 穷举 match 补臂 + 测试配置结构体补字段 + rusqlite 连带；**robit 给 trait 新增默认方法时，子木的装饰器 `BoundOnly` 不逐方法转发即静默 no-op（caps 宣称支持、灯却不亮，`07` R19 / ADR-0032）——新增转发必配守卫测试**（同族的另一面：默认方法**早已存在**而装饰器从未转发，`send_message_best_effort` / `hint_policy` 即此例，ADR-0033 D7——新通道到货前先过一遍默认方法清单；这条纪律的正面兑现 = robit 0.14.0 把 `supports_typing` 翻位后飞书徽章**零接线代码**即亮，只剩一枚 caps 钉子）。**0.17.0 起消费子智能体**（ADR-0034）：缺省开启、`[app.subagent] enabled` 一键关，开关三入口同源（IM 由 `ChatbotManager` 读自持配置自动接线，Web/CLI 经 `AgentCore::subagent_context()`——判定只走 `resolve_subagent_enabled`，**不手抄缺省方向**）；**委派面在注册表层收窄为只读七件**（单源 `assembly.rs::CHILD_TOOLS`，写账本 / 自选 / 文件 / shell 一律不下放：子看不到对话、且 robit 给子用的是内置人格、绕过 `AGENTS.md`，ADR-0012/0014 的纪律在子那一端不成立），裁剪走 registry 而非扣句柄（后者 = 模型「看得见、必失败」）；`SubagentUpdate` 是过程帧、不入 Web 档案（ADR-0011 通知帧不落档）。上游注入的 `## Subagents` 提示词段与本机裁剪不同源 = 已挂 `07` R25。另两条连带：0.16.0 起 robit edition 2024 + `rust-version = 1.91`（构建门槛，非 API 破坏）；0.15.0 起提示词 `AGENTS.md` 优先而旧名 `agent.md` 兼容——**同一目录不得出现第二份人格文件**，新增 `AGENTS.md` 会静默压过 `backend/.robit/prompts/agent.md`。
- **会话真值在服务端、通道独立**（ADR-0011）：Web 会话档案 = `zimu.db` 的 `chat_messages`（先落库再注入；复活只回灌 user/assistant 文本对，**工具轨迹存档不回灌**——陈旧数字不进上下文；thinking 与通知两处都不入档），IM 会话历史归 robit 自持库；localStorage 只是不可达时的只读降级缓存。多通道 = 共享 `AgentCore` 三 Arc + 各通道自己的 Agent 实例（一个 Frontend 只能挂一个 Agent 的框架事实）；**能力面渠道无关（嘴不同手相同）、会话按通道独立**。
- **IM 信任边界 = 绑定白名单**（fail-closed：判定失败不应答）；服务本身仍无鉴权、监听面不变。通道启用与凭据只在工程本地 `backend/.robit/config.toml`（`[zimu.channels]` 缺省停用）——**容器部署时凭据只走 compose 根 `.env`（env_file 单通道），卷内勿放 `.robit/.env`**（robit `set_var` 会无条件覆盖容器 env）。飞书（ADR-0033）= 企业自建应用 `app_id`/`app_secret` 走 env + config 占位展开，**无扫码、无 state 文件、无停服登录约定**（租户 token 框架自刷新）；但**同一 `app_id` 同一时刻只允许一个实例持有**是新的运维纪律（长连接集群模式不广播，库层不持目录锁，`08` §2）。微信 = 官方 iLink Bot（ADR-0017）：登录守**停服约定**（state save 非原子 + 运行中无互斥），token 失效 60s 只读探测自动恢复。
- ADR-0022 起 IM 通道启用 robit 计划任务：任务触发 = **无人值守自主回合**（ADR-0014 的时间维延伸），任务只能由主人经绑定 IM 会话创建，**自主回合不扩张授权**（破坏性操作仍须主人明示、数字纪律不变、禁凭据照旧）。

**前端工程约定（P5-T1 定稿，ADR-0008；`frontend/` 内所有新代码适用）**
- 路由：react-router v7，路由表单一来源 `src/routes.ts`——路径与原型文件名一致（`/` `/dashboard` `/holdings` `/analysis` `/chat` `/diagnosis` `/wechat`），未移植屏渲染占位屏，未知路径回落 `/`；**新屏必须走 routes.ts 注册 + Chrome 导航项，禁止组件内私自切视图**。
- API client：唯一 REST 入口 `src/api/client.ts`（openapi-fetch + 生成的 `schema.d.ts`）；不手拼 URL、不裸 fetch，`[data, error]` 元组的 error 分支必须处理；唯一例外 = SSE 会话 `/api/chat*`（ChatPanel 原生 fetch 流式读取）。契约变更顺序：后端再生成 openapi.json → `npm run gen:api` → tsc 暴露漂移（漂移守卫 CI 钉死）。
- 批量取数限并发（B17）：同一端点按标的 fan-out 禁止组件里 `Promise.all` 齐发，一律走 store 的分批池（`useKline.getState().loadMany(targets, {force})`，`KLINE_CONCURRENCY = 4`，基准排队列首位）——侧车限频/熔断是进程内状态，十几路齐发会排到服务端 10s 探针超时满屏 503。列表型端点按页取（会话档案 `limit=100` + `before_id` 游标前插，B18），不做无上限全量水合。
- 状态：zustand，store 按域拆 `src/store/<domain>.ts`（不预建空壳）。**派生数字以后端为唯一真值**，store 只缓存 API payload 与 UI 状态；唯一例外 = 加减仓抽屉实时试算用 `src/domain/`，提交后以后端返回覆盖。
- 组件与样式：手写组件 + 设计令牌（`styles/tokens.css`），图表手写 SVG 镜像 `design/assets/charts.js`；**不引 UI 组件库、图表库、Tailwind——要引先补 ADR**。已记录例外：助手消息 Markdown 用 react-markdown + remark-gfm（ADR-0010，文本渲染工具非 UI 库；原始 HTML/图片不渲染、链接 noopener）。
- 原型约定全部保留：每屏 `data-od-id`、底部 `*-disclaimer`、格式化统一走 `src/lib/`、三套涨跌语义不混类、`--accent` 每屏 ≤2 处。`demo.ts` 已随 P5 收尾删除。

**代码规范（`design/` 原型，冻结期只读；改动需先解冻）**
- 每屏一个自执行 `<script>`，经 `window.ZM`（数据/工具）与 `window.ZMC`（图表）取能力；页面开头调 `D.chrome({active, crumb, onRefresh})`。
- 派生数字一律现算不写死；逐笔派生与全部汇总只出自 `ZM.recalc()`（改价/改持仓后必须调用），页面不得自行补算、不给 `ZM` 挂新属性；改现金写 `ZM.ws.cash`。
- 每个可走查区块带 `data-od-id="..."`（kebab-case，重复项 `-0`/`-1` 下标）；每页底部保留 `*-disclaimer`。
- 配色按 A 股惯例 `--up` 红=涨 / `--down` 绿=跌，只用于涨跌方向；好坏轴用 `.ok/.warn/.danger`，交易方向用 `.buy/.sell`——三套语义禁止混类（`03` §11、令牌 `05`）。

**中文文案**
- 界面文案与文档用简体中文，技术标识符保持英文；数字 `font-variant-numeric: tabular-nums`，价格/代码走 `--font-mono`。
- 金额、百分比格式化统一走 `src/lib/format.ts` 的 `money/fmt/pct/wan`（过渡期 `data/demo.ts` 已退役），不要手搓 `toFixed` 拼百分号。
- 服务端拼好的句子带千分位（`03` §11）：分组只插分隔符、不改数值与小数位，实现在 `zimu-domain::fmt` 与 `src/domain/fmt.ts`（两侧逐字符同形）。

## 发布形态（ADR-0018）

Docker 双镜像 + compose 一键起：`ghcr.io/leexgone/zimu`（server + 前端产物 + robit-wechat 登录 CLI + 智能体 Python 数据环境）+ `ghcr.io/leexgone/zimu-datafetch`（无状态 sidecar，仅容器网络，8300）。仓库根 `compose.yaml`，数据落命名卷 `zimu-data`（`/data` = WORKDIR）。完整指南 `docs/08-release.md`，此处只留动手清单。

- **容器几何**：烘焙资产在 `/app`（static/skills/defaults），env 钉死 `ZIMU_STATIC_DIR=/app/static`、`ZIMU_SKILLS_DIR=/app/skills`（播种源语义）、`ZIMU_ADDR=0.0.0.0:8080`（`ZIMU_DB_PATH` 不设，缺省落卷）；entrypoint 播种人格/config（同版本幂等永不覆盖；**镜像版本变化按卷内 `/data/.robit/zimu_seed_version` 强刷人格与系统技能**——ADR-0021 补记；config/凭据/数据库永不属强刷范围）+ `exec "$@"`；`STOPSIGNAL SIGINT` 对上 tokio `ctrl_c`。
- **智能体 Python 三层**：烘焙 `/opt/agent-env`（pandas/openpyxl/xlrd/charset-normalizer，**不含 pip**，依赖不锁版本属有意接受——`07` B22 已拍板）+ 卷上 `/data/.venv-agent` 自助扩展（持久，装包唯一路径）+ 派生镜像 apt。
- **微信登录**：`compose stop zimu` → `compose run --rm -it --no-deps zimu robit-wechat login` → start（停服约定照旧）。
- 日常 push main / PR 只跑 ci.yml 测试门禁**不出镜像**；**push `v*` tag 才触发 release.yml**。

**发版清单（tag 前手工同步 + CI 守卫，ADR-0018 D4/D11——守卫比对 tag 与四处字段，不一致即 fail）**

1. **四处版本同步**：`backend/Cargo.toml` `[workspace.package] version`（六 crate 跟随）、`frontend/package.json`（+ `npm install --package-lock-only`）、`datafetch/pyproject.toml`（+ `uv lock` 同步 lock 自版本条目）、`datafetch/zimu_datafetch/__init__.py` `__version__`（sidecar `/healthz` 自报真值；单源化不可行——工程无 `[build-system]`，无 dist-info）。
2. **契约连带再生成**：`cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json` → `cd frontend && npm run gen:api` 核对 `schema.d.ts`。
3. **样例与 lock**：`fixtures/api/health.json` 的 version 手改（手写样例，regen 不覆盖）；`cargo update --workspace` 刷新 Cargo.lock 成员版本。
4. **全量门禁复跑**：`cargo test --workspace` / vitest / `uv run pytest` → 提交 `chore(release): vX.Y.Z` → push main。
5. **打 tag 发布**：`git tag -a vX.Y.Z -m "..."` + `git push origin vX.Y.Z`；**首发布一次性**：GHCR 两 package 默认 private，需手动设 Public。

## 验证方式

**数字口径**：两边 runner 跑**同一份** `fixtures/golden/`——`cargo test -p zimu-domain`（Rust）与 `cd frontend && npm test`（vitest，TS 共享层）。改口径顺序固定：**先改 `docs/03` 与 fixtures，再改两边实现**；实现之间永不互相对拍。

- 存储：`cargo test -p zimu-store`（事务/拒绝/重启不丢数据/行情回写/预警快照读写）。
- 行情链：`cargo test -p zimu-market -p zimu-server`（适配器单测 + API 集成；API 数字与 `zimu-domain::recalc` 逐位等价；FakeApi 注入降级；全离线）。
- agent 工具链与调度：`cargo test -p zimu-agent`（黄金向量同款输入端到端；工具数字与 domain 直算按容差一致——JSON 文本往返有 serde_json 1-ulp 误差；Skill 加载/触发词唯一/`tools_required` 已注册；调度器 `tick(now)` 注入模拟时刻；全离线）。
- 契约：`cargo test -p zimu-server --test contract`（`docs/api/openapi.json` 与代码逐字节一致 + 实时响应与 `fixtures/api/` 过 schema 校验；改结构体后按 `04` 附录 C 再生成，前端 `npm run gen:api` 同步）。
- 三门禁**全离线**（联网冒烟 `live_smoke.py` 不进 CI，它需要 dev 组，走宿主机 `uv run`）。vitest 池/安装的已知坑记在 `frontend/vitest.config.ts` 注释，本文件不抄。
- `design/` 无测试框架，人工走查（浏览器控制台必须零报错）：`file://` 双击每页 → `python -m http.server` 逐项核 → 窄屏 900px 以下转抽屉 → 交易时段逻辑用系统时钟验（`ZM.marketClock()`）。

## 提交约定

- 分支：`main` 主干，功能 `feat/<简述>`、修复 `fix/<简述>`。
- Commit message 用 Conventional Commits + 中文正文：`docs: 补业务口径手册，固定费用与仓位分母口径` / `fix(holdings): 涨跌停校验按板块区分 10%/20%`。
- 不要提交：`.env`、密钥（微信 AppID/Token/Webhook、行情源 key）、券商对账单、真实持仓导出——**成串持仓名单与账户级余额属此列，单标的代码不属**（口径全文 `07` B24）。`.gitignore` 已覆盖，改动时注意别放宽这些规则（`**/.robit/*` 含 wechat-state.json 与 `memory/` 勿加豁免）。
- **只在被要求时 commit / push。**

## 决策与技术选型怎么推进

- 有取舍的决定写 `docs/decisions/NNNN-<slug>.md`（模板见该目录 README），编号递增，状态 `提议 / 接受 / 已取代`；**已接受的 ADR 不改写原文**，后续变化用 dated 补记 + 「以后要改回来得动哪里」。
- 未定事项集中在 `docs/07-backlog.md`（B 一致性 / C 待决策 / R 框架反馈），阶段与任务编号在 `docs/06-roadmap.md`（P7-Tnn）。技术栈、录入方式（ADR-0006）、打分生成（ADR-0007）、微信渠道（ADR-0017）、发布形态（ADR-0018）、北交所覆盖（ADR-0026/0027）均已定案，逐条理由看 ADR，不在本文件复述。
- 待拍板清单（会漂，以 `07` 待决策表为准）：C6 / C7 / C10 / C12 / C13 / C16（版本线是否升 1.0.0；`0.2.x` 段标记已随 v0.2.0 启用 = 该条候选 ③，1.0 仍未拍）/ **C25（主通道是否迁飞书、微信降为备用——飞书前端已到且接入代码已落 `06` P7-T29，待观察期 `push_log` 数据定向）** / **C27（助理接入屏 URL 是否从 `/wechat` 迁 `/channels`）**。已拍板**不做**的：C15 推送订阅体系（固定三条推送：预警 / 15:05 数字摘要 / 手动问答转发）、`/context` 常驻占用指示器；已拍板**首发不开**的：C26 飞书群聊绑定（私聊先行）。

## 安全与责任边界

本系统不对接任何交易系统，只是一份账户信息快照账本（ADR-0012）——「不代下单」是表述纪律：不得让用户误以为系统能真实执行交易，真实操作永远由用户在券商端完成。

- **智能体可写账本**（交易录入/现金校正 ADR-0012 + 持仓快照校正 ADR-0013，自动落账+读回）：记账数字必须来自用户明示、先试算后落账并宣读收据、流水只增不改错账反向冲正、快照校正整行覆盖先读后改、删除持仓须对话内两步确认（纪律全文 `backend/crates/zimu-agent/src/tools/mod.rs` 头）。自选写操作同理两步确认，批量一次明确同意覆盖整批（ADR-0025 D8）。
- **每条建议必须带目标价/止损/失效条件与风险自陈**；`conf` 指样本内信号一致性，**不是胜率**，文案里不得改成收益承诺或确定性表述。
- ADR-0014 起智能体持有 robit 标准工具面（文件/shell/生图，**确认关闭自动执行**）：工具无沙箱，纪律是唯一软约束——禁读/输出 `.env` 与凭据、账户数据读写只走工具面（禁 bash/write/edit 直接改程序自身数据）、破坏性操作须主人明示（纪律全文 `backend/.robit/prompts/agent.md`「文件与 shell 纪律」段，守护测试钉死；信任边界扩张明示于 ADR-0014）。
- **ADR-0025 起「模型可见面零服务信息」**：人格不点名库文件名/端点/地址/端口/环境变量（点名即指称），反向断言禁词单源 `zimu_agent::tools::MODEL_SURFACE_BANNED`，扫描三处——人格（`persona_asset` 测试）+ 16 件工具 description/schema + 四技能正文（`model_surface_has_no_service_internals`）。
- **ADR-0024 起仓位纪律不进智能体**：工具面无 `calc_discipline`、建议链零纪律输入/输出、模型可见面零仓位纪律词汇（连「不要编造超限」式禁止锚也删了——复述阈值即纪律载体）；纪律仅作 Web 端测算展示（红绿灯卡/再平衡清单，前端现算）。**未来对模型的行为调整一律经技能模板（SKILL.md）引入，人格只留安全底线。**
- Web 对话框文件上传（ADR-0015）只向 `media/` 写消毒后文件、**上传本身不执行任何东西**，解析由智能体按上述纪律自动执行（与 QQ 附件同链，robit 零改动）。

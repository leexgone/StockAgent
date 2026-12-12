# 子木 · 股票智能助理（StockAgent）

面向个人投资者的股票助理程序：盯持仓、读行情、给可执行的买卖建议、诊断组合风险。发布形态是**常驻 Web 服务**——浏览器访问全部界面，也可以通过微信 / 飞书 / QQ 与助理对话、接收预警与盘后复盘（与 robit 的桌面端定位不同）。

[![CI](https://github.com/leexgone/StockAgent/actions/workflows/ci.yml/badge.svg)](https://github.com/leexgone/StockAgent/actions/workflows/ci.yml)
[![Release](https://github.com/leexgone/StockAgent/actions/workflows/release.yml/badge.svg)](https://github.com/leexgone/StockAgent/actions/workflows/release.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

## Docker 快速开始（推荐，ADR-0018）

```bash
curl -LO https://raw.githubusercontent.com/leexgone/StockAgent/main/compose.yaml
curl -L -o .env.example https://raw.githubusercontent.com/leexgone/StockAgent/main/.env.example
cp .env.example .env    # 填入模型与 IM 凭据（空 key 也能起：Agent 离线但服务不瘫）
docker compose pull && docker compose up -d
# → http://127.0.0.1:8080
```

双镜像 `ghcr.io/leexgone/zimu` + `zimu-datafetch`（linux/amd64 + arm64）；数据落命名卷 `zimu-data`（账本/人格/记忆/上传全在卷内）；微信扫二维码登录、飞书凭 env 凭据直接接入（无登录步骤）、智能体 Python 依赖扩展、备份与升级流程见 [docs/08-release.md](docs/08-release.md)。

## 裸机开发形态（贡献者）

**当前阶段**：P1–P6 全收官——MVP 垂直切片 2026-11-27 达成（NAS 容器连续 5 个交易日端到端实跑 + 无人值守一周），正在推 P7 增强线。P4 数据管道与存储、P5 前端移植（七屏全接真实数据）均已完成；`design/` 原型已冻结（2026-10-30），保留为设计参照与像素/交互验收基准。逐阶段任务、验收与拍板记录在 [docs/06-roadmap.md](docs/06-roadmap.md) 与 [docs/07-backlog.md](docs/07-backlog.md)，**本页不追更进度**。

技术路线定案见 [ADR-0005](docs/decisions/0005-tech-route-rust-robit-react-sidecar.md)：Rust + [robit](https://github.com/leexgone/robit) agent 基建 / React + Vite 前端 / Python 行情 sidecar / SQLite。真值链一条：**sidecar 取行情 → `zimu-market` 适配降级 → `zimu-domain` 出数字 → `zimu-store` 落库 → REST/SSE 界面 + IM 三通道（微信 / 飞书 / QQ）推送**。`docs/03` 全部数字口径落成两份纯函数实现——Rust（`zimu-domain`）与 TS（`frontend/src/domain/`），跑同一份黄金测试向量全绿；界面拿到的派生数字一律来自服务端，前端不自算第二套。

```powershell
# 运行（生产形态：后端托管前端构建产物，单端口）
cd frontend; npm install; npm run build
cd ..\backend; cargo run -p zimu-server   # → http://127.0.0.1:8080（workspace 多 bin，必须带 -p）

# 行情 sidecar（/api/market/* 需要；缺席时行情端点降级 503，持仓/会话照常）
cd datafetch; uv run uvicorn zimu_datafetch.server:app --host 127.0.0.1 --port 8300

# 开发形态：前端热更新（5173，/api 反代 8080），细节见 backend/README.md

# 口径测试：两边跑同一份 fixtures/golden/（改口径先改 docs/03 与 fixtures）
cd backend; cargo test -p zimu-domain     # Rust 领域库
cd backend; cargo test -p zimu-store      # 存储层：录入事务 / 校验拒绝 / 重启不丢 / 行情回写
cd backend; cargo test -p zimu-market     # 行情适配器：契约模型 / 市场时钟 / 当日 bar 合成 / 错误映射
cd backend; cargo test -p zimu-server     # API 集成 + 契约：数字与 domain 逐位等价 / sidecar 降级 / 样例响应过 schema（离线）
cd backend; cargo test -p zimu-agent      # agent 工具链 + 调度引擎：黄金向量端到端 / 打分留档 / Skill 加载 / 模拟盘中触发预警与 15:05 盘后链（离线）
cd frontend; npm test                     # TS 共享层（vitest）
cd frontend; npm run gen:api              # 契约变更后再生成 TS 类型（docs/api/openapi.json → src/api/schema.d.ts）
cd datafetch; uv run pytest               # 行情 sidecar：兜底链/熔断/限频/缓存（假源离线）
cd datafetch; uv run python live_smoke.py # sidecar 联网冒烟：真实通道 + 故障注入验收
```

```bash
python -m http.server 8000 --directory design   # 原型：或直接双击 design/index.html
# → http://localhost:8000/
```

## 目录

| 路径 | 内容 |
|---|---|
| `backend/` | Rust 服务（Cargo workspace，六 crate）：`zimu-server`（axum 主服务——health + SPA 静态托管 + Agent SSE 会话 + Web 文件上传 + 会话档案/重置 + 通道绑定管理 + 持仓/行情/建议/预警/快照 API + OpenAPI 契约；bin 侧启动调度器与微信/飞书/QQ 三 IM 通道，Ctrl+C 逐通道优雅关闭）、`zimu-agent`（agent 应用层：领域工具 16 件 + robit 标准工具面 + Skill 加载 + 刷新链服务 + 调度预警引擎 + 唯一装配线 `assembly::AgentCore`，Web/IM/CLI 共用）、`zimu-domain`（`docs/03` 全部数字口径的**唯一 Rust 实现** + 黄金向量测试；含 `advice` 打分、`alert` 预警判定、`fmt` 千分位纯排版；零依赖纯函数库）、`zimu-store`（存储层：SQLite 十表 + user_version 逐版迁移 + 录入事务 + 持仓直接维护留痕 + 行情回写 + 建议/预警/快照/推送/自选/会话档案/绑定读写；只复用 domain 校验，不新定义口径）、`zimu-market`（sidecar 唯一消费入口：类型化契约 / 降级三分类 / 市场时钟 / 当日 bar 合成 / 行业映射缓存）、`zimu-agent-cli`（Agent 调试 REPL）；细节见 `backend/README.md` |
| `skills/` | Agent Skill 模板四份（robit 约定）：盘后复盘 / 盘前关注 / 建议生成 / 组合诊断，内嵌 `03` 口径引用、免责边界与「文案数字必须原样取自工具返回」硬规则；ADR-0021 起兼任**播种源**——应用初始化把系统技能播种进 `<working_dir>/.robit/skills/`，运行时加载单源在那个目录，用户可自增技能 |
| `frontend/` | React + TS + Vite 生产前端，**七屏全接真实数据**：index 工作台 / dashboard 总览仪表盘（手写 SVG 图表 `components/charts/*`，批量日线走 store 分批池限并发）/ holdings 持仓管理（加减仓抽屉 `TradeDrawer` 实时试算 + ADR-0009 直接维护与维护记录）/ analysis 分析建议（读 `/api/advice` 留档原值，无留档走诚实空态）/ chat 智能问答（真实 Agent SSE `ChatPanel` + 文件上传 + `/context` 回执卡 + 回合取消，会话真值在服务端）/ diagnosis 组合诊断（`perf` 黄金向量字段 + `volSynth` 再平衡测算）/ wechat 助理接入（微信 / 飞书 / QQ 三通道状态只读 + 绑定管理 + 全通道推送日志，ADR-0017 / ADR-0033）；`src/domain/` 为 TS 领域共享层（镜像 `zimu-domain`，跑同一份黄金向量），`src/api/schema.d.ts` 由契约生成（`npm run gen:api`，不手改），工程约定 ADR-0008——路由表 `src/routes.ts` + openapi-fetch 客户端 `src/api/client.ts` + zustand store 按域拆；设计令牌在 `src/styles/tokens.css` |
| `datafetch/` | Python 行情 sidecar（uv + FastAPI + akshare/baostock）：`zimu_datafetch/` 包五端点 `/quote` `/kline` `/cb_list` `/calendar` `/sector_map` + 兜底链/熔断/限频/缓存 + `DfError` 错误契约（主源故障降级不崩）；仅监听容器网络 8300，由 `backend/crates/zimu-market` 唯一消费；两阶段构建，镜像 441MB、非 root（ADR-0018 D1） |
| `deploy/` + `compose.yaml` | Docker 发布基建（ADR-0018）：双镜像 Dockerfile + entrypoint（幂等播种人格/config，镜像版本变化按卷内版本戳强刷系统技能）+ 配置模板；仓库根 compose 一键起、`.env.example` 凭据模板（**凭据单通道**：只走根 `.env`） |
| `.github/workflows/` | CI 门禁（前端漂移守卫 + 后端全 workspace + datafetch 双架构 + 镜像构建）与 tag 驱动发布流水线（四处版本字段守卫 → 双架构矩阵 → GHCR manifest 合并 → 容器冒烟 → GitHub Release） |
| `design/` | 界面原型（**P5-T3 已冻结 2026-10-30**：设计参照与像素/交互验收基准，生产实现在 `frontend/`，原型只保留不再新增功能）——7 个页面 + 共享样式/数据/图表层，说明见 `design/README.md` |
| `fixtures/golden/` | 黄金测试向量：数字口径的权威样例集，Rust 与 TS 两边跑同一份——**11 组 126 用例**：`recalc` 5 / `fees` 7 / `dilution` 7 / `discipline` 11（仅 Web 端测算展示，ADR-0024 起不进智能体）/ `lot` 20 / `price_limit` 28（含北交所 ±30% 与沪 B 股反向锚）/ `perf` 5 / `vol_synth` 6 / `advice` 11 / `alerts` 17 / `bench` 9；schema 见 `docs/03` 附录，逐组随哪个 ADR 增删的历史记在 `docs/06-roadmap.md` 与 `docs/07-backlog.md` |
| `fixtures/api/` | API 响应样例（P4-T5）：每端点一份提交样例，契约测试对其过 OpenAPI schema 校验；前端可直接当 mock |
| `docs/` | 产品规格与工程规范：范围、界面、业务口径、数据契约、设计系统、路线图、待办、发布运维；`docs/api/openapi.json` 为机器可读 API 契约（由代码生成，永不手改，见 `04` 附录 C） |
| `docs/decisions/` | 决策记录（ADR）—— 每个「为什么这样做」都留档；已接受的原文不改写，后续变化用 dated 补记 |
| `CLAUDE.md` | 给 AI 编码代理的工程约定与边界（只留动手会用到的东西，历史不复述），动手前先读这个 |

## 原型包含的界面

`design/` 七屏（已冻结，仅作设计参照与验收基准）；生产侧同名七屏在 `frontend/`，全部接真实数据：

| 界面 | 职责 |
|---|---|
| `index.html` | 工作台入口：随时段变化的问候、资产快照、界面导航、待决事项 |
| `dashboard.html` | 总览：净值 vs 沪深300、当日盈亏归因、待处理预警、持仓走势、收盘摘要 |
| `holdings.html` | 持仓：明细/排序/筛选，加减仓抽屉（整手与涨跌停校验、费用、摊薄成本、仓位重算） |
| `analysis.html` | AI 建议：结论 + 得分 + 置信度、四维拆解、30 日 K 线、分笔执行计划、风险自陈 |
| `chat.html` | 问答：结论 / 为什么 / 怎么做三段式回答，附依据来源与追问 |
| `diagnosis.html` | 组合诊断：风险指标、回撤水下曲线、行业集中度与 HHI、再平衡清单 |
| `wechat.html` | 微信接入：通道与降级、推送、绑定、卡片模板、推送日志（原型语义；生产侧订阅体系 2026-11-29 拍板**不做**，助理接入屏就是固定三条推送如实展示） |

## 文档地图

改原型之前，按需读：

- `docs/01-vision-and-scope.md` —— 做什么、不做什么、合规边界
- `docs/02-screens.md` —— 每屏模块与数据依赖
- `docs/03-domain-rules.md` —— **口径手册**：整手、费用、摊薄成本、涨跌停、仓位纪律、波动测算、数字排版（附录＝黄金向量 schema）
- `docs/04-data-contract.md` —— `window.ZM` 数据契约，接真实数据时唯一的替换边界
- `docs/05-design-system.md` —— 视觉令牌、红涨绿跌语义、断点
- `docs/06-roadmap.md` / `docs/07-backlog.md` —— 阶段计划与已知问题（B 一致性 / C 待决策 / R 框架反馈）
- `docs/08-release.md` —— 发布与运维：compose 部署、镜像升级与回滚、微信登录、备份、智能体 Python 依赖三层
- `docs/decisions/` —— ADR：文档先行、零构建原型、演示数据边界、技术路线（Rust + robit + React + sidecar）、Docker GHCR 发布等

## 三条硬约定

1. **页面上不写死数字。** 总资产、盈亏、占比、集中度等一律从持仓与净值序列派生，避免文案与图表互相打架（生产侧派生数字以后端为唯一真值）。
2. **原型共享派生逻辑只能放在 `design/assets/data.js`。** 页面不得各自往全局对象上补函数（已有跨页引用踩坑，见 `docs/07-backlog.md`）。
3. **`design/` 原型不引入构建、框架与第三方依赖**；正式前端按 ADR-0005 在 `frontend/`（React + Vite）——迁移已于 2026-11-17 七屏齐时完成，原型保留为参照，改动一律走 `frontend/` 与 `docs/`。

## 免责声明

本项目不对接任何交易系统：程序不连券商接口、不代提交委托，**每一笔委托仍需你本人确认**（账户数据只是快照账本，ADR-0012）。接入真实行情后，建议数字由服务端规则函数产出（`zimu-domain::advice`，口径见 `docs/03` §10），模型只负责文案、不转写数字；每条建议都带目标价、止损、失效条件与风险自陈。文案中的 `conf` 指**样本内信号一致性**，不是胜率，不得读作收益承诺。全部内容仅供参考，**不构成投资建议**。

## 许可

Apache-2.0，见 `LICENSE`。

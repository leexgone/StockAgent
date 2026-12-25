# 08 · 发布与部署（Docker · ADR-0018）

子木的发布形态 = **Docker 双镜像 + docker compose 一键起**（ADR-0018）：

| 镜像 | 内容 | 端口 |
|---|---|---|
| `ghcr.io/leexgone/zimu` | zimu-server（axum + 前端静态产物 + Agent）+ robit-wechat 登录 CLI + 智能体 Python 数据环境 | 8080 |
| `ghcr.io/leexgone/zimu-datafetch` | 行情 sidecar（FastAPI + akshare/baostock，无状态零落盘） | 8300（仅容器网络，不映射宿主） |

发布由 GitHub Actions tag 驱动：push `v*` → 版本守卫 → 测试门禁 → amd64/arm64 原生矩阵构建 → GHCR manifest 合并 → 容器冒烟 → GitHub Release。维护者流程见 §8。

## 1. 快速开始

前置：Docker（Docker Desktop 或 Linux docker engine + compose v2）。

```bash
# 取 compose 与 env 模板（或克隆仓库）
curl -LO https://raw.githubusercontent.com/leexgone/StockAgent/main/compose.yaml
curl -L -o .env.example https://raw.githubusercontent.com/leexgone/StockAgent/main/.env.example
cp .env.example .env        # 填入凭据（见 §2；空 key 也能起，Agent 离线但服务不瘫）
docker compose up -d
# → http://127.0.0.1:8080
```

- 端口缺省 **127.0.0.1:8080**（内网监听面，ADR-0005）；局域网/反代自行改 compose `ports`（公网暴露前请自加鉴权——服务本身无鉴权，IM 信任边界 = 绑定白名单）。
- 数据落**命名卷 `zimu-data`**（/data）：zimu.db、.robit/（config/人格/技能/记忆/日志/微信 state）、media/、images/ 全在卷内。
- 首跑 entrypoint 自动播种 `.robit/config.toml`（示例模板）与 `.robit/prompts/agent.md`（子木人格），**永不覆盖已有文件**；系统技能（四模板，P7-T10 起含 diagnosis-report）由**应用初始化**（AgentCore 装配，非 entrypoint）播种进 `.robit/skills/`——同样缺则播种永不覆盖（**新增技能目录对既有卷自动补播**，无需手工动作；改过的既有模板不刷新），用户可在该目录自增技能（ADR-0021）。人格文件同理（**镜像版本变化除外**——见下「升级」节版本戳强刷，ADR-0021 补记）。
- 健康：`curl http://127.0.0.1:8080/api/health`——恒 200 只做存活探针；`agent_online`/`static_ready`/`qq_online`/`wechat_online`/`feishu_online` 与对应 `_enabled` 读响应体判断降级面。

**Docker Desktop（Windows/macOS）**：命名卷缺省即可，勿改 bind 挂载（gRPC-FUSE/9p 上 SQLite WAL 锁语义有风险）。
**Linux 服务器/NAS**：命名卷缺省即可；若偏好 bind 挂载 `./data:/data`（compose 内有注释备选），v0.1.2 起容器以 root 运行、`mkdir data` 即可无需 chown（UGOS 等 NAS 的 bind 翻译层 chown 静默无效，ADR-0018 D5），并知悉 bind WAL 锁风险。安全约束：仅内网端口、不挂 docker.sock、不给 privileged。

## 2. 配置：.env 与 config.toml

**凭据单通道纪律（ADR-0018 D8）**：容器部署凭据**只放 compose 根 `.env`**（env_file 注入容器 env）。**不要在卷内 `/data/.robit/` 放 `.env`**——robit 的 .env 加载会无条件覆盖容器环境变量，双通道并存时真相不可预测。

`.env`（模板 `.env.example`）：

| 变量 | 用途 |
|---|---|
| `DASHSCOPE_API_KEY` | 对话模型（通义千问，OpenAI 兼容面） |
| `BAILIAN_API_KEY` | 生图模型（通义万相） |
| `ZIMU_QQ_APP_ID` / `ZIMU_QQ_APP_SECRET` | QQ 机器人凭据（启用 QQ 通道才需要） |
| `ZIMU_FEISHU_APP_ID` / `ZIMU_FEISHU_APP_SECRET` | 飞书机器人凭据 = **企业自建应用**的 App ID / App Secret（启用飞书通道才需要，ADR-0033 D3） |
| `# ZIMU_SCHEDULER_DISABLE=1` | 可选：停用调度器（设**任意值**即停用） |

微信**无需 env**——bot_token 由扫码登录落 state 文件（§3）。飞书相反：**凭据只能来自 env + config 的 `[channels.feishu_bot]`**，没有扫码产物、没有 state 文件、没有停服约定。

`config.toml`（卷内 `/data/.robit/config.toml`，首跑自 `deploy/config.example.toml` 播种）：模型/provider/生图参数；凭据一律整串 `${VAR}` 占位（展开消费容器 env），**永不写密钥字面量**。通道开关 `[zimu.channels] qq/wechat/feishu` 缺省 **false（fail-closed）**——填好凭据后翻 true 并 `docker compose restart zimu`。飞书凭段落 `[channels.feishu_bot]`（`app_id` / `app_secret`，可选 `domain`、`edit_min_interval_ms`、`[channels.feishu_bot.rate_limit]` 子段；缺省即飞书口径，**本节无 `deny_unknown_fields`——键名写错静默失效**，§7）。`auto_approve=true` 是 ADR-0014 拍板缺省（工具自动执行，纪律是唯一软约束）；重开确认须先补 docs/07 C13。

- **单实例纪律（飞书）**：**同一个 `app_id` 同一时刻只允许一个实例持有该凭据**。飞书长连接是集群模式不广播（每应用 ≤50 连接），多实例并跑只有其一随机收到事件——其余实例日志里照样「已连接」、实际一条消息都收不到；且本服务是嵌入库消费，**库层不持目录锁**（robit 的 `DirectoryLock` 只在它自己的 bin 里），进程间没有任何互斥（ADR-0033 D5）。调试要么另建一个应用，要么先 `docker compose stop zimu`。这是 2026-12-02 微信扫码顶掉生产（`-14`，`07` C23⑤）的同一种坑，只是飞书这次的信号更安静。当场判据 = 启动日志那条带 `app_id` 与 `app_secret_fp` 的 INFO（凭据不可逆短指纹，只进运维日志）：两处指纹相同即同一份凭据。

## 3. 微信登录（Docker 形态，停服约定照旧 ADR-0017 D3）

```bash
docker compose stop zimu                                    # 停服（state 非原子写，硬约定）
docker compose run --rm -it --no-deps zimu robit-wechat login   # 终端二维码扫码（WORKDIR=/data，-w 可省）
docker compose start zimu
```

- 登录成功 → bot_token 落卷内 `.robit/wechat-state.json`；`[zimu.channels] wechat=true` 时服务启动即连。
- **token 失效后**（errcode -14）：adapter 静默、服务进入 60s 只读探测态——此时**不停服重扫也安全**，扫完 ≤60s 自动重建连接（ADR-0017 D4）。
- 绑定会话：Web「助理接入」屏待绑定列表一键绑定（ADR-0017 D3 补记）；未绑定来消息静默丢弃（fail-closed）。
- QQ 通道无交互登录：.env 凭据 + config 开关即可。
- **飞书没有登录步骤**（对照写在这里，别照抄本节）：不需要 `compose run ... robit-<x> login`，镜像里也没有它的登录 CLI——`.env` 两项凭据 + `[zimu.channels] feishu=true` + 重启即连（`[channels.feishu_bot]` 键名与缺省见 §2 与播种模板；租户 token 由框架缓存自刷新，故无顶号、无停服约定）。

## 4. 智能体运行时依赖（ADR-0018 D12）

智能体持 bash/write/edit 标准工具面（自动执行，ADR-0014），解析上传的 Excel/CSV 依赖 Python 数据环境——三层支持：

1. **开箱即用（烘焙层）**：镜像内置 `/opt/agent-env` venv（PATH 已含）——`pandas` / `openpyxl`（.xlsx）/ `xlrd`（.xls）/ `charset-normalizer`（CSV GBK 编码探测）。智能体 bash 里 `python3` 直接命中。**烘焙层不含 pip**（自 2026-12-03 起，`07` B22）：装包只有下面第 2 层那一条持久路径，`pip` 命令在镜像里不存在属预期，不是故障。该层依赖**不钉版本**（2026-12-03 拍板，`07` B22 关闭挂号半边）：裸名 `pip install` 让镜像内容随构建日期漂移，这是**有意接受**的——四件套只服务智能体读写数据文件，账户数字的口径真值恒在 `zimu-domain` / `src/domain/` 两侧，不经这层；承诺的是行为（import + xlsx/GBK-CSV 往返实测），不是字节级复现。真要复现某个镜像内容，取该 tag 的 GHCR digest 按 digest 拉。
2. **自助扩展（持久层）**：需要额外包时，在卷上自建 venv（容器重建不丢）：
   ```bash
   python3 -m venv /data/.venv-agent
   /data/.venv-agent/bin/pip install <package>
   # 之后用 /data/.venv-agent/bin/python 执行
   ```
   非 root 可行、不受 debian PEP 668 限制；只装可信包（供应链纪律与 ADR-0014 信任模型一致）。新建的 venv 自带 pip（来自系统 `python3-venv`，与烘焙层无关）。
3. **系统级依赖（重建层）**：apt 包**重建即丢**（v0.1.2 起容器以 root 跑，运行时其实装得上，但下次 `compose up` 就没了）——要固化就派生镜像叠加：
   ```dockerfile
   FROM ghcr.io/leexgone/zimu:latest
   USER root
   RUN apt-get update && apt-get install -y --no-install-recommends <pkg> && rm -rf /var/lib/apt/lists/*
   USER zimu
   ```
   compose `image:` 改指派生镜像即可。

## 5. 数据卷与备份

卷内即全部真相：`zimu.db`（账本/会话档案/绑定）、`.robit/`（config/人格/技能/记忆/robit.db IM 会话/日志/微信 state）、`media/`（上传与附件）、`images/`（生图产物）。

```bash
docker compose stop zimu        # 静默后备份（SQLite WAL 一致性）
docker run --rm -v zimu-data:/data -v "$PWD":/backup alpine tar czf /backup/zimu-data-$(date +%F).tar.gz -C /data .
docker compose start zimu
```

- 微信 state 含凭据——备份文件按密钥纪律保管，**永不入库/上传**。
- 飞书**没有含凭据的 state 文件**要备份（上一条纪律不适用）：凭据只在根 `.env` 与卷内 config 的 `[channels.feishu_bot]`，随卷/随 env 一起备即覆盖到；它也没有「运行期被并发写坏」这条风险面。
- 日志：robit 日志落卷内 `.robit/logs/`（robit 自带 retention 清理）；容器 stdout 日志由 Docker json-file 驱动管（可配 max-size）。
- 恢复：停服 → 解包回卷 → 起服。

## 6. 升级

```bash
docker compose pull && docker compose up -d
```

- 数据卷原样保留。**播种版本戳强刷（ADR-0021 补记 2026-11-28）**：entrypoint 比对镜像 `/app/VERSION` 与卷内 `.robit/zimu_seed_version`——同版本重启不动卷内资产；**镜像版本变化（或卷内缺戳的旧卷首跑）自动强制刷新** `prompts/agent.md` 与系统技能目录（删后由应用初始化重播种新版），用户自增技能不受影响。⚠️ 意味着版本升级会覆盖你对**人格与系统技能**的本地修改——深度定制过就把改动挪到自己的技能目录（自增名字不撞 `/app/skills/*` 清单即安全）。`config.toml` **永远不属于强刷范围**：新版默认配置段如需采用，仍对照 `/app/defaults/config.example.toml` 手工合并。
- 技能语义并入上条版本戳强刷：同版本重启**不覆盖**卷内任何技能（含改过的系统技能与用户自增）；版本变化时系统技能目录整组刷新（旧版点删手工流程退役）。
- **计划任务（ADR-0022，robit 0.7.0 M1，仅 IM 通道）**：新装自 example 缺省启用；**既有卷须手工补节**——编辑 `/data/.robit/config.toml` 追加：

  ```toml
  [app.schedule]
  enabled = true
  ```

  然后 `docker compose restart zimu`（播种永不覆盖，升级不会自动加这一节）。启用后微信/QQ 绑定会话可自然语言创建提醒/周期任务 + `/schedule` 直管；Web/CLI 工具如实报不可用（robit 0.8.0 的 M2 Web 接线件不消费，ADR-0022 补记）。人格计划任务纪律条同款不覆盖语义——可选对照 `/app/defaults/agent.md` 手工合并（工具描述自带核心纪律，不合并也能用）。停用 = `enabled = false` 重启即全关。
- **LLM 超时/重试（robit 0.8.0 起）**：默认生效、**无需任何动作**——挂起请求不再永久卡死（首包 60s / 流空闲 90s 守卫 + 瞬时错误退避重试 3 次）。想自定义重试参数可在卷内 config 追加可选节 `[app.retry]`（`max_retries` / `initial_backoff_ms` / `max_backoff_ms`，缺省即文档默认；超时两层为固定值不吃配置）。
- **`/context` 上下文自省（ADR-0030，`07` C18 关闭）**：三条通道都有出口，零配置。微信/QQ 直接发 `/context`（可带 `detail` / `json`）——robit-chatbot Manager 本地读快照回复，**不占对话档案、不等回合**，Agent 正忙照样答；Web 聊天屏同样吃这条命令，线程里出一张「上下文快照」卡（窗口占比、距截断余量、还能撑几轮、本回合步数/工具数——`steps / max_steps` 就是上面那条 `[app] max_steps` 的实际生效值，改配置后敲一次 `/context` 即可确认它真的生效了）。命令与报告都不写会话档案，所以**刷新后卡片消失属正常**；`/context` 也不消耗模型回合、不进上下文。
- **建议链批量（ADR-0029，`07` C20 关闭；已随 v0.1.13 发布）**：`calc_advice` / `finalize_advice` 支持一次调用多标的（≤10），「把持仓都跑一遍建议」从 2N 轮 LLM 往返压到固定 **2 轮**——下条那个步数闸门因此不再是建议链的瓶颈。行为变化两处：① 两件工具的**返回形状统一为批量信封** `{results[], count, advised|archived, failed, note}`（单只也给一条元素的数组），只影响模型读法，HTTP 契约与界面零变化；② `/建议` 技能模板升 **v1.3.0**（新增「批量口径」段：一轮出数一轮归档、每条四要素齐、数字不得跨标的借用、超 10 分批）。两者同镜像到位——镜像版本变化触发 §6 版本戳强刷刷新系统技能，不会新代码配旧模板。留档形态不变：仍一只一行 `advice_history`，analysis 屏读法不受影响。**建议升级后走查一次**：微信/QQ 里说「把持仓都跑一遍建议」，看是否两轮收口、逐只留档行齐全（含某只日线缺失时其余照常、失败那条如实报缺失）。
- **单回合步数上限（robit 0.9.0 起 `[app] max_steps` 真正生效，docs/07 R18）**：升级本身不改行为——卷内 config 历来写的 `max_steps = 20` 与旧硬编码同值。要让长链任务（多标的批量建议、附件多步解析）跑得更久，编辑 `/data/.robit/config.toml` 把该值改大（如 `50`）后 `docker compose restart zimu`（卷内文件播种永不覆盖）。**两闸并存**：步数上限（一步 = 一次 LLM 调用 + 它那批工具）与 `[app.context] max_tool_calls_per_turn`（缺省 30，回合内工具调用总数）——每步只调一个工具先撞前者，每步并行调多个才可能先撞后者。**触顶不再是故障**：旧形态那条「❌ Error: Agent internal error: Max iterations reached (20)」已退役，改为中文提示收尾（含已消耗步数/调用数，回「继续」接着做），并落 `warn` 日志（此前该分支零日志，事后无从查起）。
- **IM `/stop` 与 Web「取消」（robit 0.9.0 起两侧都真生效；Web 半边随 ADR-0031 接通）**：微信/QQ 会话里发 `/stop` 可掐断进行中的回合（此前只是往队尾塞消息、要等整回合跑完），零配置零动作；chat 屏输入行的「取消」按钮现在走 `Agent::turn_cancel()` 句柄**真的停**（不再发起下一次模型调用、不再跑尚未开跑的工具批次），并按结果分档回话：202 已停止、409 当前没有进行中的回合、503 智能体已退出。**共同的如实边界**：正在执行的**那一批工具会跑完**（框架没给 bash 接进程级 kill），所以取消长批量取数时仍要等当前这批收口；已流出的正文保留并留档，尾部带「已取消本回合」标记。空闲误按不会把会话打死。
- **微信「正在输入」（robit 0.10.0；子木接线随 ADR-0032，`07` R13⑦ 全链收口）**：升级后**零配置生效**——微信绑定会话里发消息，智能体回合进行中客户端显示「正在输入」，回复送达 / `/stop` 取消即灭，关停硬 abort 时代灭灯（此前该灯实测能常亮 87s）。走独立 sendtyping 端点：**不占消息反刷配额**、不产消息、不进会话档案、不影响推送链；缺省 10s 续亮一次，连续 3 次失败自动熔断降级并落 `warn`。想关掉，编辑 `/data/.robit/config.toml` 追加后 `docker compose restart zimu`（卷内 config 播种永不覆盖）：

  ```toml
  [channels.wechat_bot]
  typing = false            # 或 typing_refresh_secs = 0 → 只发一次不刷新
  ```

  QQ 端不受影响（官方 Bot 无 typing API，`supports_typing = false`）。同批 weixin-agent 协议层改为镜像内置（vendored）：**卷内 `wechat-state.json` 格式未变，无需重新扫码**；镜像内登录 CLI 同步升 0.10.0（`deploy/docker/server.Dockerfile`，此前落后 lib 两版）。走查一次即可：微信发一句会触发多步工具的话，看输入状态是否点亮、回复后是否熄灭。
- **sidecar 镜像瘦身（`07` B21，2026-12-03；自 v0.1.15 起生效）**：`zimu-datafetch` 体积 **1.18GB → 441MB（−63%）**，两步——① 单阶段改两阶段构建（去掉 uv 解包缓存层、`chown -R` 造成的 venv 重复层、运行时用不到的 uv 二进制）；② 依赖面剔掉 akshare 硬拉的第二个 JS 引擎 `akracer`（32MB，全 venv 零 import，还与 mini-racer 争同一个 `py_mini_racer/__init__.py`；用 ADR-0018 D10 同款 `override-dependencies` 永假 marker 剔除），并把 `httpx` 从运行时依赖归位到 dev 组（生产代码零 import，只有 `fastapi.testclient` 用）。**部署侧无任何动作**：仍非 root（uid 1000）、仍无卷零落盘、端口与健康检查不变、行为逐字一致——本地与已发布 `latest` 并跑对拍：新浪股票/ETF/指数日线、交易日历、baostock 双兜底、实时三通道降级、全挂 502 契约、转债链九只标的逐字同结果。⚠️ 一条运维变化：`datafetch/live_smoke.py` 用 TestClient（需 httpx），**改在宿主 `uv run` 跑**（照旧，dev 组在），别指望在生产容器里跑它。**另修一处版本谎报**：sidecar `__init__.py` 的 `__version__` 历来不在同步清单内，`/healthz` 自报恒为 0.1.0（真实已 0.1.14）——该字段已列为发版**第四处版本字段**并纳入 release 版本守卫（ADR-0018 D4 补记），自 v0.1.15 起 `/healthz` 报的即是真实版本。NAS 上 `docker compose pull` 后旧层会自动回收，如需立即腾空间：`docker image prune`。
- **server 镜像烘焙 Python 层剥掉 pip（`07` B22 / ADR-0018 D12 补记，2026-12-03；自 v0.1.15 起生效）**：`/opt/agent-env` 里不再有 `pip` / `setuptools` / `pkg_resources`（同层删除，那条 RUN 实测 **233 → 212MB**；整镜像预计 368 → 约 347MB，最终以 CI 产物为准）。**行为变化一处**：智能体在容器内敲 `pip install X` 自此报「命令不存在」——有意为之，PATH 前置的那个 venv 容器重建即丢，装包只剩卷上持久那条 `/data/.venv-agent`（§4 第 2 层；`python3 -m venv` 由系统 stdlib + `python3-venv` 提供，不受影响，`which python3` 仍指烘焙层）。**已在卷上自建 venv 的部署零动作**，包与解释器路径照旧；排查表加了对应一行。
- **IM 推送与预警文案数字带千分位（`06` P7-T26，随 v0.1.15）**：`总资产 290,362.30`、`当日盈亏 +1,234.56（+0.43%）`、预警正文 `现价 1,437.00 低于成本 1,500.39`——**纯排版**：只插分隔符，数值与小数位一律不变（剥掉逗号即得改前输出，两侧各有等价单测钉死这条不变式）；涨跌幅 / 仓位% / 集中度 / 倍数 / 持仓天数**不加**（比率分组属另一口径，未开）。分组做在**服务端产出点**，Web 界面读同一 `text` 字段自动同步，robit 出站表格投影与长度守卫不认逗号故天然幂等；智能体复述同口径（人格与四技能模板各加一条数字纪律，随 §6 版本戳强刷进卷）。**历史 `alerts` 留档不回改**——留档原值即当时输出，旧行仍是裸数字。NAS 侧零动作。
- **服务端日志可见性与按日切文件（robit 0.11.0；`07` R3 补记 / R21 闭环、R20 部分闭环，第九轮回路，随 v0.1.16 发布）**：两条都是运维侧的直接变化，**部署零动作、无需重新扫码**（`login.rs` / `state.rs` 只动文案，`wechat-state.json` 格式未变；镜像内登录 CLI 随 lib 同步 0.11.0）。① **`.robit/logs/robit-YYYY-MM-DD.log` 自此真按本地日期切**——此前文件名在进程启动时定一次、用到进程结束，长跑容器把多日记录堆在启动日命名的文件里（实测 `robit-2026-12-01.log` 内含 61 行 12-02 记录），按日期取日志会拿到空文件或错日文件；清理也自此不只跑在启动时（每次跨日轮转再清一次，`log_retention_days` 对长跑进程真正生效）。② **IM 平台 crate 的日志进来了**：`robit_wechat` / `robit_qq` 与其余 `robit_*` 由「只剩 ERROR」变为按 `[app] log_level`（缺省 info）放行，于是出站被服务端拒绝（`ret=-2`）那条 WARN 现在自带判据——`recent_sends_in_window` 对 `window_sends`、`segments_sent` / `segments_total`、`context_token_present`（布尔，token 值不可能落盘）；顶号（`errcode=-14`）那条 error 补 `context_token_peers` / `sync_buf_len` 计数。**三点如实提醒**：① **`-2` 同码两族**（`07` R22，2026-12-07 定案）——主族是 **`context_token` 过期**：当日第一条出站就被拒、本地窗口只占 1/10、用户入站后同 peer 立刻发得出去 ⇒ 这一族**等冷却和重启都无效，唯一解是主人先在微信里说一句任何话激活会话**（想让早晨的预警必达，就在开盘前跟它打个招呼）；次族才是 R14 那种真突发反刷。② 突发族的服务端计数键**仍未证实**（robit 探针待做，`07` R20），框架文案里的「分钟级自愈」已退役——观测区间是分钟级到小时级；③ 想让某个 crate 安静些**别用 `RUST_LOG`**（非空即整体让位，robit 白名单一条都不加载，须把 `zimu_*` 与 `robit_*` 全点名），走代码里的 `LOG_TARGETS` 与 `additional_directives`。**走查两条**：重启后日志里应首次出现 `Starting WeChat iLink Bot long-poll loop`；跨 00:00 长跑一夜后 `logs/` 应出现两个日期文件、各只含当日记录。
- **微信出站拒绝的分族（robit 0.12.0；`07` R22 闭环，`06` P7-T28，随 v0.1.17 发布）**：`ret=-2` 不再一律当限流，两族两种处置——① **会话不可写**（`AgentError::ConversationNotReady{reason}`）：该 peer 的 `context_token` 太旧或会话过期 ⇒ **重试、重启、等冷却全都无效，只有主人在微信里先说一句任何话才解锁**；② **突发限流**（`RateLimited`）：真突发或本地预算排队 ⇒ 等冷却即可。`push_log` 的 `detail` 直接读得出族别（形如 `发送失败：platform conversation not ready (needs a new inbound message from this peer): API error: errcode=-2, errmsg=prepare failed`）。**运维上最有用的一句**：想让早晨 09:25 的预警必达，**开盘前跟它说一句话**（12-07 实测：66 小时未聊 ⇒ 当日首发即被拒；用户入站后 3.2KB 的回复秒过，随后手点主动推送也成功，同日 15:05 的调度摘要也自行送达）。**窗口 ≈ 24 小时滚动、不是自然日**：现网把区间钉在 **20h27m 仍通 / 24h43m 已死**——12-02 18:38 入站 ⇒ 12-03 零入站六发全绿、最后一发龄 20h27m 且跨午夜；12-08 同一天内 09:25（龄 **19h14m**）✅ 而 14:55（龄 **24h43m**）❌，锚点都是 12-07 14:11 那次入站。三次跨午夜存活 ⇒「午夜重置」彻底出局（旧的 38h47m / 66h 两个失败点只是上界的松弛版）。⇒ **运维口径 = 每天至少说一句，最好开盘前**：早晨聊过，当日 09:25 与 15:05 两点（跨度 5h40m）都落在 24h 内必达；**隔一整天没说话，下午那发就正好撞在 24h 线上阵亡**（12-08 活例：早盘 ✅、14:55 与 15:05 ❌）。容器隔夜重启既不修复也不破坏（12-07 与 12-08 同为 08:01 启动，唯一差异是年龄）。**升级当天一条注意**：年龄记在 state 新增的 `context_token_ms`，旧卷没有该字段 ⇒ 升到 0.12.0 后**到第一条入站之前 `context_token_age_secs` 是空的**（族别不受影响，靠 `errmsg` 已定）。两处附带行为变化：一次会话族被拒**不再冻结整个进程**的出站预算（旧版会起 120s 冷却，殃及此刻完全可写的其他会话），同一失效会话的后续主动推送**快速失败且不再烧发送配额**（robit 只在闸门翻转时吼一条 WARN ⇒ 日志一条、push_log 仍逐目标留痕）。部署零动作、**无需重扫码**（`wechat-state.json` 新增 `context_token_ms` 走 serde default，旧卷照常加载）。
- **飞书通道（ADR-0033 / `06` P7-T29，自 v0.2.0 起发布）**：新装部署从播种模板即有本节；**既有卷须手工补**（播种永不覆盖）——编辑 `/data/.robit/config.toml` 追加 `[channels.feishu_bot]` 的 `app_id` / `app_secret`（整串 `${ZIMU_FEISHU_*}` 占位）与 `[zimu.channels]` 的 `feishu = true`，`.env` 补那两个变量，再 `docker compose up -d`（env_file 变更 restart 不重读）。键名写错**静默失效**、不报错（§2 与 §7 那行）；**没有登录步骤**，起服即连。
- **飞书「正在处理」回执表情（robit 0.14.0；`07` R24 框架侧收口，ADR-0033 补记三，随 v0.2.0 发布）**：升级后**零配置生效**——飞书绑定会话里发一句话，**你那条消息上会出现一枚 ⌨️ 表情**，回合结束自动撤掉。它不是微信那种输入框临时状态：飞书开放平台没有 typing 端点，所以基座的 `set_typing` 在这一端渲染成消息上的表情回复，**会话内可见且不会自己过期**（框架用 `typing_hold_secs` 缺省 600s 兜底 + 优雅下线清扫；**进程被硬 kill 或断电可能残留一枚**，10 分钟内自摘，`docker compose restart` 走的是 SIGINT 优雅路径不残留）。**零新增权限**（`im:message` 单独就够加/撤，实测确认）、**不占出站额度**（reactions 是独立配额域，不挤占 5 QPS / 20 条每 30s 那组）。想关掉或换表情，编辑 `/data/.robit/config.toml` 的该节（播种永不覆盖卷内文件）后 `docker compose restart zimu`：

  ```toml
  [channels.feishu_bot]
  typing = false            # 或 typing_emoji = "OnIt" 换表情；typing_hold_secs = 0 → 不过期（不建议）
  ```

  **一个大小写陷阱**：官方表情表本身混排——`Typing` / `OnIt` / `THUMBSUP` 是合法值，`TYPING` **不是**；配错的后果是每次回执被 231001 拒掉然后该指示进程内停用（框架 WARN 点名键名一次，不挡启动）。生效值与节流参数同在启动那条 INFO 里（`typing_on` / `typing_emoji` / `typing_hold_secs`）。QQ 端不受影响（`supports_typing = false`，官方 Bot 无对应面）。走查一次即可：飞书发一句会触发多步工具的话，看徽章是否随回合出现、随回复消失，**顺带验掉 S8 主动推送**（点「把最后一条推送给我」，看推送日志那行 `feishu · chat_push · ok=true`——能对话不等于能推送）。**发版前本地真机两项都已过**（ADR-0033 补记四）：徽章按回合点亮/熄灭、主动推送正常；仍未验的是图片入站/出站文件、溢出续卡与错误码族映射。
- **子智能体（robit 0.17.0 / ADR-0034，`06` P7-T30，随 v0.3.0 发布）**：升级后**零配置即开**——缺省方向在框架侧（`[app.subagent] enabled` 未设 = 开），**既有卷没有该节也照样生效**（播种永不覆盖卷内 config，所以这次不需要手工补节才启用）。生效面：网页与三路 IM 的智能体可把自包含的子任务派给后台的子（并发缺省每会话 4 个、单子墙钟 900s），Web 线程里出现 `[子智能体 a1b2 · 已派发] …` 通知行，报告稍后经异步通知回灌并入档。**子木把委派面收窄为只读**（ADR-0034 D2）：子只持有行情与组合的查询七件，写账本、自选变更、文件与 shell 仍由主智能体亲自做——所以「让子去改账」这条路不存在，不是故障。想整机关闭，编辑 `/data/.robit/config.toml`（卷内那份，非模板）后 `docker compose restart zimu`：

  ```toml
  [app.subagent]
  enabled = false        # 重启即全关：subagent* 四件不注册、会话不挂上下文、提示词段不追加
  ```

  开启与关闭都是**配置面**动作，无需改代码、无需重新扫码。**两条注意**：① 无人值守的计划任务回合自此也具备派子能力，但授权没有扩张——它能派到的子同样只有查询件（ADR-0022「自主回合不扩张授权」由只读裁剪结构性兜住）；② 遇到「派了个什么都改不了的子」时先看这条裁剪，别怀疑上游——robit 注入的 `## Subagents` 提示词段按「子继承父的完整能力面」撰写，与本仓裁剪不同源，已挂 `07` R25 待框架收口。日志走查一条即可：派活后应出现 `[subagent] dispatched id=… child_tools=[…]`，那行的清单就是子真正能用的工具面。
- **交易费用可按券商实收录入（ADR-0035 / `06` P7-T31，随 v0.3.1 发布）**：三处用户可见变化，**部署零动作**——① Web 加减仓抽屉多一个开关「按券商交割单实收录入费用」，勾上后填佣金 / 印花税 / 过户费三项并选出处，**三项齐全才允许提交**（缺项即置灰按钮：系统不做「部分实收 + 部分估算」的混合口径）；不勾即按品种缺省估算，与升级前逐位一致。② 对话里可直接说「这笔按交割单实收，佣金 0、印花税 0、过户费 0」，`simulate_trade` / `record_trade` 接同一形状（CLI 同理）；免佣要**填 0**，不是留空——`0` 与「未给覆盖」是两回事。③ 流水卡与回执的费用行按来源标「实收 / 口述」，**估算不标注**（默认口径不刷屏）。**schema v7 = 纯增列** `trades.fee_source`（历史行 `NULL` 读回兜底 `model_estimate`、零回填），启动时 `migrate()` 自动执行、每版一事务。⚠️ 一条与记账有关的新增行为：覆盖合计与缺省表估算的差超过 `max(10 元, 成交额 1%)` 时，收据带一条**非拦截**提示（手抖把 5.00 写成 0.05 那一类）——落账照做，但宣读时会请你再核一遍交割单读数。**回滚已核实安全**：降到 v0.3.0 照样开库（`migrate()` 只对「落后于程序」报错，v7 > 6 不 bail；两版 `INSERT INTO trades` 均带显式列名），回滚期间新记的流水 `fee_source` 落 `NULL`，再升上来读回 `model_estimate`。动手前照 §5 那条命令在停服状态下备份一次 `zimu.db`。
- 构建门槛变化（**不改部署动作，只影响自编译者**）：robit 自 0.16.0 起全仓 edition 2024 并声明 `rust-version = 1.91`——自己 `cargo build` 的宿主需 rustc ≥ 1.91（CI 走 stable、镜像构建层早已满足）；这是**门槛**不是 API 破坏，公开 API 零改动。另 0.15.0 起提示词按 `AGENTS.md` 优先、旧名 `agent.md` 仍兼容——子木播种文件本批不改名，但**同一目录别放第二份 `AGENTS.md`**，它会压过人格文件（`backend/README.md` 记了这条纪律）。
- 版本真值：`/api/health` 的 `version` 字段 = 镜像版本（与 git tag 一致）。
- 回滚：compose `image:` 钉旧版 tag（如 `ghcr.io/leexgone/zimu:v0.1.0`）重新 up。**注意迁移只增不减**，降版能否开库取决于旧版是否带列名读写——`v0.3.1 → v0.3.0` 已核实安全（见上两条），更早的版本对请自行核对 `migrate()` 与 `INSERT` 形态。

## 7. 故障排查速查

| 症状 | 查 |
|---|---|
| 网页打不开 | `docker compose ps`；ports 是否 127.0.0.1（远程访问需反代或改绑定） |
| Agent 离线 | health `agent_online=false` → .env 模型 key / config providers；`docker compose logs zimu` |
| 行情 503 | datafetch 容器状态 / `docker compose logs datafetch`；server 缺 sidecar 降级不瘫是设计行为 |
| 微信不应答 | 绑定白名单（助理接入屏待绑定列表）；token 失效看日志探测态（§3） |
| QQ 不应答 | .env 凭据 + `[zimu.channels] qq=true` + 绑定；凭据闸门拒连看日志 |
| 微信收不到推送（页面正常、`push_log` 里那几行 ok=false） | 直接读 `detail` 的族别（自 robit 0.12.0 已分型，`07` R22）：**`conversation not ready`** = 该 peer 的 `context_token` 太旧/会话过期 ⇒ 等冷却与重启都无效，**主人在微信里先说一句任何话**即解锁（想让早晨预警必达就开盘前聊一句；新鲜度是滚动 **≈24h**——20h27m 验通、24h43m 验死，不是自然日，见上条）。注意 `detail` 有**两种形态**：同一 peer 的**首条**被拒带 API 原文（`errcode=-2, errmsg=prepare failed`），其后被闸门拦下的行只有 `WeChat refuses sends to … until it sends us a message`（**不含 errcode**）⇒ 按 `conversation not ready` 关键词匹配，别只 grep `-2`。；**`rate limited`** = 真突发或本地预算排队 ⇒ 等冷却即可；`reason` 若是 `session expired` 则发消息也不管用，需重新激活/重登。另看 robit 那条 WARN 的 `family=token_rejected` / `reason` 与 `recent_sends_in_window` 对 `window_sends` 佐证（`context_token_age_secs` 在升级后到首条入站之前为空）。若是 `-14` 三连 error 加 `Platform disconnected`，那是凭据被别处扫码顶掉，唯一解 = 停服重扫码 + 重新绑定（`07` R14 / R20 / R22） |
| 飞书一条消息都不收（页面显示在线、日志有「已连接」） | 先查**应用侧三件**（缺一即静默无入站，**飞书控制台都不报错**）：① 应用是否添加了**「机器人」应用能力**；② 「事件与回调」订阅方式是否为**使用长连接接收事件**；③ 事件列表里是否有 `im.message.receive_v1`（权限另需 `im:message` / `im:message.group_at_msg` / `im:resource`）。再查启动日志那条带 `app_id` 与 `app_secret_fp` 的 INFO：没出现 = `[channels.feishu_bot]` 段没生效——**该段无 `deny_unknown_fields`，键名写错即静默停用**（照播种模板逐键对）。仍无入站：核是否有**第二个实例同持该 app_id**（§2 单实例纪律）、手机端是否装了飞书、NAS 出站是否可达 `open.feishu.cn`；换过 `app_id` 或 `domain`（飞书 ↔ Lark）后 open_id 全部变、旧绑定集体失效（重绑是唯一解，见 ADR-0033） |
| 飞书推送失败（`push_log` 那几行 ok=false） | 按 `detail` **分两族读，处置与微信那一行不同、别照抄**：**`is_rate_limited` 族** = 本地预算排队或平台反刷 ⇒ **等冷却即可**（飞书缺省 250ms 间隔 / 20 条每 30s / 冷却 15s / 排队上限 5000ms，见 §2 播种模板）；**「会话不可写」族**（卡片超 14 天 / 原地编辑触顶 / 机器人不在该群 / 消息体超限）= **等与重发同样无效，但不需要新入站解锁——下一条推送照发**（飞书主动推送无会话新鲜度窗口，与微信「需主人先在微信发一句话」是两个世界，`03` §12 / ADR-0033 D10） |
| 飞书消息上没出现「正在处理」徽章，或徽章留下来了 | 先确认这不是**故障**：该指示是**表情回复**（`im/v1/messages/{id}/reactions`），不是输入框状态——飞书没有 typing 端点。查启动 INFO 的 `typing_on`（`false` = 卷内 `typing = false` 关掉了）、`typing_emoji`（**大小写陷阱**：`TYPING` 非法 ⇒ 每次被 231001 拒后该指示进程内停用，日志有一条 WARN 点名键名）、`typing_hold_secs`（缺省 600）。仍不亮：确认这是**入站触发的回合**（推送链不产徽章）且该消息未被撤回（已撤回/系统消息不可加表情，231003 族只跳过本次）。**残留一枚**通常是进程被硬 kill / 断电（表情不会自己过期）⇒ 最长 `typing_hold_secs` 后自摘，`docker compose stop`（SIGINT 优雅路径）会清扫；手工摘 = 在那条消息上长按/右键撤掉自己加的表情 |
| 智能体 `pip install` 报命令不存在 | **设计如此**（`07` B22）：烘焙层 `/opt/agent-env` 不含 pip——装包走 §4 第 2 层的卷上 venv（`/data/.venv-agent`），持久且容器重建不丢 |
| 智能体派出的子「什么都改不了」/ 报告说没有写权限 | **不是故障**：子木把委派面收窄为只读（ADR-0034 D2），子只有行情与组合的查询七件，写账本 / 自选变更 / 文件 / shell 由主智能体亲自做。核生效面看日志那行 `[subagent] dispatched id=… child_tools=[…]`（列出的就是子真能用的工具）。真要让子能写 = 改 `assembly.rs` 的 `CHILD_TOOLS` 单源，但要连带重议 ADR-0012/0014 在子那一端的成立方式（子看不到对话、拿不到人格） |
| 想关掉子智能体 | 卷内 `/data/.robit/config.toml` 写 `[app.subagent] enabled = false` → `docker compose restart zimu`（重启即四件不注册、会话不挂上下文、提示词段不追加；配置面动作，无需重扫码）。**别只删接线不改配置**——那会得到「工具在册却每次报 not enabled」的形态 |
| 容器反复重启 | `docker compose logs`；卷权限（v0.1.2+ root 运行无需处理；v0.1.0/0.1.1 bind 挂载在 UGOS 上不支持，请升 v0.1.2+） |
| 优雅关闭验证 | `docker compose stop zimu` 日志应见调度器/通道/SSE 关闭序列（STOPSIGNAL SIGINT，30s 宽限） |

## 8. 维护者发布流程

1. **同步四处版本**（手工，ADR-0018 D4 补记 2026-12-03）：`backend/Cargo.toml` workspace.package、`frontend/package.json`、`datafetch/pyproject.toml`、**`datafetch/zimu_datafetch/__init__.py` 的 `__version__`**（sidecar `/healthz` 自报真值，历来漏改）→ 目标版本（如 0.1.0）。
2. **连带再生成**（D11）：`cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json` → `cd frontend && npm run gen:api` → 核对 diff；全量门禁复跑（cargo test --workspace / vitest / uv run pytest）。
3. 提交 `chore(release): vX.Y.Z`，push main，**打 tag `vX.Y.Z` 并 push tag**（触发 release.yml）。
4. 流水线自动：版本守卫（tag ≠ 四处版本即 fail）→ ci 门禁 → 2 镜像 × 2 架构原生构建 → digest 合并 manifest（vX.Y.Z + latest）→ 容器冒烟（health version==tag、static_ready）→ GitHub Release（安装指引）。
5. **首发布一次性**：GHCR 两个 package（zimu / zimu-datafetch）默认 private——GitHub → Packages → 各 package → Package settings → Change visibility → Public，并关联仓库。
6. 干净机器验证：`docker compose pull && up -d` → health/七屏/行情；arm64 设备（或 Docker Desktop Rosetta）拉 arm64 manifest + datafetch `live_smoke.py` 新浪通道。

CI 门禁（ci.yml，PR/main）：frontend（npm ci → gen:api 漂移守卫 → vitest → build）、backend（cargo test --workspace --no-fail-fast，含契约三连与 persona 守护）、datafetch（**双架构** uv sync --frozen → pytest；arm64 腿专证 lock 可安装）。全离线，联网冒烟不进 CI。

## 9. 绿联 NAS 正式部署（`deploy/compose.nas.yaml`）

本地 Docker Desktop 适合测试（命名卷 + 手工启动覆盖层）；**正式服务推荐 NAS 常驻**，用专用模板 `deploy/compose.nas.yaml`——与通用 compose 的差异：bind 挂载到 NAS 可见目录（文件管理器可查、NAS 备份工具直接覆盖；Linux 本地盘 SQLite WAL 安全，无 Desktop gRPC-FUSE 坑）、`restart: unless-stopped`（NAS 重启自动拉起）、镜像版本经 `.env` 的 `ZIMU_VERSION` 钉死、json-file 日志轮转（10m×3）。

**步骤（SSH 推荐，UGOS 控制面板先启用 SSH）**：

```bash
mkdir -p /volume1/docker/zimu && cd /volume1/docker/zimu   # 路径按实际共享文件夹调整
# 放入 compose.yaml（= deploy/compose.nas.yaml 内容）与 .env（= .env.example 填凭据 + ZIMU_VERSION）
# 首跑可先 touch .env（空文件合法；env_file 缺文件直接报错，勿注释该行绕过——日后凭据不注入）
mkdir -p data                                                # v0.1.2 起 root 运行自动建子目录，无需 chown
docker compose pull && docker compose up -d
# → http://<NAS局域网IP>:8018
```

- **架构自适应**：镜像双架构 manifest，Intel DXP（amd64）与 Realtek ARM 机型（arm64）自动拉对。
- **网络**：专用桥接 `zimu-net`（固定名，UGOS 网络管理可见；子网 Docker 自动分配避免与局域网段冲突）——用户定义 bridge 自带容器名 DNS（`ZIMU_MARKET_URL=http://datafetch:8300`），sidecar 仅本网内可达、不映射宿主。
- **端口面**：`8018:8080`（宿主 8018 → 容器 8080，容器内端口与 healthcheck 不动）局域网访问；服务无鉴权，**勿直接暴露公网**——公网需求自加反代 + 鉴权（ADR-0005 监听面纪律）。
- **微信登录（NAS SSH 终端扫码，停服约定照旧）**：`docker compose stop zimu` → `docker compose run --rm -it --no-deps zimu robit-wechat login` → `docker compose start zimu`；token 失效态不停服重扫安全（60s 探测恢复）。
- **通道启用**：改 `data/.robit/config.toml` 的 `[zimu.channels]` qq/wechat/feishu=true + `.env` 凭据 → `docker compose up -d`（env_file 变更需重建容器，restart 不重读）。飞书无登录步骤（§3 末），但要守 §2 的单实例纪律。
- **升级**：`.env` 改 `ZIMU_VERSION=vX.Y.Z` → `docker compose pull && docker compose up -d`；回滚改回旧 tag 同命令。数据卷原样，人格不自动覆盖（§6）。
- **备份**：NAS 快照/备份工具直接覆盖 `data/` 目录即可（含账本/人格/记忆/微信 state）；一致性要求高时先 `docker compose stop zimu` 再备（§5 同理）。微信 state 含凭据，备份按密钥纪律保管。
- UGOS Docker 界面「项目/Compose」粘贴模板亦可，但 `.env` 须位于项目目录（env_file 相对路径）；SSH 方式目录自主、更直观。
- **国内网络加速（ghcr.io 直拉慢）**：Docker `registry-mirrors`/UGOS 镜像加速**只代理 Docker Hub，不覆盖 ghcr.io**——配加速器无效。正路 = 镜像源前缀拉取 + retag 回原名（2026-11-17 实测南大/DaoCloud 源存活）：
  ```bash
  docker pull ghcr.nju.edu.cn/leexgone/zimu:v0.1.0   # 备选前缀 docker.m.daocloud.io/ghcr.io/
  docker pull ghcr.nju.edu.cn/leexgone/zimu-datafetch:v0.1.0
  docker tag ghcr.nju.edu.cn/leexgone/zimu:v0.1.0 ghcr.io/leexgone/zimu:v0.1.0
  docker tag ghcr.nju.edu.cn/leexgone/zimu-datafetch:v0.1.0 ghcr.io/leexgone/zimu-datafetch:v0.1.0
  docker compose up -d   # 本地已有镜像不再直拉 ghcr（pull_policy 缺省 missing）；勿跑 compose pull
  ```
  升级同法（新 tag 镜像源拉 + retag + up -d）。有代理者给 dockerd 配 HTTPS_PROXY 更彻底。信任注：镜像源转发 manifest/layers，layer digest 由 docker 校验，tag→manifest 映射信任镜像源——个人使用可接受。
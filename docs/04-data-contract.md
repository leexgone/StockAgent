# 04 · 数据契约

接真实数据时**只改这一层**，页面逻辑不动——这是原型立下的最重要边界，也是后端 API 的形状定义来源。

## 挂载点

| 全局 | 来源 | 职责 |
|---|---|---|
| `window.ZM` | `design/assets/data.js` | 数据、派生指标、格式化工具、外壳渲染、市场时钟 |
| `window.ZMC` | `design/assets/charts.js` | 纯 SVG 图表原语，不含业务数据 |

页面通过 `<script src="assets/data.js">` + `assets/charts.js` 取用，顺序不能颠倒（图表层无数据依赖，数据层的 `chrome()` 会读 DOM）。

## `ZM` 契约全表

### 工具

| 字段 | 签名 | 说明 |
|---|---|---|
| `fmt` | `(v, d=2) → string` | zh-CN 千分位，固定小数位 |
| `money` | `(v) → string` | `¥` + 两位小数 |
| `pct` | `(v) → string` | 带符号百分比，两位小数 |
| `wan` | `(v) → string` | 万元显示 |
| `dirClass` | `(v) → 'up'|'down'|'flat'` | 涨跌类名（红涨绿跌） |
| `ICONS` | `{ name: svgString }` | 内联图标，24×24 viewBox |
| `kindLabel` | `{ stock, etf, cb }` | 类型中文名 |
| `priceDec` | `(kind) → 2\|3` | 报价小数位：股票 2、ETF/转债 3（与领域库 `price_decimals` 同源，见 `03` §1） |
| `limitPrices` | `(kind, prev, pct) → { lo, hi }\|null` | 涨跌停价：昨收 × (1 ± pct) 按 `priceDec` 整数单元四舍五入（half-up，`03` §2）；`prev ≤ 0` 或 `pct` 未配置 → `null` |

### 原始数据（真实数据要替换的就是这些）

| 字段 | 形状 | 必填 | 备注 |
|---|---|---|---|
| `ws` | `{ name, init, style, cash, broker, wechat }` | ✅ | 单账户；`cash` 为可用现金 |
| `indices[]` | `{ name, code, v, chg }` | ✅ | 行情条 5 个指数 |
| `holdings[]` | `{ code, name, mkt, kind, sector, shares, cost, price, prev, limitPct }` | ✅ | `mkt: 'SH'|'SZ'`；`kind: 'stock'|'etf'|'cb'`；`limitPct` 涨跌停比例是标的属性（ETF 无法由代码推断，P4 由行情源填充，见 `03` §2） |
| `watchlist[]` | `{ code, name, mkt, kind, limitPct, sector, price, dayChg, note }` | ✅ | 未持有的自选；与 `holdings` 一样带 `mkt / kind / limitPct`，页面不得由代码推断 |
| `advice{}` | `code → { score, action, horizon, conf, position, target, stop, reason, dims[4], risks[] }` | ✅ | 语义见 `03` 第 10 节 |
| `alerts[]` | `{ time, code, name, type, level, text, done }` | ✅ | `level: up/down/warn/flat`；`done` 为归档态 |
| `qa[]` | `{ q, a:[{t,k}], cites:[{src,txt}], chips:[] }` | ✅ | `k: conclusion/body/plan` |
| `sessions[]` | `{ t, who, text, reply, read }` | ✅ | 微信/定时任务历史 |
| `equity` | `{ dates[], nav[], bench[] }` | ✅ | 三者等长；`nav`/`bench` 归一到同一起点 |

### 派生字段（**由代码计算，永远不要手填**）

汇总字段是**活快照**而非加载时常量：每次 `recalc()`（`data.js:82`）算完由 `publish()`（`data.js:80`）写回导出对象，页面渲染时读 `D.totalAssets` 等即最新值。

| 字段 | 来源 | 口径 |
|---|---|---|
| `holdings[].dayChg / dayVal / mv / pnl / pnlPct` | `recalc()`，`data.js:84` | 见 `03` 第 5 节 |
| `holdings[].weight` | `recalc()`，`data.js:109` | `mv / totalAssets × 100`，与 `wp()` 同分母，保留数值供排序与纪律校验 |
| `holdings[].spark / bars` | `recalc()`，`data.js:90` | 演示用确定性随机游走，只生成一次（价格跳动不重生成） |
| `cash` | `ws.cash` | 直接透传；改现金只改 `ws.cash`（交易页提交处），`recalc()` 后同步为 `ZM.cash` |
| `mvStocks / mvEtf / mvCb / totalMv` | `data.js:95` | 分类市值 |
| `totalAssets` | `data.js:99` | `totalMv + cash` |
| `dayPnl / dayPnlPct` | `data.js:100` | 当日盈亏；百分比分母为昨日总资产 |
| `totalPnl / totalPnlPct / costTotal` | `data.js:101` | 累计盈亏与投入成本 |
| `exposure` | `data.js:106` | 仓位 = 市值 / 总资产 |
| `sectors[]` | `data.js:114` | `{ name, v, w }`，按市值降序 |
| `hhi` / `top3Sector` | `data.js:117` | 集中度 |
| `P` | `data.js:183` | `{ cum, benchCum, annVol, benchVol, mdd, benchMdd, sharpe, winRate }`；净值曲线是静态历史，不随盘中跳动变化 |
| `wp(code)` / `wsec(name)` | `data.js:129` | 占总资产 / 占市值（**两个不同分母**） |
| `sellTo(code, target)` / `weightAfter(code, qty)` | `data.js:133` | 减仓测算 |

### 行为函数

| 字段 | 说明 |
|---|---|
| `recalc()` | **唯一重算入口**：逐笔派生 + 汇总快照，算完写回导出对象（`data.js:82`）。价格、持仓、现金任何变动后必须调用；空持仓时各比率取 0，不产生 NaN |
| `totalMvAll()` | 实时 Σ `price × shares`，不经快照，任何时刻调用都一致（`data.js:125`） |
| `marketClock(now?)` | → `{ state, dot, next, time, live }`，时段规则见 `03` 第 9 节 |
| `chrome({ active, crumb, onRefresh? })` | 注入侧栏 / 顶栏 / 行情条 / 移动底栏 / toast 容器，绑定快捷键；`onRefresh` 在顶栏刷新按钮完成跳动与重算后被调用，页面用它重绘自己的区块 |
| `stripHTML()` | 行情条 HTML（读实时快照，`data.js:431`） |
| `toast(msg, kind)` | 轻提示（`kind: 'check'` 用勾图标） |
| `tickPrices(manual)` | 演示用行情跳动；内部调用 `recalc()` 并重绘行情条，**返回价格是否真的变动**（非手动且非交易时段返回 `false` 并跳过，页面据此决定是否重绘）（`data.js:492`） |

## `ZMC` 契约

| 函数 | 用途 | 关键参数 |
|---|---|---|
| `line(host, cfg)` | 折线/面积图，带十字准星与 resize 重绘 | `cfg.series[{data,color,dash,width,area,endDot}]`、`labels`、`tip(i)`、`yFmt`、`height`、`pad` |
| `spark(data, dir, w, h)` | 表格内联迷你走势线（返回 HTML 字符串） | `dir` 决定红/绿 |
| `bars(data, dir, h)` | 量能柱（返回 HTML 字符串） | |
| `donut(host, items, opts)` | 环形权重图 | `items[{name,v,color}]`，默认 8 色 `DONUT_COLORS` |
| `gauge(host, score, label)` | 得分弧 | 质量红绿灯（P1-T4）：≥70 `--ok` 绿、55–69 `--warn` 黄、<55 `--danger` 红 |
| `hbars(items, opts)` | 水平条组（返回 HTML） | `items[{k,v,color}]`、`fmt`、`id` |
| `smooth/path/scale/esc/color` | 底层工具，页面自定义图形（如 K 线）复用 | `color(varName)` 读 CSS 令牌 |

**图表颜色一律从 CSS 变量读取**（`css('--accent')` 等），所以换主题只改 `ui.css` 的 `:root`，图表自动跟着变。`DONUT_COLORS` 是唯一硬编码在 JS 里的一组色值（`charts.js:120`）——改配色时别漏。

`analysis.html` 的 K 线是页面自己画的（复用 `C.smooth/C.scale/C.color`），没有下沉到 `charts.js`；如果第二处也要用 K 线，就该抽进图表层了。

## 接真实数据时的适配器要求

1. **同名同形状**：真实源返回的数据必须组装成上表的 `原始数据` 结构再交给页面，页面不感知数据源。
2. **派生不能手填**：适配器只产出 `price / prev / shares / cost` 等原始字段，派生字段由契约层重算（这是 `03` 全部公式的执行处）。
3. **行情更新要触发重算**：契约层已提供 `recalc()`——自动跳动、手动刷新（`tickPrices()` 内部）与交易页提交都统一走它，重算逐笔派生与汇总快照并重绘行情条；页面通过 `chrome({ onRefresh })` 或定时器回调重绘自身（原 B1 缺口已于 2026-10-24 修复）。真实数据推送只需写入 `price / prev` 后调用 `recalc()`，页面零改动。
4. **时间要显式**：`equity.dates` 目前是「从今天往回推交易日」的中文短标签（`data.js:154`），且起点写死为 `2026-10-24`。真实数据要用带时区的日期 + 显示层格式化，`marketClock` 还要接交易日历（节假日/调休）。
5. **代码 → 交易所的推断不要靠首字母**：契约里 `mkt` 是显式字段（`holdings` 与 `watchlist` 都带），直接用它。原 `code[0] === '6' ? 'SH' : 'SZ'` 猜测已于 P1-T5 删除（B7，2026-10-28）——该猜测对 `5` 开头的深市 ETF 会判错。
6. **建议要可留档**：`advice` 现在只有一个当前快照，而 `analysis.html` 的历史建议表格用的是页面内样本。真实实现里建议必须带生成时间与输入数据版本，否则「回看当时怎么说的」这个卖点无法兑现。原型样本已按此对齐字段（P1-T7：每行带 `generatedAt / dataVersion`，演示期恒为 `demo-sample-v0`，卡片显式标注「演示样本 · 非真实留档」）；真实留档归 P4-T2（`advice_history` 表），届时换数据源并删标注。
7. **禁止跨页补全局**：共享派生只能放在 `data.js`（A1 的教训：`weight` / `totalMvAll()` 曾定义在 `holdings.html` 页内，被 `analysis.html` 调用时直接抛 `TypeError`；已于 2026-10-24 收进契约层）。页面不得给 `ZM` 赋值，也不得定义供其它页面使用的派生函数。
8. **不要写死演示用的锚定值**：`walk()` 的末值锚定、`equity` 的 90 日长度属于样本阶段产物。建议文案里的仓位派生数字已改**模板插值**（B6 已解，2026-10-28 P4-T5）：`{w}` 仓位% / `{pnl}` 浮动盈亏% / `{price}` 现价 / `{drag}` 正股再跌 10% 对总资产的拖累%，init 时经 `fill()` 统一插值、数字只取 `recalc()` 快照（`data.js`）——旧版「正则改写写死的中文句子」只护住两种句式、护不住的句子随行情陈旧，已删除。生产口径同 ADR-0007：模型写文案，文案中数字必须来自工具返回（P4-T6 已接线，2026-10-29：`calc_advice` 数字先落 `advice_history`、`finalize_advice` 只回填文案，Skill 模板内嵌硬规则，见 `backend/README.md` zimu-agent 节）。

## 浏览器本地状态

| 键 | 内容 | 出处 |
|---|---|---|
| `zimu:chat:me` | 问答会话，最多 30 条；空态模式（见下）另存 `zimu:chat:me:empty`，两种演示态的历史互不串。**生产侧语义已变（P7-T2/ADR-0011）**：会话真值在服务端 `chat_messages`（进屏经 `GET /api/chat/history` 水合），本键降级为**服务端不可达时的只读展示缓存**；「清空会话」先 `POST /api/chat/reset` 成功才清本地 | `chat.html`（原型语义）→ `frontend/`（生产语义） |
| `zimu:wechat:v2` | 通道开关、订阅、静音标的、绑定状态、推送参数 | `wechat.html` |
| `zimu:demo:empty`（sessionStorage） | 空持仓演示模式开关（P1-T1）：`?empty=1` 写入、`?empty=0` 清除；仅当前标签页有效，关掉标签即回演示数据 | `data.js` |

约定：键名统一 `zimu:` 前缀 + `:vN` 版本后缀，结构变更时升版本而不是迁移旧数据。⚠️ `wx-config-card` 允许在浏览器里填 AppID / Token / Webhook —— 这条通道将来接服务端后，密钥必须移到服务端配置，**永远不要继续存在 localStorage**。（P7-T2/ADR-0011 已定生产侧分界：连接参数与启用开关只走服务器配置文件 `backend/.robit/config.toml` + `.env` 占位；界面管理的是绑定关系（`channel_bindings`）与推送偏好，不碰凭据。）

## 会话档案与服务端真值（P7-T2，ADR-0011）

Web 通道会话的生产数据边界（IM 通道会话历史归 robit 自持库，不在此面）：

- **存什么**：`zimu.db` v4 `chat_messages`——user 行（**先落库再注入**，含调度器
  `/复盘` 注入，如实入档）、assistant 定稿文本、tool 展示行（`tool_json` =
  `{name,arguments,result,is_error}`，仅供「依据来源」回看）。**不存**：thinking
  段（框架「不写回 history」同口径）、通知/确认/连接类条目。Web 上传附件
  （ADR-0015）的标注行（`describe_with_local`）随 user text 入档——档案存标注版、
  模型收原文 + attachments，零 schema 改动（QQ 同款）。
- **怎么用**：启动复活只取 user/assistant 文本对喂 `Agent::with_history`——
  **工具轨迹不回灌**（行情/持仓陈旧数字不进模型上下文，03「派生数字现算」）；
  `GET /api/chat/history?limit=&before_id=`（升序 + 游标翻页，不依赖 agent
  在线）、`POST /api/chat/reset`（清档案 + 通知 agent 清内存 + push_log 留痕，
  离线档案照常清、如实记 `ok=false`）。**前端消费形态（B18，2026-11-29）**：
  进屏只水合最近一页（`limit=100` = 后端缺省），更早的按 `before_id` 向上翻页前插，
  `has_more` 驱动「查看更早消息」入口——档案体积大头是 tool 行的 `tool_json`，
  不做全量拉取；`tool_json` 本身不截断落库（档案完整性语义不变）。
- **丢帧如实**：档案 recorder 落后（broadcast Lagged）时当轮 assistant 尾部
  标注「（事件流丢帧，档案不完整）」——宁可标注，不静默缺字。

## 附录 A · 行情源实测与字段对照（P2-T1 spike，2026-10-26）

环境：akshare 1.19.3 / pandas 3.1.0 / Python 3.13.1，周一盘后实测。复现：`cd datafetch && uv run spike_probe.py`（三轮，脚本带接口候选名自动发现，失败本身也是结论）。

### 通道结论

| 用途 | 首选 | 备选 | 实测 |
|---|---|---|---|
| 实时行情（股票/ETF/指数/转债，一次多标的） | 新浪 `hq.sinajs.cn` 直连（需 Referer 头） | 腾讯 `qt.gtimg.cn` 直连（B14 指数补位）→ 东财 `push2 ulist` 直连（**必须带浏览器 UA**） | ✅ 三通道均通；新浪不 carry 部分指数（中证转债 sh000832 回空名零价行），腾讯有全量数据（2026-10-29 实测：价格与新浪逐位一致，量单位手，指数原样/非指数 ×100 归一） |
| 全市场扫描（低频） | akshare `stock_zh_a_spot`（新浪，全量翻页 ~20s） | 东财 push2 分页 | ✅ |
| 股票日线 | 新浪 `stock_zh_a_daily`（qfq，全历史，含换手率/流通股本） | 东财 `stock_zh_a_hist`（多振幅/换手率列） | ✅ 新浪冒烟稳定（沪/深/创业板均通）；东财间歇被拦 |
| ETF 日线 | akshare `fund_etf_hist_sina`（全历史） | — | ✅ |
| 指数日线 | akshare `stock_zh_index_daily`（新浪，全历史） | — | ✅ |
| 转债日线 | akshare `bond_zh_hs_cov_daily`（新浪，全历史） | — | ✅ |
| 转债实时 | akshare `bond_zh_hs_cov_spot`（新浪，326 只在市） | 新浪 hq 直连 | ✅ |
| 转债强赎/到期预警 | akshare `bond_cb_redeem_jsl`（集思录） | — | ✅ 字段全 |
| 交易日历 | akshare `tool_trade_date_hist_sina`（1990 起 8797 天） | — | ✅ |
| 代码-名称表 | akshare `stock_info_a_code_name`（~17s 分页） | — | ✅ |
| 个股→行业（`sector`） | 新浪 `stock_sector_spot`（49 板块）+ `stock_sector_detail(label)` 成分股 → 建 code→sector 映射 | 东财个股信息（被拦，不用）；baostock 证监会粗分类（不用） | ✅ 已验证（P7-T6/ADR-0016 落地）：sidecar `GET /sector_map` 无参全量、日级 TTL 缓存 + singleflight + 部分板降级；**无独立持久化**——落库在 Rust 侧 `holdings.sector`，刷新链顺带补空串（ETF=基金/转债=转债 按 kind）；成分股附带 PE/PB/市值/换手率可作将来基本面原料 |
| baostock 兜底（日线） | — | — | ❌ 登录失败（错误码 10002007「网络接收错误」）；兜底次序改为 **新浪系 → 东财直连**，baostock 是否保留 P4 复测再定 |

### 关键风险（P4-T3 生产化必须处理）

1. **东财对 akshare 封装做指纹反爬**：spike 期间 akshare 的东财实时系接口（`stock_zh_a_spot_em` / `stock_bid_ask_em` / `stock_individual_info_em` / `fund_etf_spot_em` / `stock_zh_index_spot_em` / ETF与指数日线 em）全部 `RemoteDisconnected`，连打 7 次均拒；而带浏览器 UA 直连 `push2.eastmoney.com` 返回 HTTP 200。**sidecar 的东财通道必须直连 + UA + 重试熔断，不得依赖 akshare 的东财封装。**且带 UA 的直连同样间歇（同一端点第二轮 200、第三轮被拒），熔断要快速触发并切新浪。
2. **雪球源已死**：`stock_individual_spot_xq` 要求 `xq_a_token`（400016），不要规划进通道。
3. **同花顺 ETF 表不适用**：`fund_etf_spot_ths` 是场外净值口径，场内实时价用新浪。
4. **退市/停牌标的返回静默脏数据**：新浪 hq 对已退市转债返回 `open=0、volume=0、price=昨收定格`（110074），对已摘牌标的返回**空串**（127022）。适配器必须输出 `status` 字段区分（`ok / halted_or_delisted / empty_or_delisted`，P4-T3 起实现在 `zimu_datafetch/sources.py`，另加源整行缺失的 `no_data`），不得当正常行情喂给契约层。演示样本受此影响，见 `07-backlog.md` B10。
5. **限频**：东财被拦期间快速失败（~0.4s），熔断可快速触发；新浪 hq 与新浪日线接口在三轮 spike 中多次调用无限频迹象。全市场快照类（20s+/次）只用于低频扫描，禁止进分钟级轮询。

### 实时行情字段 → 契约对照（新浪 hq，逗号分隔位序）

| 位 | 含义 | 契约字段 |
|---|---|---|
| f0 | 名称 | `name` |
| f1 | 今开 | —（可存，用于日内） |
| f2 | 昨收 | `prev` |
| f3 | 现价 | `price` |
| f4 / f5 | 最高 / 最低 | —（预警判定用） |
| f8 | 成交量（股） | —（`bars`/量比来源） |
| f9 | 成交额（元） | —（放量预警来源） |
| f30 / f31 | 日期 / 时间 | 数据时点（适配器要求第 4 条「时间要显式」） |
| 派生 | (f3−f2)/f2×100 | `dayChg` |

`indices[]` 同布局（`sh000001` 等）：`v`←f3、`chg`←派生。东财备份通道字段为 ×100 缩放整数（`f2/100=price`、`f3/100=涨跌幅%`、`f18/100=prev`），指数缩放待第三轮确认。

### 日线字段 → 契约对照

| 源 | 列 | 映射 |
|---|---|---|
| 东财股票日线 | 日期/开盘/收盘/最高/最低/成交量/成交额/振幅/涨跌幅/涨跌额/换手率 | → `date/open/close/high/low/volume`；换手率可作量比原料 |
| 新浪 ETF/指数/转债日线 | date,open,high,low,close,volume(,amount) | 同名直映 |
| `equity.bench` | 指数日线 close 归一到与 `nav` 同起点 | 见 `03` 第 7 节 |

### 转债特有字段（集思录强赎表 → alerts）

`代码 / 名称 / 现价 / 最后交易日 / 到期日 / 转股价 / 强赎触发价 / 正股价 / 强赎天计数 / 强赎状态`（值如「已公告强赎」「临近到期」）——正文 `alerts` 里「强赎公告 / 最后交易日 11-20」这类样本的真实数据源；`bond_zh_cov`（比价表）偏发行期字段，正股实时溢价率需自算：`正股价/转股价×100` 与债现价推转股溢价率。

### spike API 冒烟结果（`datafetch/app.py`，进程内 TestClient）

- `/quote`（7 标的：沪股/深转债/沪转债/ETF/指数/退市转债/摘牌转债）全部归一返回；**状态三态识别在真实退市样本上验证通过**——存活 `ok`、退市定格 `halted_or_delisted`（110074，价停 222.81 零成交）、摘牌 `empty_or_delisted`（127022）。
- `/kline` 四类（股票 600519/000001/300750、ETF 510300、指数 000001、转债 110076）全部 200，最新 bar 均为 2026-10-26 当日。
- `/calendar` 返回含**未来**交易日（至 2026-12-31），`marketClock` 的「下一交易日」计算可直接用。

### 盘中频率结论（P4-T7 预警轮询参数依据）

- 新浪 hq 直连：单请求多标的（5 标的 ~0.3s），**持仓+自选合并成一次请求、每分钟一轮**完全可行。
- 东财备份通道被拦时快速失败，适合做熔断切换而非重试等待。
- **已接线（2026-10-29，P4-T7）**：`zimu-agent::scheduler` 按此消费——交易日 live 时段每 60s 合并 quote 一轮（复用刷新链回写）；`/kline` 每标的**每日一次**（近 20 根量窗口缓存）；`/cb_list` 每交易日**至多一次**（仅持转债时；全量列表是重请求，不进分钟级轮询）；`/calendar` 走适配器 1h TTL 缓存。sidecar 无需为调度新增端点或调参。

## 附录 B · sidecar 正式契约（P4-T3，2026-10-28）

`datafetch/` 由 spike 骨架重写为 `zimu_datafetch` 包；端点、错误契约、治理参数、
环境变量的权威描述见 `datafetch/README.md`。这里只记录**与契约层（`window.ZM`）相关的边界**：

- **symbol 显式前缀**（B7 落实）：`/quote` `/kline` 的标的必须带 `sh/sz/bj` 前缀，
  裸代码 400 `BAD_SYMBOL`——前缀由持有 `mkt` 字段的调用方（P4-T4 Rust 适配器）拼装，
  sidecar 不做号段猜测；号段推断只剩 kline 缺省 `kind` 时的内部路由（`kind_routed` 标注）。
- **实时行形状统一**（所有通道同键）：`symbol/code/mkt/kind/name/price/prev/open/high/
  low/volume/amount/chg_pct/date/time/status/source`；行情时点随行内 `date/time` 显式
  （适配器要求第 4 条）。`status` 三态 + `no_data`（源整行缺失），退市回归样本
  `110074/127022` 联网冒烟复验通过（B10 的 sidecar 侧防线）。
- **兜底链现实性更新**：spike 的通道结论全部沿用；**baostock 复测恢复**（P4-T3 当日
  登录+日线+日历全 OK，spike 的 10002007 是暂时故障），进股票/指数日线与日历的
  兜底链；东财直连备份通道改用 `fltt=2` 直接取小数，联网冒烟与新浪价格逐位一致
  （dev=0.0000）。
- **降级可观测**：响应带 `degraded` + `attempts[]`（逐源原因：disabled/熔断/异常），
  全链失败 502 `UPSTREAM_ALL_FAILED`——主程序（P4-T4）据此区分「主源正常」与
  「凑合活着」，`/healthz` 暴露熔断与缓存状态。
- **quote 逐标的补齐（B14，2026-10-29）**：某源成功但**未收录**部分标的（解析层
  对「空名 + 零价」行不出行，不再伪装 `halted_or_delisted`）时，剩余标的继续走
  链上下一个源（attempts 记「未返回 N 个标的，交由下一源补齐」→ degraded=true）；
  链尽仍缺 → 合成 `no_data` 行（诚实缺行，不算降级）。502 语义收窄为「没有任何
  源成功过」。回归：`tests/test_quote.py::test_backfill_covers_symbol_missing_from_primary`
  与 `tests/test_sources.py`（两解析器纯函数，真实抓包样本）。
- **口径边界重申**：sidecar 不定义业务口径；ETF `limit_pct` 等标的属性由数据层
  （holdings meta）携带。成交量单位：股票/ETF 归一到股/份（东财 ×100），转债日线
  为源侧「张」口径（量比若需校准留给 P4-T4）。
- **行业映射 `/sector_map`（P7-T6/ADR-0016，2026-11-15）**：无参返回全量「6 位代码→
  新浪行业板名」映射（`sectors` dict，ETF/转债有意缺席——kind 归类是 Rust 侧业务）；
  新浪单源（spot 49 板 + 逐板 detail），日级 TTL（`ZIMU_DF_SECTOR_TTL` 缺省 86400s）
  + singleflight 防并发重复建 + 部分板失败降级缓存（缺码留空次日再补）；spot 失败或
  映射空 → 502。建映射 1+49 次外呼 30–90s，消费侧 `sector_map` 单请求超时 180s +
  Rust 24h 缓存 stale 回落。**低频标的属性，不进分钟级轮询**——刷新链需求驱动
  （无空串 sector 则跳过 sidecar 调用）。
- **活券布局补测**（spike 盲区）：新浪 hq 转债行与股票同为 33/34 位布局——spike 冒烟
  的两只转债恰是退市样本，未覆盖活券；P4-T3 用 `sh110076/sz128136/sz127025` 补测确认，
  统一解析器成立。
- 日线尾部时点：spike 曾见「当日 bar」，P4-T3 冒烟见当日收盘后新浪/baostock 尾部为
  **上一交易日**（更新滞后数小时）——盘中当日 bar 需由实时行情合成，口径见下条（P4-T4 定稿）。

### 盘中当日 bar 合成（P4-T4 定稿，2026-10-28）

`zimu-market` 适配器在 `/api/market/kline` 上提供 `with_today=1` 语义：

- 合成条件（全部满足）：实时行 `date` == 今天（上海）**且** `status == ok` **且**
  `price > 0` **且** 日线尾部日期 < 今天（日线为空也允许合成）。
- 合成 bar：`{ date: 今天, open/high/low: 实时行同名字段（缺失回落到 price）,
  close: price, volume, amount }`——单位随实时行（股票/ETF 已归一到股/份；转债
  为源侧「张」，与日线同源同单位，量比口径一致）。
- 合成后追加进 `kline` 尾部、`count` +1，响应顶层带 `today_synthesized: true`；
  **盘中合成 bar 随实时行情变动，不是定稿 bar**——收盘后日线源更新到位，
  合成条件（尾部 < 今天）自然失效。
- 实时行 `no_data` / 停牌无价（`price` 空）不合成；日历不参与其中（实时行
  `date == 今天` 本身就是「今天在交易」的证据，节假日拿不到当日实时行）。

### 适配器边界（P4-T4）

`backend/crates/zimu-market` 是 sidecar 的**唯一消费入口**：zimu-server 端点与
后续 agent 领域工具（P4-T6）全部经它，代码库中不允许出现第二处对 sidecar 的
HTTP 调用。要点：

- symbol 前缀由持仓/自选的显式 `mkt` 字段拼装（B7：`SH/SZ/BJ → sh/sz/bj`，不做号段猜测；
  拼不出前缀即拒绝——港股/美股/B 股仍不在范围）。北交所自 ADR-0026（行情与建议）+
  ADR-0027（入账与预警，schema v6 放宽 `mkt` CHECK 到 `SH|SZ|BJ`）全链打通；sidecar 把
  `bj` 并入 stock 日线链（`kind_routed` 标注 inferred，baostock 不覆盖自然落东财）。
- 错误三分类：`Unavailable`（sidecar 进程不可达/超时——**降级信号**）/
  `Upstream`（sidecar 错误契约透传，含状态码与 `code`）/ `Contract`（响应反序列化
  失败——两边版本漂移，按 502 处理）。
- sidecar 不可用时主程序降级不瘫：持仓/流水/录入照常（`/api/holdings*` 读库存
  陈旧行情字段），行情端点 503 `market_unavailable`，市场时钟退工作日启发式
  （`03` §9 生产口径），`POST /api/market/refresh` 拒绝刷新但返回契约化错误。
- 行情回写只更新 `holdings.price/prev/name` 与 COALESCE `limit_pct`（推断走
  `zimu-domain::price_limit::limit_pct`，`st=false`——ST 识别依赖行情字段，
  03 §2；ETF 推断为 None → 保持数据层配置不被覆盖）。**行业补全（P7-T6）顺带挂在本链**：
  `apply_quotes` 之后、recalc 之前遍历全部持仓（含停牌退市，不被 quote 状态门控），
  仅补空串 `sector`（股票查 `/sector_map`、ETF=基金/转债=转债），手工非空值不覆盖、
  不写 `holding_edits`；映射失败仅跳过股票补全不阻断行情回写。回写后组合数字一律
  重新过 `zimu-domain::recalc`（服务端 `recalc()` 等价链，03 §5 口径）。

### 前端批量取日线的并发闸门（B17，2026-11-29）

`GET /api/market/kline/{symbol}` 是**按标的**的端点，dashboard（基准 + 每只持仓 spark）
与 diagnosis（基准 + 每只持仓 σᵢ）进屏各要发十几个。侧车是单进程且限频/熔断状态在
进程内（P4-T3 设计前提），恰逢 `refresh_quotes` 全量爬取（实测 37s）时齐发请求排队
打满服务端 10s 行情探针超时 → 整屏 503。口径：

- **前端分批池**：`frontend/src/store/kline.ts` 的 `loadMany(targets, {force, concurrency})`
  是批量取日线的唯一入口（并发上限 `KLINE_CONCURRENCY = 4`，固定 lane、队列顺序即发起
  顺序、**基准排队列首位**）；单标的取数仍用 `load`/`reload`（analysis K 线卡）。
  组件内不得 `Promise.all` 各自 `load()`。
- **不做服务端信号量**：只会把超时变成排队，问题没消失只是挪位置。
- **不做侧车多 worker**：限频器与熔断器是进程内状态，多 worker = 上游 QPS 成倍放大，
  个人工具吃封禁风险。
- 未到数的标的按「降级如实」空缺（σᵢ / 迷你走势画 `—`），旧缓存宁旧不假——与 §
  适配器错误三分类同一条纪律。

## 附录 C · REST API 机器可读契约（P4-T5，2026-10-28）

正文的 `window.ZM` 契约是**原型数据层边界**；常驻服务 HTTP API 的对应物是
`docs/api/openapi.json`（OpenAPI 3.1）——**前后端类型同源**链条：

- **生成**：响应/请求 serde 结构体在定义处 `#[derive(ToSchema)]`
  （zimu-domain / zimu-store / zimu-market / zimu-server 四 crate），
  `zimu-server/src/openapi.rs` 的 `ApiDoc` 汇编全部 paths 与 schemas。
  文档**永不手改**；改结构体/标注后再生成：
  `cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json`。
- **守护**（验收「样例响应过 schema 校验」）：`cargo test -p zimu-server --test contract`
  三连——① 仓库文档与代码生成逐字节一致（up-to-date 断言）；② seeded 测试
  服务**全端点实时响应**过其声明的响应 schema（jsonschema，draft 2020-12，
  `$ref` 解析自 components.schemas）；③ `fixtures/api/` 的 35 份**提交样例**
  过同一校验（样例永不腐烂，前端移植可直接当 mock；P7-T2 起含 Web 会话档案
  2 份与通道绑定 5 份）。样例再生成：
  `ZIMU_REGEN_API_SAMPLES=1 cargo test -p zimu-server --test contract`。
- **消费**：运行时 `GET /api/openapi.json`（与仓库文件同内容，契约测试断言
  相等）；前端 `npm run gen:api`（openapi-typescript）生成
  `src/api/schema.d.ts`——P5-T1 的 API client 直接消费该类型面，不再手写。
  - **样例再生成的操作纪律（P7-T31 踩到）**：`ZIMU_REGEN_API_SAMPLES=1` 会把
    全部样例里的日期戳一起刷成当天（现提交态固定在 2026-11-17 生成日）——**只提交
    与本次契约变更相关的样例**，其余 `git checkout -- fixtures/api/<其余>` 还原，
    否则一笔功能改动会污染 22 份样例的 diff。手工改样例同理：键序按 serde 输出的
    字典序（`fee_commission` → `fee_source` → `fee_stamp`）。
  - 费用面（ADR-0035 / `03` §3.1）：`TradeRequest.fees`（整包三项 + `source`，
    可选）→ `FeeBreakdown.rule` / `.source`（计算时属性，只回显）→ `TradeRow.fee_source`
    （落库列；历史行 NULL 读回落 `model_estimate`，零回填）。前端抽屉的即时试算与
    后端同源走 `src/domain/fees.ts`，**不自行拼费用**。
- **bin 侧端点**（health / chat，依赖 robit 装配与静态目录状态）：契约在
  `openapi.rs` 以 doc-stub 声明，请求/响应类型（`Health`/`ChatUploadForm`/
  `ConfirmRequest`）定义在 lib 供 bin 消费；bin 单测断言 `Health` 序列化
  键集 == schema 键集（doc-stub 不留漂移盲区）。**`POST /api/chat` 自 ADR-0015
  起为 `multipart/form-data`**（`text` 字段 + `files` 二进制文件字段，
  `ChatUploadForm` 以 utoipa `content_type="multipart/form-data"` +
  `format=Binary` 表达）；contract 只校验 JSON **响应**，multipart 请求体不在
  校验面（上传链路集成测试见 `tests/chat_upload.rs`）。SSE 事件流的 wire schema
  归 robit-web（`WebEvent`，v0.1.26），本文档只声明端点与降级语义。
- **错误契约**：全端点统一 `ApiError`（`error` 机器码 + `message` 中文可直接
  展示；422 拒绝按需带 `limit_down/limit_up/decimals` 或 `cash_after`）。
  录入的 400/404/422/500 分层与行情的错误三分类（附录 B）在 schema 里
  逐状态码声明；sidecar 上游错误码（如 `UPSTREAM_ALL_FAILED`）原样透传。

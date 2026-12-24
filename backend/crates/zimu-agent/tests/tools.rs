//! zimu-agent 领域工具集成测试（P4-T6，全离线：FakeApi 注入 + in-memory Store）。
//!
//! 验收锚点（roadmap P4-T6「复盘输出的每个数字可回溯到 P3 公式」的机器可验部分）：
//! - `calc_advice` 用**黄金向量 av-bull-add 同款输入**（日线 24 根 + 当日实时行合成
//!   第 25 根）端到端跑通：输出数字与 `fixtures/golden/advice.json` 期望逐位一致，
//!   且数字列已写入 advice_history；
//! - `finalize_advice` 只回填文案列，数字列不可改写；risks 空数组被拒（03 §10）；
//! - `get_quote` 的涨跌停与 `zimu-domain::price_limit` 同源（03 §2）；
//! - `get_holdings` 数字与 domain 直接调用逐位等价（03 §5）；且返回**不携带纪律键**
//!   ——ADR-0024 纪律出智能体链的回归锚（calc_advice 同款断言）；
//! - `refresh_quotes` 与 HTTP refresh 同一条链（service::refresh_portfolio）；
//! - sidecar 降级：日线拿不到 → calc_advice 拒绝出建议；health 挂 → market_status
//!   如实报 offline，不瘫；
//! - `calc_diagnosis`（P7-T10）：四窗口指标与 domain perf 直算容差一致、基准降级
//!   三形态不拒绝、样本不足诚实报错、最近建议摘要新在前；
//! - Skill 模板可加载、触发词唯一、tools_required 全部已注册。

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Days;
use robit_agent::tool::async_runner::AsyncTaskRunner;
use robit_agent::{
    create_tools_from_config_with, Frontend, SkillRegistry, TaskRegistry, Tool, ToolContext,
    ToolRegistry,
};
use robit_ai::RobitConfig;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use zimu_agent::skills::{load_zimu_skills, runtime_skills_dir, seed_system_skills_from};
use zimu_agent::tools::{register_domain_tools, AddWatchlistTool, AdjustCashTool, CalcAdviceTool, CalcDiagnosisTool, FinalizeAdviceTool, GetHoldingsTool, GetQuoteTool, GetTradesTool, GetWatchlistTool, MarketStatusTool, RecordTradeTool, RefreshQuotesTool, RemoveHoldingTool, RemoveWatchlistTool, SimulateTradeTool, UpsertHoldingTool};
use zimu_agent::{AgentDeps, SharedStore};
use zimu_market::clock::now_shanghai;
use zimu_market::error::{MarketError, MarketResult};
use zimu_market::models::{
    CalendarPayload, CbListPayload, KlineBar, KlinePayload, QuotePayload, QuoteRow, QuoteStatus,
    SectorMapPayload, SidecarHealth,
};
use zimu_market::MarketApi;
use zimu_domain::Side;
use zimu_store::{AccountRow, EquitySnapshotRow, NewAdvice, NewHoldingMeta, NewWatchlist, Store, TradeRequest};

// ============================================================================
// FakeApi —— MarketApi 注入点（sidecar 替身）
// ============================================================================

#[derive(Default)]
struct FakeApi {
    quote: Mutex<Option<QuotePayload>>,
    kline: Mutex<Option<KlinePayload>>,
    calendar: Mutex<Option<CalendarPayload>>,
    sector_map: Mutex<Option<SectorMapPayload>>,
    /// sidecar 整机开关：true = 全部端点 Unavailable（模拟 sidecar 挂了）
    down: AtomicBool,
    /// quote 调用计数（ADR-0025 批量用例断言「补齐只打一次合并请求」）
    quote_calls: AtomicUsize,
    /// 逐标日线请求计数（ADR-0029 批量用例：N 只 = N 次串行请求，不是 1 次合并）
    kline_calls: AtomicUsize,
    /// 这些 symbol 的日线请求必失败（ADR-0029 批量用例：某只日线缺失只拒那一条）
    kline_fail: Mutex<Vec<String>>,
}

impl FakeApi {
    fn arc() -> Arc<Self> {
        Arc::new(Self::default())
    }
    fn set_quote(&self, p: QuotePayload) {
        *self.quote.lock().unwrap() = Some(p);
    }
    fn set_kline(&self, p: KlinePayload) {
        *self.kline.lock().unwrap() = Some(p);
    }
    fn set_sector_map(&self, p: SectorMapPayload) {
        *self.sector_map.lock().unwrap() = Some(p);
    }
    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }
    /// 指定标的的日线取不到（退市/长停/上游拒绝的替身），其余标的照常
    fn fail_kline_for(&self, symbol: &str) {
        self.kline_fail.lock().unwrap().push(symbol.to_string());
    }
    fn unavailable<T>(&self, what: &str) -> MarketResult<T> {
        if self.down.load(Ordering::SeqCst) {
            Err(MarketError::Unavailable("sidecar 整机不可达（测试注入）".into()))
        } else {
            Err(MarketError::Unavailable(format!("{what} 未配置（测试）")))
        }
    }
}

#[async_trait]
impl MarketApi for FakeApi {
    fn base_url(&self) -> &str {
        "fake://zimu-agent-test"
    }
    async fn health(&self) -> MarketResult<SidecarHealth> {
        if self.down.load(Ordering::SeqCst) {
            return Err(MarketError::Unavailable("sidecar 整机不可达（测试注入）".into()));
        }
        Ok(SidecarHealth {
            ok: true,
            version: Some("test".into()),
            rest: serde_json::Map::new(),
        })
    }
    async fn quote(&self, symbols: &[String]) -> MarketResult<QuotePayload> {
        self.quote_calls.fetch_add(1, Ordering::SeqCst);
        match self.quote.lock().unwrap().clone() {
            Some(p) if !self.down.load(Ordering::SeqCst) => {
                // 逐 symbol 过滤返回（批量用例据此断言「一次请求拿多标的」真的传进去了）
                let want: Vec<&str> = symbols.iter().map(|s| s.as_str()).collect();
                let mut payload = p.clone();
                payload.quotes.retain(|r| want.contains(&r.symbol.as_str()));
                payload.count = payload.quotes.len();
                Ok(payload)
            }
            _ => self.unavailable("quote"),
        }
    }
    async fn kline(
        &self,
        symbol: &str,
        _kind: Option<&str>,
        _start: Option<&str>,
        _end: Option<&str>,
    ) -> MarketResult<KlinePayload> {
        self.kline_calls.fetch_add(1, Ordering::SeqCst);
        if self.kline_fail.lock().unwrap().iter().any(|s| s == symbol) {
            return Err(MarketError::Unavailable(format!("{symbol} 日线不可达（测试注入）")));
        }
        match self.kline.lock().unwrap().clone() {
            Some(p) if !self.down.load(Ordering::SeqCst) => Ok(p),
            _ => self.unavailable("kline"),
        }
    }
    async fn cb_list(&self) -> MarketResult<CbListPayload> {
        self.unavailable("cb_list")
    }
    async fn calendar(
        &self,
        _start: Option<&str>,
        _end: Option<&str>,
    ) -> MarketResult<CalendarPayload> {
        match self.calendar.lock().unwrap().clone() {
            Some(p) if !self.down.load(Ordering::SeqCst) => Ok(p),
            _ => self.unavailable("calendar"),
        }
    }
    async fn sector_map(&self) -> MarketResult<SectorMapPayload> {
        match self.sector_map.lock().unwrap().clone() {
            Some(p) if !self.down.load(Ordering::SeqCst) => Ok(p),
            _ => self.unavailable("sector_map"),
        }
    }
}

// ============================================================================
// ToolContext 测试替身（robit 内部测试同款最小构造）
// ============================================================================

struct DummyFrontend;

#[async_trait]
impl Frontend for DummyFrontend {
    async fn on_event(&self, _event: robit_agent::AgentEvent) -> robit_agent::error::Result<()> {
        Ok(())
    }
    async fn request_tool_confirmation(
        &self,
        _info: &robit_agent::ToolCallInfo,
    ) -> robit_agent::error::Result<bool> {
        Ok(false)
    }
}

fn test_ctx() -> ToolContext {
    let (done_tx, _done_rx) = tokio::sync::mpsc::channel(1);
    ToolContext {
        working_dir: std::path::PathBuf::from("."),
        memory_dir: std::path::PathBuf::from("."), // 0.2.0/H5：领域工具不触 memory 库，测试占位即可
        session_id: "test-session".into(),
        tool_call_id: "test-call".into(),
        frontend: Arc::new(DummyFrontend),
        extensions: HashMap::<String, Arc<dyn Any + Send + Sync>>::new(),
        supports_images: false,
        async_runner: AsyncTaskRunner::new(done_tx),
        cancel_token: CancellationToken::new(),
        turn_token: CancellationToken::new(),
        subagent: None,
        task_registry: TaskRegistry::new(),
        schedule: None, // 0.7.0 增字段：计划任务仅 IM 通道启用（ADR-0022），测试占位即可
    }
}

async fn exec(tool: &impl Tool, args: Value) -> Value {
    let res = tool.execute(args, &test_ctx()).await.expect("execute 不应失败");
    assert!(!res.is_error, "工具意外报错：{}", res.content);
    serde_json::from_str(&res.content).expect("工具输出必须是 JSON")
}

async fn exec_err(tool: &impl Tool, args: Value) -> String {
    let res = tool.execute(args, &test_ctx()).await.expect("execute 不应失败");
    assert!(res.is_error, "工具本该报错却成功了：{}", res.content);
    res.content
}

/// 数值按容差、其余精确的递归比对（03 附录比对规则同款哲学）。
/// **不能直接 assert_eq! 两个 Value**：serde_json 的浮点解析 fast path 有
/// 1-ulp 双舍入误差（如 -0.046432975226967516 经 to_string→from_str 变
/// -0.04643297522696752），工具输出经过 JSON 文本往返后与内存值可差 1 ulp。
fn json_close(a: &Value, b: &Value, path: &str, tol: f64, errs: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, xv) in x {
                match y.get(k) {
                    Some(yv) => json_close(xv, yv, &format!("{path}.{k}"), tol, errs),
                    None => errs.push(format!("{path}.{k}: 右侧缺少该字段")),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                errs.push(format!("{path}: 数组长度 {} != {}", x.len(), y.len()));
                return;
            }
            for (i, (xv, yv)) in x.iter().zip(y).enumerate() {
                json_close(xv, yv, &format!("{path}[{i}]"), tol, errs);
            }
        }
        (Value::Number(x), Value::Number(y)) => {
            let (xv, yv) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            if (xv - yv).abs() > tol {
                errs.push(format!("{path}: {xv} != {yv}（超出容差 {tol}）"));
            }
        }
        _ if a != b => errs.push(format!("{path}: {a} != {b}")),
        _ => {}
    }
}

fn assert_json_close(actual: &Value, expected: &Value, what: &str) {
    let mut errs = Vec::new();
    json_close(actual, expected, what, 1e-9, &mut errs);
    assert!(errs.is_empty(), "{what} 与 domain 直算不一致：\n{}", errs.join("\n"));
}

// ============================================================================
// 种子与行情构造
// ============================================================================

fn seeded_store() -> SharedStore {
    let s = Store::in_memory().unwrap();
    s.set_account(&AccountRow {
        cash: 300_000.0,
        ..AccountRow::default()
    })
    .unwrap();
    // 小仓位建 600519（100 股 @110 ≈ 占总资产 3.5%，落在「加仓」判定的 <15% 一侧）
    s.record_trade(&TradeRequest {
        code: "600519".into(),
        side: Side::Buy,
        qty: 100,
        price: 110.0,
        note: String::new(),
        meta: Some(NewHoldingMeta {
            name: "贵州茅台".into(),
            mkt: "SH".into(),
            kind: zimu_domain::Kind::Stock,
            sector: "白酒".into(),
            prev: None,
            limit_pct: None,
        }),
        fees: None,
    })
    .unwrap();
    Arc::new(Mutex::new(s))
}

/// 黄金向量 av-bull-add 的日线部分：前 24 根（第 25 根由当日实时行合成）。
/// closes = [120, 100×19, 104, 106, 108, 110]，volumes = [5000, 1000×19, 3000×4]
fn bull_kline() -> KlinePayload {
    let mut closes = vec![120.0];
    closes.extend(vec![100.0; 19]);
    closes.extend([104.0, 106.0, 108.0, 110.0]);
    let mut volumes = vec![5000.0];
    volumes.extend(vec![1000.0; 19]);
    volumes.extend(vec![3000.0; 4]);

    let today = now_shanghai().date_naive();
    let n = closes.len();
    let bars: Vec<KlineBar> = closes
        .iter()
        .zip(&volumes)
        .enumerate()
        .map(|(i, (c, v))| KlineBar {
            // 末根 = 昨天（今天留给实时行合成，synth::merge_today 条件 4）
            date: (today - Days::new((n - i) as u64)).format("%Y-%m-%d").to_string(),
            open: Some(*c),
            high: Some(*c),
            low: Some(*c),
            close: Some(*c),
            volume: Some(*v),
            amount: None,
        })
        .collect();
    KlinePayload {
        symbol: "sh600519".into(),
        kind: "stock".into(),
        kind_routed: "explicit".into(),
        adjusted: "qfq".into(),
        start: bars.first().map(|b| b.date.clone()).unwrap_or_default(),
        end: bars.last().map(|b| b.date.clone()).unwrap_or_default(),
        count: bars.len(),
        source: Some("fake_daily".into()),
        degraded: false,
        attempts: vec![],
        kline: bars,
    }
}

/// 当日实时行：price 112（合成第 25 根收盘 = av-bull-add 的 112），volume 3000
fn bull_quote() -> QuotePayload {
    let today = now_shanghai().date_naive().format("%Y-%m-%d").to_string();
    QuotePayload {
        as_of: format!("{today}T15:00:03+08:00"),
        count: 1,
        degraded: false,
        attempts: vec![],
        quotes: vec![QuoteRow {
            symbol: "sh600519".into(),
            code: "600519".into(),
            mkt: "SH".into(),
            kind: "stock".into(),
            name: Some("贵州茅台".into()),
            price: Some(112.0),
            prev: Some(110.0),
            open: Some(110.5),
            high: Some(112.5),
            low: Some(110.2),
            volume: Some(3000.0),
            amount: None,
            chg_pct: Some(1.818),
            date: Some(today),
            time: Some("15:00:03".into()),
            status: QuoteStatus::Ok,
            source: Some("fake_hq".into()),
        }],
    }
}

fn deps_with(store: SharedStore, fake: Arc<FakeApi>) -> Arc<AgentDeps> {
    AgentDeps::new(store, fake)
}

// ============================================================================
// calc_advice —— 黄金向量端到端
// ============================================================================

#[tokio::test]
async fn calc_advice_matches_golden_vector_and_archives() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let deps = deps_with(store.clone(), fake);
    let tool = CalcAdviceTool { deps };

    let env = exec(&tool, json!({ "code": "600519" })).await;
    // ADR-0029 D6：单标形态同样走批量信封（results[] 一条），模型面只有一种读法
    let out = first_result(&env);

    // —— 与 fixtures/golden/advice.json av-bull-add 期望逐位一致（当日 bar 合成后
    //    输入 = 25 根 [120,100×19,104,106,108,110,112]）——
    assert_eq!(out["ok"], true);
    assert_eq!(out["action"], "加仓");
    assert_eq!(out["action_code"], "add");
    assert_eq!(out["horizon"], "中线 1–3 月");
    let score = out["score"].as_f64().unwrap();
    assert!((score - 73.0).abs() < 1e-9, "score={score}");
    let conf = out["conf"].as_f64().unwrap();
    assert!((conf - 0.9).abs() < 1e-9, "conf={conf}");
    assert_eq!(out["target"], json!([120.96, 128.8]));
    assert_eq!(out["stop"].as_f64().unwrap(), 103.04);
    assert_eq!(out["dims"][0]["s"].as_f64().unwrap(), 87.5);
    assert_eq!(out["dims"][2]["s"].as_f64().unwrap(), 70.0);
    assert_eq!(out["stats"]["ma5"].as_f64().unwrap(), 108.0);
    assert_eq!(out["stats"]["vote_sum"], 4);
    assert_eq!(out["stats"]["vote_count"], 5);
    assert_eq!(out["kline"]["today_synthesized"], true);
    assert_eq!(out["kline"]["bars"], 25);
    assert_eq!(out["price_used"].as_f64().unwrap(), 112.0);
    assert_eq!(out["price_source"], "live_quote");
    // weight ≈ 3.5% < 15 → 建议到目标仓位；未超限不触发 sell hint
    assert_eq!(out["position"]["suggested"].as_f64().unwrap(), 15.0);
    assert_eq!(out["position"]["mode"], "target");
    assert!(out["position"]["sell_qty_hint"].is_null());

    // —— 数字列已留档（B9），文案列留空等 finalize ——
    let id = out["advice_id"].as_i64().unwrap();
    let row = zimu_agent::lock(&store).advice(id).unwrap().unwrap();
    assert_eq!(row.code, "600519");
    assert_eq!(row.action, "加仓");
    assert!((row.score - 73.0).abs() < 1e-9);
    assert_eq!(row.target_lo, Some(120.96));
    assert_eq!(row.stop, Some(103.04));
    assert_eq!(row.reason, "");
    assert!(row.risks.is_empty());
    assert!(row.data_version.starts_with("adv-v1|k="), "dv={}", row.data_version);
    assert!(row.data_version.contains("|q="), "dv={}", row.data_version);
    assert_eq!(row.dims.as_array().unwrap().len(), 4);
    assert_eq!(row.dims[0]["k"], "技术面");
}

#[tokio::test]
async fn calc_advice_refuses_without_kline() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(bull_quote()); // 有实时行但没日线 → 拒绝（不出全中性噪声结论）
    let tool = CalcAdviceTool { deps: deps_with(store, fake) };
    let err = exec_err(&tool, json!({ "code": "600519" })).await;
    assert!(err.contains("无法生成建议"), "{err}");
}

#[tokio::test]
async fn calc_advice_bare_unknown_code_rejected_b7() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = CalcAdviceTool { deps: deps_with(store, fake) };
    let err = exec_err(&tool, json!({ "code": "600000" })).await;
    assert!(err.contains("市场前缀"), "裸代码拒绝话术应指向市场前缀：{err}");
}

/// ADR-0024 端到端：超 25% 的重仓偏多票——纪律彻底不进链：
/// action = 持有（维持，得分表 w≥15−ε 分支）、返回**无 discipline_refs /
/// discipline 键**、留档 discipline_refs 恒空 `[]`、position 文案无上限锚读法。
#[tokio::test]
async fn calc_advice_over_cap_holds_with_zero_discipline() {
    let store = seeded_store();
    // 现金压到 2 万：600519 市值 1.1 万 / 总资产 3.1 万 ≈ 35.5%——旧口径先拦截
    // （持有+降至25）、再上限锚加仓（建议 ≤25% + refs 两条）；新口径只走纯得分表
    zimu_agent::lock(&store)
        .set_account(&AccountRow { cash: 20_000.0, ..AccountRow::default() })
        .unwrap();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), fake) };

    let env = exec(&tool, json!({ "code": "600519" })).await;
    let out = first_result(&env);

    // 持有维持形态：无目标区间（持有行 target null）、防线 stop 保留
    assert_eq!(out["action"], "持有");
    assert_eq!(out["action_code"], "hold");
    assert!(out["target"].is_null(), "重仓持有行无目标区间：{}", out["target"]);
    assert_eq!(out["stop"].as_f64().unwrap(), 103.04);
    assert!(out["position"]["suggested"].is_null(), "维持无 suggested");
    assert_eq!(out["position"]["mode"], "maintain");
    let text = out["position"]["text"].as_str().unwrap();
    assert!(text.contains("维持") && !text.contains('≤'), "text={text}");

    // 纪律键必须缺席（模型可见面零纪律——ADR-0024 D1）
    assert!(out.get("discipline_refs").is_none(), "返回不得带 discipline_refs");
    assert!(out.get("discipline").is_none(), "返回不得带 discipline 块");
    let note = env["note"].as_str().unwrap();
    // ADR-0024 补记：连「不要编造超限/参考线」式禁止话术也是纪律词汇载体——
    // note 里纪律词汇整体清零，反向断言锁死。
    for banned in ["纪律", "超限", "参考线", "ADR", "§"] {
        assert!(!note.contains(banned), "note 不得出现纪律词汇/内部编号（{banned}）：{note}");
    }

    // 留档读回：动作与文案照存，refs 列恒空（v5 化石列，历史行不受影响）
    let id = out["advice_id"].as_i64().unwrap();
    let row = zimu_agent::lock(&store).advice(id).unwrap().unwrap();
    assert_eq!(row.action, "持有");
    assert!(row.position.contains("维持"));
    assert_eq!(row.discipline_refs, json!([]), "新行纪律列恒空（ADR-0024）");
}

// ============================================================================
// finalize_advice —— 文字归模型，数字不可改写
// ============================================================================

#[tokio::test]
async fn finalize_fills_text_only_and_requires_risks() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let deps = deps_with(store.clone(), fake);
    let calc = CalcAdviceTool { deps: deps.clone() };
    let fin = FinalizeAdviceTool { deps };

    let calc_out = exec(&calc, json!({ "code": "600519" })).await;
    let id = first_result(&calc_out)["advice_id"].as_i64().unwrap();

    // risks 空 → 拒绝（03 §10：至少一条）
    let err = exec_err(&fin, json!({ "advice_id": id, "reason": "回踩不破 MA20", "risks": [] })).await;
    assert!(err.contains("至少一条"), "{err}");
    // reason 空 → 拒绝
    let err = exec_err(&fin, json!({ "advice_id": id, "reason": "  ", "risks": ["x"] })).await;
    assert!(err.contains("reason"), "{err}");
    // id 不存在 → 拒绝
    let err = exec_err(&fin, json!({ "advice_id": 424242, "reason": "x", "risks": ["y"] })).await;
    assert!(err.contains("不存在"), "{err}");

    // 正常回填：文案进库，数字列一字不动
    let done = exec(
        &fin,
        json!({ "advice_id": id, "reason": "回踩不破 MA20，量能配合；收盘跌破止损价 103.04 则结论失效。", "risks": ["放量下跌则资金面判断失效"] }),
    )
    .await;
    assert!(
        first_result(&done)["archived"]["reason"]
            .as_str()
            .unwrap()
            .contains("103.04")
    );
    let row = zimu_agent::lock(&store).advice(id).unwrap().unwrap();
    assert!((row.score - 73.0).abs() < 1e-9);
    assert_eq!(row.stop, Some(103.04));
    assert_eq!(row.risks, vec!["放量下跌则资金面判断失效".to_string()]);
}

// ============================================================================
// ADR-0029 批量面（`07` C20 拍板：两件都支持一次调用多标的，≤10 逐条独立）
// ============================================================================

/// **不变量②**：批量不是「近似版」——同一标的路径同函数，逐位读出与单标一致
/// （除各自独立的 advice_id）。批量改的是轮数，不是数字。
#[tokio::test]
async fn calc_advice_batch_numbers_identical_to_single_call() {
    // 信封里与留档行有关的两个键每次调用都不同（自增 id / 分钟级时间戳），比对时剥掉
    fn comparable(v: &Value) -> Value {
        let mut o = v.as_object().expect("results 项应是对象").clone();
        o.remove("advice_id");
        o.remove("generated_at");
        Value::Object(o)
    }

    let one = FakeApi::arc();
    one.set_kline(bull_kline());
    one.set_quote(bull_quote());
    let single = exec(
        &CalcAdviceTool { deps: deps_with(seeded_store(), one) },
        json!({ "code": "600519" }),
    )
    .await;

    let two = FakeApi::arc();
    two.set_kline(bull_kline());
    two.set_quote(bull_quote());
    let batch = exec(
        &CalcAdviceTool { deps: deps_with(seeded_store(), two) },
        json!({ "codes": ["600519"] }),
    )
    .await;

    assert_eq!(single["count"], 1);
    assert_eq!(batch["count"], 1);
    assert_eq!(
        comparable(&single["results"][0]),
        comparable(&batch["results"][0]),
        "单标与批量必须逐字段相同（同一条打分与组装路径）"
    );
}

/// **取数姿态**：多只时实时行情合并成一次请求（ADR-0029 D5），日线逐标串行
/// （`/kline` 是单标端点，N 只 = N 次）；每只一行留档、各有独立 advice_id
#[tokio::test]
async fn calc_advice_batch_merges_quote_and_archives_one_row_each() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    let mut q = bull_quote();
    let mut second = q.quotes[0].clone();
    second.symbol = "sz000001".into();
    second.code = "000001".into();
    second.mkt = "SZ".into();
    second.name = Some("平安银行".into());
    q.quotes.push(second);
    q.count = 2;
    fake.set_quote(q);
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), fake.clone()) };

    let out = exec(&tool, json!({ "codes": ["600519", "sz000001"] })).await;
    assert_eq!(out["count"], 2);
    assert_eq!(out["advised"], 2);
    assert_eq!(out["failed"], 0);
    assert_eq!(fake.quote_calls.load(Ordering::SeqCst), 1, "行情必须合并一次请求");
    assert_eq!(fake.kline_calls.load(Ordering::SeqCst), 2, "日线逐标请求（无批量端点）");

    let rows = out["results"].as_array().unwrap();
    let id_a = rows[0]["advice_id"].as_i64().unwrap();
    let id_b = rows[1]["advice_id"].as_i64().unwrap();
    assert!(id_a > 0 && id_b > 0 && id_a != id_b, "一只一行、各有独立 id");
    assert_eq!(rows[0]["code"], "600519");
    assert_eq!(rows[0]["action"], "加仓", "持仓内的茅台走加仓形态（weight<15）");
    assert_eq!(rows[1]["code"], "000001");
    assert_eq!(rows[1]["name"], "平安银行");

    let s = zimu_agent::lock(&store);
    assert_eq!(s.list_advice(Some("600519"), 5).unwrap().len(), 1);
    assert_eq!(s.list_advice(Some("000001"), 5).unwrap().len(), 1);
    assert!(
        out["note"].as_str().unwrap().contains("items"),
        "批量成功的 note 要指引一次整批归档：{}",
        out["note"]
    );
}

/// **不变量③**：某只日线取不到只拒那一条，其余照常出数落档（不连坐、不整批失败）
#[tokio::test]
async fn calc_advice_batch_isolates_missing_kline() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    fake.fail_kline_for("sh601318");
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({ "codes": ["600519", "sh601318"] })).await;
    assert_eq!(out["advised"], 1, "成档的那条不受影响");
    assert_eq!(out["failed"], 1);
    let rows = out["results"].as_array().unwrap();
    assert_eq!(rows[0]["ok"], true);
    assert_eq!(rows[1]["ok"], false);
    assert_eq!(rows[1]["code"], "601318");
    assert!(rows[1]["error"].as_str().unwrap().contains("无法生成建议"), "{:?}", rows[1]);
    assert!(rows[1].get("advice_id").is_none(), "失败的那条不得有留档行");
    assert_eq!(zimu_agent::lock(&store).list_advice(None, 10).unwrap().len(), 1);
    assert!(out["note"].as_str().unwrap().contains("别只报成功数"), "{}", out["note"]);
}

/// **不变量④**：裸码与前缀两种写法是同一标的 → 折叠成一条（否则同批写分身留档行）
#[tokio::test]
async fn calc_advice_batch_folds_duplicate_symbol() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), fake.clone()) };

    let out = exec(&tool, json!({ "codes": ["600519", "sh600519", "SH600519"] })).await;
    assert_eq!(out["count"], 1, "三种写法折叠为一条：{out}");
    assert_eq!(fake.kline_calls.load(Ordering::SeqCst), 1, "折叠后只取一次日线");
    assert_eq!(zimu_agent::lock(&store).list_advice(Some("600519"), 5).unwrap().len(), 1);
    assert!(out["note"].as_str().unwrap().contains("折叠"), "{}", out["note"]);
}

/// 形状闸门：超上限拒绝（并给分批指引）、两种形态混给拒绝、空入参拒绝
#[tokio::test]
async fn calc_advice_batch_rejects_over_cap_mixed_and_empty_forms() {
    let store = seeded_store();
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), FakeApi::arc()) };

    let many: Vec<String> = (1..=11).map(|i| format!("sh{}", 600000 + i)).collect();
    let err = exec_err(&tool, json!({ "codes": many })).await;
    assert!(err.contains("一次最多 10 只"), "{err}");
    assert!(err.contains("分批"), "超限要给分批出路：{err}");

    let err = exec_err(&tool, json!({ "code": "600519", "codes": ["sz000001"] })).await;
    assert!(err.contains("二选一"), "{err}");

    let err = exec_err(&tool, json!({ "codes": [] })).await;
    assert!(err.contains("缺少标的"), "{err}");

    let err = exec_err(&tool, json!({ "codes": ["600519", "  "] })).await;
    assert!(err.contains("空元素"), "{err}");

    assert!(zimu_agent::lock(&store).list_advice(None, 10).unwrap().is_empty(), "形状问题不落任何行");
}

/// 整批未成仍是失败态（ADR-0029 D4）：保住技能模板「本工具报错 → 停止并如实转告」
/// 那条硬规则的触发条件，但 content 仍是信封 JSON，逐条 error 读得到
#[tokio::test]
async fn calc_advice_all_failed_keeps_error_signal_with_envelope() {
    let store = seeded_store();
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let res = tool
        .execute(json!({ "codes": ["600000", "sh600001"] }), &test_ctx())
        .await
        .unwrap();
    assert!(res.is_error, "一条都没成 → 必须报失败态");
    let v: Value = serde_json::from_str(&res.content).expect("content 仍是信封 JSON");
    assert_eq!(v["advised"], 0);
    assert_eq!(v["failed"], 2);
    assert!(v["results"][0]["error"].as_str().unwrap().contains("市场前缀"));
    assert!(v["note"].as_str().unwrap().contains("不要编数字"), "{}", v["note"]);
}

/// 批量回填：逐条归档，某条 risks 为空只拒那一条（红线不变：每条 risks 至少一条）
#[tokio::test]
async fn finalize_advice_batch_archives_each_and_isolates_bad_items() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let calc = CalcAdviceTool { deps: deps_with(store.clone(), fake.clone()) };
    let fin = FinalizeAdviceTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&calc, json!({ "codes": ["600519", "sz000001"] })).await;
    let rows = out["results"].as_array().unwrap();
    let id_ok = rows[0]["advice_id"].as_i64().unwrap();
    let id_bad = rows[1]["advice_id"].as_i64().unwrap();

    let done = exec(
        &fin,
        json!({ "items": [
            { "advice_id": id_ok, "reason": "回踩不破 MA20，量能配合；收盘跌破止损价 103.04 则结论失效。",
              "risks": ["放量下跌则资金面判断失效"] },
            { "advice_id": id_bad, "reason": "看起来不错", "risks": [] },
            { "advice_id": 999999, "reason": "不存在的行", "risks": ["x"] },
        ] }),
    )
    .await;
    assert_eq!(done["count"], 3);
    assert_eq!(done["archived"], 1);
    assert_eq!(done["failed"], 2);
    let results = done["results"].as_array().unwrap();
    assert_eq!(results[0]["ok"], true);
    assert!(results[0]["archived"]["reason"].as_str().unwrap().contains("103.04"));
    assert!(results[1]["error"].as_str().unwrap().contains("至少一条"), "{:?}", results[1]);
    assert!(results[2]["error"].as_str().unwrap().contains("不存在"), "{:?}", results[2]);
    assert!(done["note"].as_str().unwrap().contains("别只报成功数"), "{}", done["note"]);

    let s = zimu_agent::lock(&store);
    let row = s.advice(id_ok).unwrap().unwrap();
    assert!(!row.reason.is_empty(), "成的那条文案进库");
    assert!((row.score - 73.0).abs() < 1e-9, "数字列不受文案侧影响");
    let bad = s.advice(id_bad).unwrap().unwrap();
    assert_eq!(bad.reason, "", "被拒的那条文案没落库");
    assert!(bad.risks.is_empty());
}

/// 回填的形状闸门与同 id 折叠：混给拒绝、同 advice_id 重复给只保留最后一条
#[tokio::test]
async fn finalize_advice_batch_rejects_mixed_and_folds_same_id() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bull_kline());
    fake.set_quote(bull_quote());
    let calc = CalcAdviceTool { deps: deps_with(store.clone(), fake.clone()) };
    let fin = FinalizeAdviceTool { deps: deps_with(store.clone(), fake) };
    let id = exec(&calc, json!({ "code": "600519" })).await["results"][0]["advice_id"]
        .as_i64()
        .unwrap();

    let err = exec_err(
        &fin,
        json!({ "advice_id": id, "reason": "x", "risks": ["y"],
                "items": [{ "advice_id": id, "reason": "z", "risks": ["w"] }] }),
    )
    .await;
    assert!(err.contains("二选一"), "{err}");

    let err = exec_err(&fin, json!({ "reason": "没有 id", "risks": ["有"] })).await;
    assert!(err.contains("advice_id 缺失"), "{err}");

    let out = exec(
        &fin,
        json!({ "items": [
            { "advice_id": id, "reason": "第一版文案", "risks": ["旧"] },
            { "advice_id": id, "reason": "第二版文案", "risks": ["新"] },
        ] }),
    )
    .await;
    assert_eq!(out["count"], 1, "同 advice_id 折叠为一条：{out}");
    let row = zimu_agent::lock(&store).advice(id).unwrap().unwrap();
    assert_eq!(row.reason, "第二版文案", "后给覆盖先给");
    assert!(out["note"].as_str().unwrap().contains("折叠"), "{}", out["note"]);
}

// ============================================================================
// get_quote / get_holdings —— 数字与 domain 同源（纪律键缺席断言见 ADR-0024）
// ============================================================================

#[tokio::test]
async fn get_quote_attaches_domain_limit_prices() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    // 昨收 1421 + 数据层配置 limit_pct=10 → 限价与 03 §2 整数单元 half-up 同源
    let mut q = bull_quote();
    q.quotes[0].price = Some(1437.0);
    q.quotes[0].prev = Some(1421.0);
    fake.set_quote(q);
    {
        let s = zimu_agent::lock(&store);
        s.apply_quotes(&[zimu_store::QuoteUpdate {
            code: "600519".into(),
            price: Some(1437.0),
            prev: Some(1421.0),
            name: None,
            limit_pct: Some(10),
            ts: "2026-10-28 15:00".into(),
        }])
        .unwrap();
    }
    let tool = GetQuoteTool { deps: deps_with(store, fake) };
    let out = exec(&tool, json!({ "codes": "600519" })).await;
    let row = &out["quotes"][0];
    // 1421 × 1.1 = 1563.1，1421 × 0.9 = 1278.9（half-up 整数单元，与契约测试同锚）
    assert_eq!(row["limit_up"].as_f64().unwrap(), 1563.1);
    assert_eq!(row["limit_down"].as_f64().unwrap(), 1278.9);
    assert_eq!(row["limit_pct"], 10);
    assert_eq!(row["status"], "ok");

    // 非持仓裸代码 → 拒绝并指向市场前缀；前缀形态可查
    let err = exec_err(&tool, json!({ "codes": "600000" })).await;
    assert!(err.contains("市场前缀"), "{err}");
}

#[tokio::test]
async fn holdings_match_domain_bitwise_and_carry_no_discipline() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let deps = deps_with(store.clone(), fake);

    let h = exec(&GetHoldingsTool { deps }, json!({})).await;
    let view = zimu_agent::lock(&store).portfolio().unwrap();
    assert_json_close(&h["portfolio"], &serde_json::to_value(&view).unwrap(), "组合全景");
    // ADR-0024：get_holdings 不再携带纪律块——组合中性事实（per/agg）照常同源
    assert!(h.get("discipline").is_none(), "get_holdings 返回不得带 discipline 键");
    // weight 分母口径提示必须在（03 §5：两个分母并存）
    assert!(h["note"].as_str().unwrap().contains("分母"));
    // 纪律工具已退役（注册面兜底：DOMAIN_TOOL_NAMES 无 calc_discipline）
    assert!(
        !zimu_agent::tools::DOMAIN_TOOL_NAMES.contains(&"calc_discipline"),
        "calc_discipline 必须已从领域工具清单退役"
    );
}

// ============================================================================
// refresh_quotes / simulate_trade / market_status
// ============================================================================

#[tokio::test]
async fn refresh_quotes_writes_and_recalculates() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let mut q = bull_quote();
    q.quotes[0].price = Some(120.0);
    q.quotes[0].prev = Some(110.0);
    fake.set_quote(q);
    let tool = RefreshQuotesTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({})).await;
    assert_eq!(out["updated"], 1);
    assert_eq!(out["skipped"], json!([]));
    // 回写后 recalc 重算：price 120、prev 110 → day_chg = 10/110×100
    let per = &out["portfolio"]["per"][0];
    let expected_chg = (120.0 - 110.0) / 110.0 * 100.0;
    assert!((per["day_chg"].as_f64().unwrap() - expected_chg).abs() < 1e-9);
    // limit_pct 未配置 → 推断 10（600 开头主板）
    assert_eq!(zimu_agent::lock(&store).holdings().unwrap()[0].limit_pct, Some(10));

    // sidecar 挂 → 如实报错，不写库
    let fake2 = FakeApi::arc();
    fake2.set_down(true);
    let tool2 = RefreshQuotesTool { deps: deps_with(store.clone(), fake2) };
    let err = exec_err(&tool2, json!({})).await;
    assert!(err.contains("不可达"), "{err}");
}

// ---- 行业补全（P7-T6/ADR-0016）----

fn sector_quote_row(symbol: &str, code: &str, kind: &str) -> QuoteRow {
    QuoteRow {
        symbol: symbol.into(),
        code: code.into(),
        mkt: "SH".into(),
        kind: kind.into(),
        name: Some(format!("标的{code}")),
        price: Some(10.0),
        prev: Some(9.5),
        open: None,
        high: None,
        low: None,
        volume: Some(1000.0),
        amount: None,
        chg_pct: None,
        date: Some("2026-11-15".into()),
        time: Some("15:00:00".into()),
        status: QuoteStatus::Ok,
        source: Some("fake_hq".into()),
    }
}

fn sector_test_quote() -> QuotePayload {
    QuotePayload {
        as_of: "2026-11-15T15:00:00+08:00".into(),
        count: 4,
        degraded: false,
        attempts: vec![],
        quotes: vec![
            sector_quote_row("sh600519", "600519", "stock"),
            sector_quote_row("sh510300", "510300", "etf"),
            sector_quote_row("sh113050", "113050", "cb"),
            sector_quote_row("sh601166", "601166", "stock"),
        ],
    }
}

/// 四持仓：空串股票/ETF/转债 + 手工非空股票（601166）
fn sector_test_store() -> SharedStore {
    let s = Store::in_memory().unwrap();
    s.set_account(&AccountRow { cash: 1_000_000.0, ..AccountRow::default() }).unwrap();
    for (code, kind, sector) in [
        ("600519", zimu_domain::Kind::Stock, ""),
        ("510300", zimu_domain::Kind::Etf, ""),
        ("113050", zimu_domain::Kind::Cb, ""),
        ("601166", zimu_domain::Kind::Stock, "手工银行"),
    ] {
        s.record_trade(&TradeRequest {
            code: code.into(),
            side: Side::Buy,
            qty: 100,
            price: 10.0,
            note: String::new(),
            meta: Some(NewHoldingMeta {
                name: format!("标的{code}"),
                mkt: "SH".into(),
                kind,
                sector: sector.into(),
                prev: None,
                limit_pct: None,
            }),
            fees: None,
        })
        .unwrap();
    }
    Arc::new(Mutex::new(s))
}

#[tokio::test]
async fn refresh_quotes_fills_empty_sectors() {
    let store = sector_test_store();
    let fake = FakeApi::arc();
    fake.set_quote(sector_test_quote());
    fake.set_sector_map(SectorMapPayload {
        as_of: "2026-11-15T10:00:00+08:00".into(),
        count: 2,
        source: Some("sina_sector".into()),
        degraded: false,
        attempts: vec![],
        sectors: [
            ("600519".to_string(), "酿酒行业".to_string()),
            ("601166".to_string(), "金融行业".to_string()),
        ]
        .into_iter()
        .collect(),
    });
    let tool = RefreshQuotesTool { deps: deps_with(store.clone(), fake) };
    let out = exec(&tool, json!({})).await;
    assert_eq!(out["updated"], 4);
    let hs = zimu_agent::lock(&store).holdings().unwrap();
    let sec = |code: &str| hs.iter().find(|h| h.code == code).unwrap().sector.clone();
    assert_eq!(sec("600519"), "酿酒行业", "空串股票查映射补全");
    assert_eq!(sec("510300"), "基金", "ETF 按 kind 单列");
    assert_eq!(sec("113050"), "转债", "转债按 kind 单列");
    assert_eq!(sec("601166"), "手工银行", "手工非空值不被映射覆盖");
    // 响应 portfolio 自带补全后的 sector（recalc 在补全后跑）
    let agg_sectors = out["portfolio"]["agg"]["sectors"].as_array().unwrap();
    assert!(agg_sectors.iter().any(|s| s["name"] == "酿酒行业"));
}

#[tokio::test]
async fn refresh_quotes_sector_map_down_still_writes_quotes() {
    let store = sector_test_store();
    let fake = FakeApi::arc();
    fake.set_quote(sector_test_quote());
    // sector_map 未配置 → unavailable；行情照写，股票 sector 留空，ETF/转债仍按 kind 补
    let tool = RefreshQuotesTool { deps: deps_with(store.clone(), fake) };
    let out = exec(&tool, json!({})).await; // 工具不报错
    assert_eq!(out["updated"], 4, "行情回写不受映射失败影响");
    let hs = zimu_agent::lock(&store).holdings().unwrap();
    let sec = |code: &str| hs.iter().find(|h| h.code == code).unwrap().sector.clone();
    assert_eq!(sec("600519"), "", "映射失败股票留空不伪造");
    assert_eq!(sec("510300"), "基金", "ETF 不依赖映射仍补");
    assert_eq!(sec("113050"), "转债", "转债不依赖映射仍补");
}

#[tokio::test]
async fn simulate_trade_previews_without_writing() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let deps = deps_with(store.clone(), fake);
    let tool = SimulateTradeTool { deps };

    // 正常试算：与 store.simulate_trade 逐位一致（同一函数）
    let out = exec(&tool, json!({ "code": "600519", "side": "buy", "qty": 100, "price": 112.0 })).await;
    let req = zimu_store::TradeRequest {
        code: "600519".into(),
        side: Side::Buy,
        qty: 100,
        price: 112.0,
        note: String::new(),
        meta: None,
        fees: None,
    };
    let expected = zimu_agent::lock(&store).simulate_trade(&req).unwrap();
    // ADR-0024 补记：工具输出在 store 结果基础上剥除 over_limit 纪律布尔——
    // 对拍时同步剥除；缺席本身另作模型可见面零纪律断言。
    let mut expected_v = serde_json::to_value(&expected).unwrap();
    assert!(out["preview"]["outcome"].get("over_limit").is_none(), "模型面不得带纪律布尔");
    expected_v["outcome"]
        .as_object_mut()
        .unwrap()
        .remove("over_limit");
    assert_json_close(&out["preview"], &expected_v, "试算预览");
    assert!(
        !out["preview"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap_or_default().contains("25")),
        "warnings 不得带纪律提示：{}",
        out["preview"]["warnings"]
    );
    // 试算不落库：持仓股数不变
    assert_eq!(zimu_agent::lock(&store).holdings().unwrap()[0].shares, 100);

    // 卖出无持仓标的 → 规则拒绝
    let err = exec_err(&tool, json!({ "code": "600000", "side": "sell", "qty": 100, "price": 10.0 })).await;
    assert!(err.contains("拒绝") && err.contains("600000"), "{err}");
}

#[tokio::test]
async fn market_status_survives_dead_sidecar() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_down(true);
    let tool = MarketStatusTool { deps: deps_with(store, fake) };
    let out = exec(&tool, json!({})).await; // 永不失败：降级如实标注
    assert_eq!(out["market_online"], false);
    assert!(out["market_error"].is_string());
    assert_eq!(out["calendar_available"], false); // 无日历 → 工作日启发式
    assert!(out["clock"]["state"].is_string()); // 时钟照走针
}

// ============================================================================
// 写账本三件（ADR-0012：自动落账 + 读回，流水只增不改）
// ============================================================================

#[tokio::test]
async fn record_trade_writes_ledger_with_agent_note_mark() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = RecordTradeTool { deps: deps_with(store.clone(), fake) };

    // 成功路径：再买 100 股 @112，用户 note 后追加来源标记
    let out = exec(&tool, json!({ "code": "600519", "side": "buy", "qty": 100, "price": 112.0, "note": "加仓" })).await;
    let receipt = &out["receipt"];
    assert_eq!(receipt["trade"]["qty"], 100);
    assert_eq!(receipt["trade"]["note"], "加仓（经智能体录入）");
    assert_eq!(receipt["removed"], false);
    // 读回指令内嵌在工具返回里（模型必然看到，ADR-0012 防线第二层）
    assert!(out["note"].as_str().unwrap().contains("宣读"));
    // ADR-0024 补记：收据的模型可见面同样剥除纪律布尔
    assert!(out["receipt"]["preview"]["outcome"].get("over_limit").is_none());
    // 账本落地：持仓 200 股、流水 +1、现金联动（100×112 + 费用）
    let s = zimu_agent::lock(&store);
    assert_eq!(s.holdings().unwrap()[0].shares, 200);
    assert_eq!(s.trades(50).unwrap().len(), 2); // seeded 1 笔 + 本笔
    assert!(s.account().unwrap().cash < 300_000.0 - 11_200.0);
    drop(s);

    // note 为空 → 只落来源标记
    let out2 = exec(&tool, json!({ "code": "600519", "side": "buy", "qty": 100, "price": 110.0 })).await;
    assert_eq!(out2["receipt"]["trade"]["note"], "（经智能体录入）");
}

#[tokio::test]
async fn record_trade_rejects_and_leaves_ledger_untouched() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = RecordTradeTool { deps: deps_with(store.clone(), fake) };
    let before_cash = zimu_agent::lock(&store).account().unwrap().cash;
    let before_trades = zimu_agent::lock(&store).trades(50).unwrap().len();

    // 非整手买入 → lot 校验拒绝（03 §1）
    let err = exec_err(&tool, json!({ "code": "600519", "side": "buy", "qty": 50, "price": 112.0 })).await;
    assert!(err.contains("拒绝"), "{err}");
    // 卖出超持有 → exceeds_held 拒绝
    let err = exec_err(&tool, json!({ "code": "600519", "side": "sell", "qty": 200, "price": 112.0 })).await;
    assert!(err.contains("拒绝"), "{err}");
    // 现金不足 → InsufficientCash（300k 买不起 10000 股 ×112）
    let err = exec_err(&tool, json!({ "code": "600519", "side": "buy", "qty": 10000, "price": 112.0 })).await;
    assert!(err.contains("现金不足"), "{err}");

    // 零副作用：流水行数与现金分毫不动（事务性 store 保证，此处断言钉死）
    let s = zimu_agent::lock(&store);
    assert_eq!(s.trades(50).unwrap().len(), before_trades);
    assert_eq!(s.account().unwrap().cash, before_cash);
}

// ============================================================================
// P7-T31 / ADR-0035：单笔费用覆盖（03 §3.1）——工具面半边（收据标注 + 流水读回）
// ============================================================================

#[tokio::test]
async fn record_trade_fee_override_receipt_and_readback() {
    // TC1 + TC4：转债中签缴款按交割单实收（三项全 0）落账——来源必须同时出现在
    // 收据、试算块与 get_trades 读回里，且摊薄成本/现金随之改（不是只改了费用字段）。
    let store = seeded_store();
    let tool = RecordTradeTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let out = exec(
        &tool,
        json!({
            "code": "113071", "side": "buy", "qty": 10, "price": 100.0,
            "note": "智领转债中签缴款",
            "meta": { "name": "智领转债", "mkt": "SH", "kind": "cb" },
            "fees": { "commission": 0.0, "stamp_tax": 0.0, "transfer_fee": 0.0, "source": "broker_statement" }
        }),
    )
    .await;
    let receipt = &out["receipt"];
    assert_eq!(receipt["trade"]["fee"], 0.0);
    assert_eq!(receipt["trade"]["fee_source"], "broker_statement");
    assert_eq!(receipt["preview"]["fee_detail"]["rule"], "override");
    assert!(
        (receipt["holding_after"]["cost"].as_f64().unwrap() - 100.0).abs() < 1e-9,
        "摊薄成本须 = 1000/10（缺省表会算成 100.50）"
    );
    // 来源宣读要求内嵌在返回 note 里（模型必然看到，ADR-0012 防线第二层）
    assert!(out["note"].as_str().unwrap().contains("fee_source"), "{:?}", out["note"]);

    // get_trades 对话侧读回同一来源
    let gt = GetTradesTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let rows = exec(&gt, json!({ "limit": 5 })).await;
    let hit = rows["trades"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["code"] == "113071")
        .expect("流水里应有本笔");
    assert_eq!(hit["fee_source"], "broker_statement");
    // 未给 fees 的既有行仍是估算来源（历史行 NULL 读回落 model_estimate）
    let seeded = rows["trades"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["code"] == "600519")
        .expect("seeded 流水应在");
    assert_eq!(seeded["fee_source"], "model_estimate");
}

#[tokio::test]
async fn record_trade_rejects_partial_or_invalid_fees() {
    // 整包要求由结构强制（缺项即参数不符）；「覆盖必须自带实收来源」与负值由存储层拒。
    let store = seeded_store();
    let tool = RecordTradeTool { deps: deps_with(store.clone(), FakeApi::arc()) };

    let err = exec_err(
        &tool,
        json!({
            "code": "600519", "side": "buy", "qty": 100, "price": 112.0,
            "fees": { "commission": 0.0, "stamp_tax": 0.0, "source": "broker_statement" }
        }),
    )
    .await;
    assert!(err.contains("参数不符"), "半包覆盖应在参数层被拒：{err}");

    let err = exec_err(
        &tool,
        json!({
            "code": "600519", "side": "buy", "qty": 100, "price": 112.0,
            "fees": { "commission": 0.0, "stamp_tax": 0.0, "transfer_fee": 0.0, "source": "model_estimate" }
        }),
    )
    .await;
    assert!(err.contains("来源"), "覆盖禁止把来源填成估算：{err}");

    let err = exec_err(
        &tool,
        json!({
            "code": "600519", "side": "buy", "qty": 100, "price": 112.0,
            "fees": { "commission": -1.0, "stamp_tax": 0.0, "transfer_fee": 0.0, "source": "broker_statement" }
        }),
    )
    .await;
    assert!(err.contains("费用不能为负"), "{err}");

    assert_eq!(zimu_agent::lock(&store).trades(50).unwrap().len(), 1, "三次拒绝零写入");
}

#[tokio::test]
async fn record_trade_fee_override_does_not_bypass_checks_or_cash() {
    // TC7 工具面：费用归零不得绕过整手校验，也不得让现金校验失去意义（03 §3.1 第 3 条）。
    let store = seeded_store();
    let tool = RecordTradeTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let fees = json!({ "commission": 0.0, "stamp_tax": 0.0, "transfer_fee": 0.0, "source": "broker_statement" });

    let err = exec_err(
        &tool,
        json!({ "code": "600519", "side": "buy", "qty": 50, "price": 112.0, "fees": fees }),
    )
    .await;
    assert!(err.contains("拒绝"), "整手校验不受费用参数影响：{err}");

    let err = exec_err(
        &tool,
        json!({ "code": "600519", "side": "buy", "qty": 10000, "price": 112.0, "fees": fees }),
    )
    .await;
    assert!(err.contains("现金不足"), "费用清零后现金校验仍须生效：{err}");
}

#[tokio::test]
async fn adjust_cash_sets_absolute_value_with_delta() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = AdjustCashTool { deps: deps_with(store.clone(), fake) };
    let before = zimu_agent::lock(&store).account().unwrap().cash;

    let out = exec(&tool, json!({ "cash": 250_000.0, "reason": "对账单校正" })).await;
    assert_eq!(out["before"].as_f64().unwrap(), before);
    assert_eq!(out["after"], 250_000.0);
    assert!((out["delta"].as_f64().unwrap() - (250_000.0 - before)).abs() < 1e-9);
    assert_eq!(out["reason"], "对账单校正");
    assert_eq!(zimu_agent::lock(&store).account().unwrap().cash, 250_000.0);

    // 负现金 → store BadInput 拒绝（现金下限是业务事实）
    let err = exec_err(&tool, json!({ "cash": -1.0 })).await;
    assert!(err.contains("现金不能为负"), "{err}");
    // 缺 cash → 参数错误
    let err = exec_err(&tool, json!({})).await;
    assert!(err.contains("cash"), "{err}");
}

#[tokio::test]
async fn get_trades_reads_ledger_newest_first_with_limit() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let deps = deps_with(store.clone(), fake);
    let rec = RecordTradeTool { deps: deps.clone() };
    for _ in 0..3 {
        exec(&rec, json!({ "code": "600519", "side": "buy", "qty": 100, "price": 110.0 })).await;
    }
    let tool = GetTradesTool { deps };

    let out = exec(&tool, json!({})).await; // 缺省 limit 20
    assert_eq!(out["count"], 4); // seeded 1 + 3
    assert_eq!(out["limit"], 20);
    // 最新在前：首条是工具写入的（带来源标记），seeded 那笔 note 为空
    assert!(out["trades"][0]["note"].as_str().unwrap().contains("经智能体录入"));

    let out = exec(&tool, json!({ "limit": 2 })).await;
    assert_eq!(out["count"], 2);
    let out = exec(&tool, json!({ "limit": 999 })).await; // 上限 50（对话侧省 context）
    assert_eq!(out["limit"], 50);
}

#[test]
fn ledger_tools_are_auto_commit_per_adr_0012() {
    // 把拍板钉进测试：写账本/流水三件全部免确认（自动落账 + 读回）。
    // 翻回逐笔确认 = 改三个 requires_confirmation() 为 true（ADR-0012 被否决项 B）。
    let store = seeded_store();
    let fake = FakeApi::arc();
    let deps = deps_with(store, fake);
    assert!(!RecordTradeTool { deps: deps.clone() }.requires_confirmation());
    assert!(!AdjustCashTool { deps: deps.clone() }.requires_confirmation());
    assert!(!GetTradesTool { deps }.requires_confirmation());
}

// ============================================================================
// 持仓快照校正两件（ADR-0013：初始化映射 / 定期校准 / 场外变动）
// ============================================================================

#[tokio::test]
async fn upsert_holding_creates_edits_with_audit_trail_and_three_untouched() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = UpsertHoldingTool { deps: deps_with(store.clone(), fake) };

    // 新建：奇零股 150 合法（快照校正跳过 lot 校验，03 §13）
    let out = exec(&tool, json!({
        "code": "000001", "name": "平安银行", "mkt": "SZ", "kind": "stock",
        "sector": "银行", "shares": 150, "cost": 10.5, "note": "初始化搬入"
    })).await;
    assert_eq!(out["changed"], true);
    assert_eq!(out["holding"]["shares"], 150);
    assert!(out["note"].as_str().unwrap().contains("三不动"));

    // 留痕：op=create、note 用户备注 + 来源标记；三不动：现金/流水分毫不动
    let s = zimu_agent::lock(&store);
    let edits = s.holding_edits(10).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].op, zimu_store::EditOp::Create);
    assert!(edits[0].note.contains("初始化搬入"));
    assert!(edits[0].note.contains("经智能体录入"));
    assert_eq!(s.trades(50).unwrap().len(), 1); // seeded 那笔，校正不写流水
    // 三不动之现金：仍是 seeded 买入后的原值（11000 + 佣金 5 + 过户费 0.11）
    assert!((s.account().unwrap().cash - (300_000.0 - 11_005.11)).abs() < 1e-9);
    drop(s);

    // 编辑：整行覆盖改 shares，其余字段原样带回
    let out = exec(&tool, json!({
        "code": "000001", "name": "平安银行", "mkt": "SZ", "kind": "stock",
        "sector": "银行", "shares": 200, "cost": 10.5
    })).await;
    assert_eq!(out["changed"], true);
    assert_eq!(out["holding"]["shares"], 200);
    let s = zimu_agent::lock(&store);
    let edits = s.holding_edits(10).unwrap(); // 最新在前
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].op, zimu_store::EditOp::Update);
    assert_eq!(edits[0].before.as_ref().unwrap().shares, 150);
    drop(s);

    // 幂等：与现值逐位一致 → changed=false、不留痕
    let out = exec(&tool, json!({
        "code": "000001", "name": "平安银行", "mkt": "SZ", "kind": "stock",
        "sector": "银行", "shares": 200, "cost": 10.5
    })).await;
    assert_eq!(out["changed"], false);
    assert!(out["note"].as_str().unwrap().contains("幂等"));
    assert_eq!(zimu_agent::lock(&store).holding_edits(10).unwrap().len(), 2);
}

#[tokio::test]
async fn upsert_holding_rejects_bad_input_without_side_effects() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = UpsertHoldingTool { deps: deps_with(store.clone(), fake) };

    // shares=0 → validate_upsert 拒绝（≥1，奇零股也至少 1 股）
    let err = exec_err(&tool, json!({
        "code": "000001", "name": "平安银行", "mkt": "SZ", "kind": "stock",
        "shares": 0, "cost": 10.5
    })).await;
    assert!(err.contains("被拒"), "{err}");
    // 零副作用：无留痕、无新持仓行
    let s = zimu_agent::lock(&store);
    assert!(s.holding_edits(10).unwrap().is_empty());
    assert_eq!(s.holdings().unwrap().len(), 1); // 只有 seeded 600519
}

#[tokio::test]
async fn remove_holding_deletes_row_keeps_trades_and_leaves_delete_trail() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    let tool = RemoveHoldingTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({ "code": "600519" })).await;
    assert_eq!(out["removed"]["code"], "600519");
    assert!(out["note"].as_str().unwrap().contains("流水保留"));
    let s = zimu_agent::lock(&store);
    assert!(s.holdings().unwrap().is_empty());
    assert_eq!(s.trades(50).unwrap().len(), 1); // 流水保留（holding_code 非外键）
    let edits = s.holding_edits(10).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].op, zimu_store::EditOp::Delete);
    assert!(edits[0].before.is_some() && edits[0].after.is_none()); // before 快照可恢复
    drop(s);

    // 再删同一标的 → 如实报错，不假装成功
    let err = exec_err(&tool, json!({ "code": "600519" })).await;
    assert!(err.contains("没有"), "{err}");
}

#[test]
fn snapshot_tools_are_auto_commit_per_adr_0013() {
    // ADR-0013 选项 A：快照校正沿用自动落账 + 读回（删除的框架硬门禁是被否决项 B，
    // 对话内两步确认走人格纪律）。翻回 = 改 requires_confirmation() 为 true。
    let store = seeded_store();
    let fake = FakeApi::arc();
    let deps = deps_with(store, fake);
    assert!(!UpsertHoldingTool { deps: deps.clone() }.requires_confirmation());
    assert!(!RemoveHoldingTool { deps }.requires_confirmation());
}

// ============================================================================
// Skill 模板（ADR-0021：系统技能自仓库根 skills/ 播种进 <wd>/.robit/skills，
// 缺则播种永不覆盖，粒度 = 技能子目录；加载单源 = 该目录，用户可自增）
// ============================================================================

/// 独立 temp working_dir（每测试一名避免并行碰撞，进程 id 防跨进程残留），
/// 用完清理。**不改 ZIMU_SKILLS_DIR env**——并行测试共享进程 env，可测性走
/// `seed_system_skills_from` 路径参数。
fn temp_working_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zimu_skills_test_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 写一个技能目录（SKILL.md 全文）
fn write_skill_dir(root: &Path, dir_name: &str, content: &str) {
    let d = root.join(dir_name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("SKILL.md"), content).unwrap();
}

#[tokio::test]
async fn skills_load_with_unique_triggers_and_registered_tools() {
    let wd = temp_working_dir("load");
    let (skills, errors) = load_zimu_skills(&wd);
    assert!(errors.is_empty(), "Skill 加载错误：{errors:?}");
    let names: Vec<&str> = skills.iter().map(|s| s.frontmatter.name.as_str()).collect();
    for expect in ["post-market-review", "pre-market-watch", "generate-advice", "diagnosis-report"] {
        assert!(names.contains(&expect), "缺 Skill {expect}，实有 {names:?}");
    }

    // 播种落盘：四系统技能目录在 <wd>/.robit/skills（ADR-0021 D2/D3）
    let runtime = runtime_skills_dir(&wd);
    for expect in ["post-market-review", "pre-market-watch", "generate-advice", "diagnosis-report"] {
        assert!(
            runtime.join(expect).join("SKILL.md").is_file(),
            "系统技能 {expect} 未播种到磁盘"
        );
    }

    // 触发词唯一且覆盖中英文
    let mut triggers: Vec<&str> = Vec::new();
    for s in &skills {
        triggers.extend(s.frontmatter.triggers.iter().map(|t| t.as_str()));
    }
    for t in ["/review", "/复盘", "/watch", "/盘前", "/advice", "/建议", "/diagnosis", "/诊断"] {
        assert_eq!(triggers.iter().filter(|x| **x == t).count(), 1, "触发词 {t} 应恰好注册一次");
    }

    // tools_required 必须全部已注册（robit 只 warn，这里收紧成断言）
    let store = seeded_store();
    let mut registry = ToolRegistry::new();
    register_domain_tools(&mut registry, AgentDeps::new(store, FakeApi::arc()));
    let registered: Vec<&str> = registry.tool_names();
    for s in &skills {
        for required in &s.frontmatter.tools_required {
            assert!(
                registered.contains(&required.as_str()),
                "Skill {} 依赖未注册工具 {required}",
                s.frontmatter.name
            );
        }
        // 每份模板必须内嵌免责与「数字来自工具返回」硬规则（P4-T6 验收项）
        assert!(s.content.contains("不构成投资建议"), "{} 缺免责声明", s.frontmatter.name);
        assert!(s.content.contains("工具返回"), "{} 缺数字来源硬规则", s.frontmatter.name);
    }
    let _ = std::fs::remove_dir_all(&wd);
}

/// NAS 现状场景（ADR-0021 D3 粒度钉）：skills 根目录已存在且含用户自增技能，
/// 系统技能仍逐个补缺播种，用户技能共加载、用户目录逐字节未动。
#[tokio::test]
async fn user_added_skill_loaded_and_system_skills_seeded_into_existing_root() {
    let wd = temp_working_dir("user_ext");
    let runtime = runtime_skills_dir(&wd);
    let user_md = "---\nname: my-skill\ndescription: 用户自增技能\ntriggers:\n  - /myskill\n---\n\n用户技能正文";
    write_skill_dir(&runtime, "my-skill", user_md);

    let (skills, errors) = load_zimu_skills(&wd);
    assert!(errors.is_empty(), "Skill 加载错误：{errors:?}");
    let names: Vec<&str> = skills.iter().map(|s| s.frontmatter.name.as_str()).collect();
    assert_eq!(skills.len(), 5, "四系统技能逐个补缺 + 用户技能，实有 {names:?}");
    for expect in
        ["post-market-review", "pre-market-watch", "generate-advice", "diagnosis-report", "my-skill"]
    {
        assert!(names.contains(&expect), "缺 Skill {expect}，实有 {names:?}");
    }
    assert_eq!(
        std::fs::read_to_string(runtime.join("my-skill/SKILL.md")).unwrap(),
        user_md,
        "用户自增目录必须逐字节未动"
    );
    let _ = std::fs::remove_dir_all(&wd);
}

/// 缺则播种永不覆盖（ADR-0021 D3）：用户改过的系统技能目录保留原样，
/// 加载的是用户版本；其余缺失系统技能照常播种。
#[tokio::test]
async fn seed_never_overwrites_existing_system_skill() {
    let wd = temp_working_dir("no_overwrite");
    let runtime = runtime_skills_dir(&wd);
    let edited = "---\nname: post-market-review\ndescription: 用户改过的复盘\ntriggers:\n  - /review\n  - /复盘\n---\n\n用户改过的正文";
    write_skill_dir(&runtime, "post-market-review", edited);

    let (skills, errors) = load_zimu_skills(&wd);
    assert!(errors.is_empty(), "Skill 加载错误：{errors:?}");
    let review = skills
        .iter()
        .find(|s| s.frontmatter.name == "post-market-review")
        .expect("改过的系统技能仍应加载");
    assert_eq!(review.frontmatter.description, "用户改过的复盘");
    assert!(review.content.contains("用户改过的正文"), "加载的必须是用户改过的版本");
    assert_eq!(
        std::fs::read_to_string(runtime.join("post-market-review/SKILL.md")).unwrap(),
        edited,
        "已有系统技能目录永不覆盖"
    );
    assert!(runtime.join("pre-market-watch/SKILL.md").is_file(), "缺失系统技能照常播种");
    assert!(runtime.join("generate-advice/SKILL.md").is_file(), "缺失系统技能照常播种");
    let _ = std::fs::remove_dir_all(&wd);
}

/// 二次加载幂等：技能集不变、磁盘内容不变、无临时播种目录残留。
#[tokio::test]
async fn seed_idempotent_second_load() {
    let wd = temp_working_dir("idempotent");
    let (first, e1) = load_zimu_skills(&wd);
    assert!(e1.is_empty(), "Skill 加载错误：{e1:?}");
    let runtime = runtime_skills_dir(&wd);
    let snapshot = std::fs::read_to_string(runtime.join("post-market-review/SKILL.md")).unwrap();

    let (second, e2) = load_zimu_skills(&wd);
    assert!(e2.is_empty(), "Skill 加载错误：{e2:?}");
    assert_eq!(first.len(), second.len());
    assert_eq!(
        std::fs::read_to_string(runtime.join("post-market-review/SKILL.md")).unwrap(),
        snapshot
    );
    let leftovers: Vec<String> = std::fs::read_dir(&runtime)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "临时播种目录残留：{leftovers:?}");
    let _ = std::fs::remove_dir_all(&wd);
}

/// 播种源缺失：不 panic、不创建任何文件（加载如实降级缺席）。
#[test]
fn missing_seed_source_degrades_without_writing() {
    let wd = temp_working_dir("missing_src");
    let runtime = runtime_skills_dir(&wd);
    seed_system_skills_from(&wd.join("no-such-source"), &runtime);
    assert!(!runtime.exists(), "播种源缺失时不应创建任何文件");
    let _ = std::fs::remove_dir_all(&wd);
}

/// 路径参数化播种：整目录复制（含附属文件）、同名目录跳过、用户目录不碰。
#[test]
fn seed_from_synthetic_source_copies_aux_files_and_skips_existing() {
    let wd = temp_working_dir("synthetic");
    let source = wd.join("source");
    let runtime = wd.join("runtime");
    let a_md = "---\nname: skill-a\ndescription: a\n---\n\nA";
    write_skill_dir(&source, "skill-a", a_md);
    std::fs::write(source.join("skill-a/notes.md"), "附属文件").unwrap();
    write_skill_dir(&source, "skill-b", "---\nname: skill-b\ndescription: b\n---\n\nB");
    write_skill_dir(&runtime, "skill-b", "---\nname: skill-b\ndescription: 已有\n---\n\n已有正文");
    write_skill_dir(&runtime, "user-own", "---\nname: user-own\ndescription: 用户\n---\n\n用户目录");

    seed_system_skills_from(&source, &runtime);
    assert_eq!(std::fs::read_to_string(runtime.join("skill-a/SKILL.md")).unwrap(), a_md);
    assert_eq!(
        std::fs::read_to_string(runtime.join("skill-a/notes.md")).unwrap(),
        "附属文件",
        "整目录复制须含附属文件"
    );
    assert!(
        std::fs::read_to_string(runtime.join("skill-b/SKILL.md")).unwrap().contains("已有正文"),
        "同名目录跳过不覆盖"
    );
    assert!(
        std::fs::read_to_string(runtime.join("user-own/SKILL.md")).unwrap().contains("用户目录"),
        "用户自增目录永不碰"
    );
    let _ = std::fs::remove_dir_all(&wd);
}

// ============================================================================
// 注册面组成（ADR-0014：robit 标准面 + 领域 16 件，ADR-0024 纪律出链、ADR-0025 自选三件）
// ============================================================================

/// 空配置装置：无 provider/image/vision → 条件件（generate_image/read_image）
/// 与记忆四件（file 模式）全缺席，标准面含默认开启的子智能体四件。
fn empty_config() -> RobitConfig {
    RobitConfig {
        default_model: None,
        providers: HashMap::new(),
        app: None,
        channels: None,
        default_image_model: None,
        image_providers: HashMap::new(),
        default_vision_model: None,
    }
}

#[test]
fn standard_surface_plus_domain_composition_per_adr_0014() {
    let config = empty_config();
    let skills = Arc::new(SkillRegistry::new(vec![], &[]));
    let mut registry = create_tools_from_config_with(&config, skills, None);

    // 条件件缺席（无 image provider / 无 vision 配置）；记忆四件 file 模式不注册
    assert!(!registry.contains("generate_image"), "无 key 不应注册 generate_image");
    assert!(!registry.contains("read_image"), "无 vision 配置不应注册 read_image");
    for m in ["memorize", "recall", "forget", "list_memories"] {
        assert!(!registry.contains(m), "file 模式不应注册记忆工具 {m}");
    }

    register_domain_tools(&mut registry, AgentDeps::new(seeded_store(), FakeApi::arc()));
    // send_file（ADR-0017 D9）：assemble 在领域件后注册，IM 发文件/图片；
    // 平台扩展自守卫（Web/CLI 调用如实报错），共享注册不按通道重建
    registry.register(robit_chatbot::tool::SendFileTool);
    let names = registry.tool_names();
    for t in [
        "read", "write", "edit", "ls", "find", "grep", "bash", "load_skill", "search_history",
        "query_task", "subagent", "subagent_status", "subagent_wait", "subagent_kill",
    ] {
        assert!(names.contains(&t), "标准面缺 {t}，实有 {names:?}");
    }
    for t in zimu_agent::tools::DOMAIN_TOOL_NAMES {
        assert!(names.contains(&t), "领域面缺 {t}，实有 {names:?}");
    }
    assert!(names.contains(&"send_file"), "IM 发文件工具缺位，实有 {names:?}");
    assert_eq!(names.len(), 31, "空配置下应恰 14 标准 + 16 领域 + send_file，实有 {names:?}");
}

fn fake_model_config(base_url: &str) -> RobitConfig {
    serde_json::from_value(json!({
        "default_model": "fake/model",
        "providers": {"fake": {"name":"fake", "api_key":"test-only",
            "base_url":base_url, "models":[{"id":"model", "name":"model", "supports_tools":true}]}}
    })).unwrap()
}

#[tokio::test]
async fn subagent_switch_controls_registry_and_session_context() {
    use zimu_agent::assembly::AgentCore;
    let dir = temp_working_dir("subagent");
    for flag in [None, Some(false), Some(true)] {
        let mut config = fake_model_config("http://127.0.0.1:1/v1");
        if let Some(enabled) = flag {
            config.app = Some(robit_ai::AppConfig {
                subagent: Some(robit_ai::config::SubAgentConfig {
                    enabled: Some(enabled), max_parallel: Some(2), timeout_secs: Some(30),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        let core = AgentCore::assemble(dir.clone(), config, seeded_store(), FakeApi::arc()).unwrap();
        let enabled = flag.unwrap_or(true);
        for name in ["subagent", "subagent_status", "subagent_wait", "subagent_kill"] {
            assert_eq!(core.tools.contains(name), enabled, "{name}: {flag:?}");
        }
        let memory = core.memory().unwrap();
        let session = || core.subagent_context(Arc::new(DummyFrontend), &memory);
        let sub = session();
        assert_eq!(sub.is_some(), enabled);
        if let Some(sc) = sub {
            assert!(!Arc::ptr_eq(&sc.group, &session().unwrap().group));
            assert_eq!(sc.group.capacity(), if flag.is_some() { 2 } else { 4 });
            assert_eq!(sc.timeout.unwrap().as_secs(), if flag.is_some() { 30 } else { 900 });
            assert!(!sc.dump_transcripts);
            assert!(core.tools.get("subagent").unwrap().supports_async());
            let mut ctx = test_ctx();
            ctx.subagent = Some(sc);
            let result = core.tools.execute("subagent_status", serde_json::json!({}), &ctx).await;
            assert!(!result.is_error, "{}", result.content);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn delegated_run_only_exposes_read_only_tools_and_returns_report() {
    use axum::{routing::post, Json, Router};
    use std::time::Duration;
    use zimu_agent::assembly::AgentCore;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = fake_model_config(&format!("http://{}/v1", listener.local_addr().unwrap()));
    let (tx, mut requests) = tokio::sync::mpsc::channel(1);
    let app = Router::new().route("/v1/chat/completions", post(move |Json(body): Json<Value>| async move {
        tx.send(body).await.unwrap();
        let chunk = json!({"id":"c1", "object":"chat.completion.chunk", "created":1,
            "model":"model", "choices":[{"index":0, "delta":{"content":"report-ok"}, "finish_reason":"stop"}]});
        ([("content-type", "text/event-stream")], format!("data: {chunk}\n\ndata: [DONE]\n\n"))
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = temp_working_dir("delegation");
    let core = AgentCore::assemble(dir.clone(), config, seeded_store(), FakeApi::arc()).unwrap();
    let (done_tx, mut done) = tokio::sync::mpsc::channel(1);
    let mut ctx = test_ctx();
    ctx.async_runner = AsyncTaskRunner::new(done_tx);
    ctx.subagent = core.subagent_context(ctx.frontend.clone(), &core.memory().unwrap());
    let pending = core.tools.execute("subagent", json!({"task":"inspect holdings"}), &ctx).await;
    assert!(!pending.is_error, "{}", pending.content);
    let report = tokio::time::timeout(Duration::from_secs(10), done.recv()).await.unwrap().unwrap();
    server.abort();
    assert_eq!(report.tool_call_id, ctx.tool_call_id);
    assert!(report.result.content.contains("report-ok"), "{}", report.result.content);
    let request = requests.try_recv().unwrap();
    let mut names: Vec<_> = request["tools"].as_array().unwrap().iter()
        .map(|t| t["function"]["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, ["calc_diagnosis", "get_holdings", "get_quote", "get_trades",
        "get_watchlist", "market_status", "simulate_trade"]);
    // 裁剪只作用于子：主智能体的写工具仍在册（否则「让子去改」变成「谁都不能改」）
    assert!(core.tools.contains("record_trade") && core.tools.contains("bash"));
    // ADR-0025 D5 同口径覆盖装饰件追加的那句只读说明——它是模型可见面，
    // 且由 CHILD_TOOLS 拼出来，将来往名单里加东西时这条会跟着扫。
    assert_no_service_leak(core.tools.get("subagent").unwrap().description(), "subagent description");
    std::fs::remove_dir_all(dir).unwrap();
}

/// ADR-0022：`[app.schedule] enabled=true` 注册计划任务四件，且不受 standard_tools
/// 白名单排除（系统工具语义，镜像 robit bootstrap 测试）；enabled=false 缺席
/// （enabled=None 缺席由上方 app:None 的计数测试承接）。
#[test]
fn schedule_tools_register_when_enabled_per_adr_0022() {
    use robit_ai::{config::ScheduleConfig, AppConfig};
    let config = RobitConfig {
        app: Some(AppConfig {
            schedule: Some(ScheduleConfig {
                enabled: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..empty_config()
    };
    let skills = Arc::new(SkillRegistry::new(vec![], &[]));
    // 白名单只留 read，schedule 四件仍在册（系统工具不受白名单门控）
    let whitelist = vec!["read".to_string()];
    let registry = create_tools_from_config_with(&config, skills, Some(&whitelist));
    let names = registry.tool_names();
    for t in ["schedule_create", "schedule_edit", "schedule_list", "schedule_view"] {
        assert!(names.contains(&t), "schedule 启用应注册 {t}，实有 {names:?}");
    }
    assert!(!names.contains(&"bash"), "白名单语义：bash 应被排除");

    // enabled=false → 四件缺席（行为回 0.6.0）
    let off = RobitConfig {
        app: Some(AppConfig {
            schedule: Some(ScheduleConfig {
                enabled: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..empty_config()
    };
    let registry =
        create_tools_from_config_with(&off, Arc::new(SkillRegistry::new(vec![], &[])), None);
    for t in ["schedule_create", "schedule_edit", "schedule_list", "schedule_view"] {
        assert!(!registry.contains(t), "schedule 停用 {t} 应缺席");
    }
}

// ============================================================================
// calc_diagnosis —— 诊断报告取数（P7-T10：净值 KPI 四窗 + 基准对齐降级三形态）
// ============================================================================

/// 固定快照日序列（升序，与 store.equity_snapshots 返回形态一致）
const SNAP_DATES: [&str; 5] =
    ["2026-11-16", "2026-11-17", "2026-11-18", "2026-11-19", "2026-11-20"];

fn seed_snapshots(store: &SharedStore, assets: &[f64; 5]) {
    let s = zimu_agent::lock(store);
    for (d, a) in SNAP_DATES.iter().zip(assets) {
        s.upsert_equity_snapshot(&EquitySnapshotRow {
            date: d.to_string(),
            ts: format!("{d} 15:05"),
            total_assets: *a,
            total_mv: a * 0.85,
            cash: a * 0.15,
            day_pnl: 0.0,
            day_pnl_pct: 0.0,
            total_pnl: 0.0,
            total_pnl_pct: 0.0,
            exposure: 85.0,
            hhi: 0.3,
            top3_sector: 60.0,
        })
        .unwrap();
    }
}

/// sh000300 基准日线（dates 与快照日一一对应；调用方可换 dates/closes 造降级形态）
fn bench_kline(dates: &[&str], closes: &[f64]) -> KlinePayload {
    let bars: Vec<KlineBar> = dates
        .iter()
        .zip(closes)
        .map(|(d, c)| KlineBar {
            date: d.to_string(),
            open: Some(*c),
            high: Some(*c),
            low: Some(*c),
            close: Some(*c),
            volume: Some(1e8),
            amount: None,
        })
        .collect();
    KlinePayload {
        symbol: "sh000300".into(),
        kind: "index".into(),
        kind_routed: "inferred".into(),
        adjusted: "none".into(),
        start: dates.first().map(|s| s.to_string()).unwrap_or_default(),
        end: dates.last().map(|s| s.to_string()).unwrap_or_default(),
        count: bars.len(),
        source: Some("fake_index".into()),
        degraded: false,
        attempts: vec![],
        kline: bars,
    }
}

#[tokio::test]
async fn calc_diagnosis_windows_match_domain_perf() {
    let store = seeded_store();
    let nav = [100000.0, 101000.0, 100500.0, 102000.0, 103000.0];
    seed_snapshots(&store, &nav);
    let fake = FakeApi::arc();
    // 基准收盘 [4000,4040,4020,4060,4100] → 归一到 nav0=100000：
    // [100000, 101000, 100500, 101500, 102500]
    fake.set_kline(bench_kline(&SNAP_DATES, &[4000.0, 4040.0, 4020.0, 4060.0, 4100.0]));
    let tool = CalcDiagnosisTool { deps: deps_with(store, fake) };

    let out = exec(&tool, json!({})).await;

    assert_eq!(out["samples"]["count"], 5);
    assert_eq!(out["samples"]["start"], "2026-11-16");
    assert_eq!(out["samples"]["end"], "2026-11-20");
    assert_eq!(out["latest_snapshot"]["total_assets"].as_f64().unwrap(), 103000.0);
    assert_eq!(out["bench"]["available"], true);
    assert_eq!(out["bench"]["symbol"], "sh000300");
    assert_eq!(out["kpi_window"], "90");
    assert!(out["recent_advice"].as_array().unwrap().is_empty());

    // 四窗口（样本 5 < 20 → 各窗尾部截断后同为全量，与诊断屏 slice(-n) 语义一致）
    let windows = out["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 4);
    assert_eq!(
        windows.iter().map(|w| w["key"].as_str().unwrap()).collect::<Vec<_>>(),
        ["all", "20", "45", "90"]
    );

    // 数字与 domain 直算按容差一致——期望值走同一条 domain 函数链
    // （align_bench → perf，同位输入），不手写十进制常数：归一除法带 1-ulp
    // 噪声，会翻转 win_rate 的逐日胜负判定（03 附录 1-ulp 房规同款教训）。
    let aligned = zimu_domain::bench::align_bench(&zimu_domain::bench::AlignBenchInput {
        dates: SNAP_DATES.iter().map(|s| s.to_string()).collect(),
        bars: [4000.0, 4040.0, 4020.0, 4060.0, 4100.0]
            .iter()
            .enumerate()
            .map(|(i, c)| zimu_domain::bench::BenchBar {
                date: SNAP_DATES[i].to_string(),
                close: Some(*c),
            })
            .collect(),
        nav0: nav[0],
    })
    .expect("fixture 数据必须可对齐");
    let expect = zimu_domain::perf::perf(&zimu_domain::perf::PerfInput {
        nav: nav.to_vec(),
        bench: aligned,
    });
    let m = &windows[0]["metrics"];
    assert_eq!(windows[0]["has_bench"], true);
    assert_eq!(windows[0]["samples"], 5);
    for (key, ev) in [
        ("cum", expect.cum),
        ("bench_cum", expect.bench_cum),
        ("ann_vol", expect.ann_vol),
        ("mdd", expect.mdd),
        ("bench_mdd", expect.bench_mdd),
        ("sharpe", expect.sharpe),
        ("win_rate", expect.win_rate),
        ("bench_vol", expect.bench_vol),
        ("beta", expect.beta),
        ("corr", expect.corr),
    ] {
        let av = m[key].as_f64().unwrap();
        assert!((av - ev).abs() < 1e-9, "{key}: 工具 {av} vs domain {ev}");
    }
}

#[tokio::test]
async fn calc_diagnosis_bench_degrades_not_refuses() {
    let nav = [100000.0, 101000.0, 100500.0, 102000.0, 103000.0];

    // 形态一：sidecar 整机挂 → available=false + reason，指标照出（bench_* 全 0）
    let store = seeded_store();
    seed_snapshots(&store, &nav);
    let fake = FakeApi::arc();
    fake.set_down(true);
    let out = exec(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;
    assert_eq!(out["bench"]["available"], false);
    assert!(out["bench"]["reason"].as_str().unwrap().contains("行情服务不可达"), "{out}");
    let m = &out["windows"][0]["metrics"];
    assert_eq!(m["bench_cum"].as_f64().unwrap(), 0.0);
    assert_eq!(m["beta"].as_f64().unwrap(), 0.0);
    assert!(m["cum"].as_f64().unwrap() != 0.0, "组合侧指标照常产出");
    assert_eq!(out["windows"][0]["has_bench"], false);

    // 形态二：kline 空窗口（count=0 非错）→ available=false
    let store = seeded_store();
    seed_snapshots(&store, &nav);
    let fake = FakeApi::arc();
    fake.set_kline(bench_kline(&[], &[]));
    let out = exec(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;
    assert_eq!(out["bench"]["available"], false);
    assert!(out["bench"]["reason"].as_str().unwrap().contains("窗口为空"), "{out}");

    // 形态三：首快照日早于日线窗口 → 对齐失败（03 §7 carry-forward null 语义）
    let store = seeded_store();
    seed_snapshots(&store, &nav);
    let fake = FakeApi::arc();
    fake.set_kline(bench_kline(&["2026-12-01", "2026-12-02"], &[4000.0, 4010.0]));
    let out = exec(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;
    assert_eq!(out["bench"]["available"], false);
    assert!(out["bench"]["reason"].as_str().unwrap().contains("对齐失败"), "{out}");
}

#[tokio::test]
async fn calc_diagnosis_insufficient_samples_refuses_honestly() {
    // 空库 → 诚实报错（不以 0 冒充安全）
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_kline(bench_kline(&SNAP_DATES, &[4000.0, 4040.0, 4020.0, 4060.0, 4100.0]));
    let err = exec_err(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;
    assert!(err.contains("还没有净值快照"), "{err}");

    // 仅 1 条快照 → 拒绝出数
    let store = seeded_store();
    {
        let s = zimu_agent::lock(&store);
        s.upsert_equity_snapshot(&EquitySnapshotRow {
            date: "2026-11-20".into(),
            ts: "2026-11-20 15:05".into(),
            total_assets: 100000.0,
            total_mv: 85000.0,
            cash: 15000.0,
            day_pnl: 0.0,
            day_pnl_pct: 0.0,
            total_pnl: 0.0,
            total_pnl_pct: 0.0,
            exposure: 85.0,
            hhi: 0.3,
            top3_sector: 60.0,
        })
        .unwrap();
    }
    let fake = FakeApi::arc();
    fake.set_kline(bench_kline(&SNAP_DATES, &[4000.0, 4040.0, 4020.0, 4060.0, 4100.0]));
    let err = exec_err(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;
    assert!(err.contains("只有 1 条") && err.contains("样本不足"), "{err}");
}

#[tokio::test]
async fn calc_diagnosis_recent_advice_new_first_and_trimmed() {
    let store = seeded_store();
    seed_snapshots(&store, &[100000.0, 101000.0, 100500.0, 102000.0, 103000.0]);
    {
        let s = zimu_agent::lock(&store);
        for (code, ts) in [("600519", "2026-11-19 15:10"), ("000001", "2026-11-20 15:10")] {
            s.insert_advice(&NewAdvice {
                code: code.into(),
                action: "持有".into(),
                score: 60.0,
                conf: 0.5,
                target_lo: None,
                target_hi: None,
                stop: Some(9.2),
                position: "当前 10.0% → 维持".into(),
                dims: json!([]),
                discipline_refs: json!([]),
                data_version: "adv-v1|k=none|q=none".into(),
                generated_at: ts.into(),
            })
            .unwrap();
        }
    }
    let fake = FakeApi::arc();
    fake.set_kline(bench_kline(&SNAP_DATES, &[4000.0, 4040.0, 4020.0, 4060.0, 4100.0]));
    let out = exec(&CalcDiagnosisTool { deps: deps_with(store, fake) }, json!({})).await;

    let recent = out["recent_advice"].as_array().unwrap();
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0]["code"], "000001", "新在前（list_advice 排序透传）");
    assert_eq!(recent[1]["code"], "600519");
    // 摘要裁剪：不含 dims/discipline_refs/risks 大件
    assert!(recent[0].get("dims").is_none() && recent[0].get("risks").is_none());
    assert_eq!(recent[0]["stop"].as_f64().unwrap(), 9.2);
}

// ============================================================================
// 自选观察清单（ADR-0025）：get/add/remove 三件 + 模型面服务信息卫生
// ============================================================================

/// 实时行情载荷（自选批量用例：`(symbol, code, mkt, kind, name)` 元组列表；
/// 价格与断言无关，name/kind 才是补齐来源）
fn quote_rows(rows: &[(&str, &str, &str, &str, &str)]) -> QuotePayload {
    QuotePayload {
        as_of: "2026-11-30T14:30:00+08:00".into(),
        count: rows.len(),
        degraded: false,
        attempts: vec![],
        quotes: rows
            .iter()
            .map(|(symbol, code, mkt, kind, name)| QuoteRow {
                symbol: (*symbol).into(),
                code: (*code).into(),
                mkt: (*mkt).into(),
                kind: (*kind).into(),
                name: Some((*name).into()),
                price: Some(30.0),
                prev: Some(29.5),
                open: None,
                high: None,
                low: None,
                volume: Some(1000.0),
                amount: None,
                chg_pct: Some(1.7),
                date: Some("2026-11-30".into()),
                time: Some("14:30:00".into()),
                status: QuoteStatus::Ok,
                source: Some("fake_hq".into()),
            })
            .collect(),
    }
}

fn new_watch(
    code: &str,
    name: &str,
    mkt: &str,
    kind: zimu_domain::Kind,
    limit_pct: Option<i64>,
    sector: &str,
    note: &str,
) -> NewWatchlist {
    NewWatchlist {
        code: code.into(),
        name: name.into(),
        mkt: mkt.into(),
        kind,
        limit_pct,
        sector: sector.into(),
        note: note.into(),
    }
}

/// 模型可见面禁词扫描（ADR-0025 D5：单源清单见 `tools::MODEL_SURFACE_BANNED`）
fn assert_no_service_leak(text: &str, what: &str) {
    for word in zimu_agent::tools::MODEL_SURFACE_BANNED {
        assert!(
            !text.contains(word),
            "{what} 泄漏服务信息「{word}」（ADR-0025 D5）：{text}"
        );
    }
}

#[tokio::test]
async fn get_watchlist_empty_reports_honestly_and_points_to_tools() {
    let tool = GetWatchlistTool { deps: deps_with(seeded_store(), FakeApi::arc()) };
    let out = exec(&tool, json!({})).await;
    assert_eq!(out["count"], 0);
    assert!(out["watchlist"].as_array().unwrap().is_empty());
    let note = out["note"].as_str().unwrap();
    assert!(note.contains("空的"), "{note}");
    assert_no_service_leak(note, "get_watchlist 空态 note");
}

#[tokio::test]
async fn get_watchlist_rows_follow_added_order_and_flag_held() {
    let store = seeded_store();
    {
        let s = zimu_agent::lock(&store);
        // 600519 已在 seeded_store 持仓里 → 自选重叠行应标 held=true
        s.add_watchlist(&new_watch("002415", "海康威视", "SZ", zimu_domain::Kind::Stock, None, "电子", "AI 视觉"), "2026-10-29 10:00").unwrap();
        s.add_watchlist(&new_watch("601899", "紫金矿业", "SH", zimu_domain::Kind::Stock, None, "", ""), "2026-10-30 09:00").unwrap();
        s.add_watchlist(&new_watch("600519", "贵州茅台", "SH", zimu_domain::Kind::Stock, Some(10), "白酒", "重叠行"), "2026-10-31 09:00").unwrap();
    }
    let out = exec(&GetWatchlistTool { deps: deps_with(store, FakeApi::arc()) }, json!({})).await;
    assert_eq!(out["count"], 3);
    let rows = out["watchlist"].as_array().unwrap();
    // 行序 = added_at, code（store ORDER BY 透传，与界面同一把尺）
    assert_eq!(rows[0]["code"], "002415");
    assert_eq!(rows[1]["code"], "601899");
    assert_eq!(rows[2]["code"], "600519");
    assert_eq!(rows[0]["held"], false, "纯观察标的");
    assert_eq!(rows[2]["held"], true, "重叠代码标 held，并解释判定按持仓形态走");
    assert!(rows[2]["note"].as_str().unwrap().contains("重叠行"));
    assert_no_service_leak(&out.to_string(), "get_watchlist 返回");
}

/// 批量返回统一是 `results[]`（单条也给一条），逐条回执形状
fn first_result(out: &Value) -> &Value {
    assert_eq!(out["count"], 1, "单条调用的 results 应恰一条：{out}");
    &out["results"][0]
}

#[tokio::test]
async fn add_watchlist_prefix_form_derives_market_and_creates_row() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sz002415", "002415", "SZ", "stock", "海康威视")]));
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({ "code": "sz002415", "kind": "stock", "note": "AI 视觉商业化" })).await;
    let r = first_result(&out);
    assert_eq!(r["ok"], true);
    assert_eq!(r["created"], true);
    assert_eq!(r["code"], "002415", "前缀只作市场来源，入库仍是裸代码");
    assert_eq!(r["watchlist"]["mkt"], "SZ");
    assert_eq!(r["watchlist"]["name"], "海康威视", "名称由行情补齐");
    assert_eq!(r["watchlist"]["sector"], "", "未给字段不被凭空填值");
    assert_eq!(r["sources"]["name"], "quote");
    let note = out["note"].as_str().unwrap();
    assert!(note.contains("预警范围"), "{note}");
    assert_no_service_leak(note, "add_watchlist 成功 note");

    let rows = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].added_at.len(), 16, "added_at = 上海 'YYYY-MM-DD HH:MM'");
}

/// **ADR-0025 D3 的钉子**：重复添加只给要改的字段，未提供的必须原样保留
/// （`limit_pct` 被顺手清零 = 该标的涨跌停判定无声降级）
#[tokio::test]
async fn add_watchlist_merges_untouched_fields_and_keeps_added_at() {
    let store = seeded_store();
    let first = {
        let s = zimu_agent::lock(&store);
        s.add_watchlist(&new_watch("002415", "海康威视", "SZ", zimu_domain::Kind::Stock, Some(10), "电子", "旧备注"), "2026-10-29 10:00").unwrap()
    };
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sz002415", "002415", "SZ", "stock", "不该被用到的名字")]));
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), fake.clone()) };

    let out = exec(&tool, json!({ "code": "002415", "note": "改备注一件事" })).await;
    let r = first_result(&out);
    assert_eq!(r["created"], false);
    let row = &r["watchlist"];
    assert_eq!(row["note"], "改备注一件事", "显式给出的字段生效");
    assert_eq!(row["name"], "海康威视", "未给 → 保留现值（不用行情名顶掉）");
    assert_eq!(row["limit_pct"], 10, "未给 → 涨跌停比例原样保留（D3 核心断言）");
    assert_eq!(row["sector"], "电子", "未给 → 行业原样保留");
    assert_eq!(row["added_at"], first.added_at, "upsert 不刷新加入时间");
    let merged = r["merged"].as_array().unwrap();
    for kept in ["name", "kind", "limit_pct", "sector"] {
        assert!(merged.iter().any(|v| v == kept), "merged 应报告保留的字段 {kept}：{merged:?}");
    }
    assert!(r["sources"].as_object().unwrap().is_empty(), "现值齐备时不打行情补齐");
    assert_eq!(fake.quote_calls.load(Ordering::SeqCst), 0, "字段齐备不该打行情");
    assert!(out["note"].as_str().unwrap().contains("整行"), "{:?}", out["note"]);

    // 库里的行同样没被清零
    let stored = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(stored[0].limit_pct, Some(10));
    assert_eq!(stored[0].sector, "电子");
}

#[tokio::test]
async fn add_watchlist_fills_name_and_kind_from_quote_with_source_label() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sz300750", "300750", "SZ", "stock", "宁德时代")]));
    let tool = AddWatchlistTool { deps: deps_with(store, fake) };

    let out = exec(&tool, json!({ "code": "sz300750" })).await;
    let r = first_result(&out);
    assert_eq!(r["watchlist"]["name"], "宁德时代");
    assert_eq!(r["watchlist"]["kind"], "stock");
    assert_eq!(r["sources"]["name"], "quote");
    assert_eq!(r["sources"]["kind"], "quote");
    // 逐条 note 讲来源与未配置比例的降级，全局 note 讲预警范围
    assert!(r["note"].as_str().unwrap().contains("行情数据补齐"), "{r}");
    assert!(r["note"].as_str().unwrap().contains("板块推断"), "{r}");
    assert!(out["note"].as_str().unwrap().contains("预警范围"), "{:?}", out["note"]);
}

/// **批量核心断言**：多条缺名称/类型 → **合并成一次**行情请求（不是逐条打 sidecar）
#[tokio::test]
async fn add_watchlist_batch_supplements_all_items_with_single_quote_call() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[
        ("sz002415", "002415", "SZ", "stock", "海康威视"),
        ("sz300750", "300750", "SZ", "stock", "宁德时代"),
        ("sh601899", "601899", "SH", "stock", "紫金矿业"),
    ]));
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), fake.clone()) };

    let out = exec(
        &tool,
        json!({ "items": [
            { "code": "sz002415", "note": "AI 视觉" },
            { "code": "sz300750", "sector": "电池" },
            { "code": "sh601899", "limit_pct": 10 }
        ] }),
    )
    .await;
    assert_eq!(out["added"], 3);
    assert_eq!(out["failed"], 0);
    assert_eq!(fake.quote_calls.load(Ordering::SeqCst), 1, "批量补齐只打一次合并请求");
    let results = out["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["watchlist"]["name"], "海康威视");
    assert_eq!(results[1]["watchlist"]["name"], "宁德时代");
    assert_eq!(results[2]["watchlist"]["name"], "紫金矿业");
    assert_eq!(results[2]["watchlist"]["limit_pct"], 10, "逐条字段互不串台");
    assert_eq!(results[1]["watchlist"]["sector"], "电池");
    assert!(results.iter().all(|r| r["ok"] == json!(true)));
    assert!(out["note"].as_str().unwrap().contains("逐行"), "{:?}", out["note"]);
    assert_eq!(zimu_agent::lock(&store).watchlist().unwrap().len(), 3);
}

/// 批量不连坐：坏代码 / 缺市场 / 非法市场码各自标错，好条目（含北交所）照写
#[tokio::test]
async fn add_watchlist_batch_isolates_failures() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sz002415", "002415", "SZ", "stock", "海康威视")]));
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), fake) };

    let out = exec(
        &tool,
        json!({ "items": [
            { "code": "12345", "name": "五位代码", "kind": "stock" },
            { "code": "600000", "name": "浦发银行", "kind": "stock" },
            { "code": "000001", "name": "平安银行", "kind": "stock", "mkt": "HK" },
            { "code": "bj920953", "name": "国子软件", "kind": "stock", "limit_pct": 30 },
            { "code": "sz002415", "name": "海康威视", "kind": "stock", "note": "好条目" }
        ] }),
    )
    .await;
    let results = out["results"].as_array().unwrap();
    assert!(results[0]["error"].as_str().unwrap().contains("6 位数字"), "{:?}", results[0]);
    assert!(results[1]["error"].as_str().unwrap().contains("市场"), "B7 不猜市场：{:?}", results[1]);
    assert!(results[2]["error"].as_str().unwrap().contains("市场码非法"), "{:?}", results[2]);
    assert_eq!(results[3]["ok"], true, "北交所自 ADR-0027 起可入自选：{:?}", results[3]);
    assert_eq!(results[3]["watchlist"]["mkt"], "BJ");
    assert_eq!(results[3]["watchlist"]["limit_pct"], 30);
    assert_eq!(results[4]["ok"], true);
    assert_eq!(out["added"], 2);
    assert_eq!(out["failed"], 3);
    assert!(out["note"].as_str().unwrap().contains("不连坐"), "{:?}", out["note"]);

    let rows = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(rows.len(), 2, "只有好条目落库");
    assert!(rows.iter().any(|r| r.code == "920953" && r.mkt == "BJ"));
    assert!(rows.iter().any(|r| r.code == "002415"));
}

#[tokio::test]
async fn add_watchlist_quote_down_fails_dependent_items_only() {
    // 行情不可达：需要补齐名称/类型的条目如实报行情降级；字段齐备的条目照写
    let store = seeded_store();
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let out = exec(
        &tool,
        json!({ "items": [
            { "code": "sz002415" },
            { "code": "sh601899", "name": "紫金矿业", "kind": "stock" }
        ] }),
    )
    .await;
    let results = out["results"].as_array().unwrap();
    assert_eq!(results[0]["ok"], false);
    assert!(results[0]["error"].as_str().unwrap().contains("行情"), "{:?}", results[0]);
    assert_eq!(results[1]["ok"], true);
    assert_no_service_leak(&out.to_string(), "行情降级批量返回");

    let rows = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(rows.len(), 1, "拒绝路径不得留下半成品行");
    assert_eq!(rows[0].code, "601899");
}

/// 同标的在一批里出现两次 → 折叠成一条（后给字段覆盖先给），**不得**把先写进去的
/// `limit_pct`/`sector` 按「新建」清空（折叠前的形状是第二条自相残杀）
#[tokio::test]
async fn add_watchlist_batch_folds_duplicate_code() {
    let store = seeded_store();
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) };

    let out = exec(
        &tool,
        json!({ "items": [
            { "code": "sz002415", "name": "海康威视", "kind": "stock", "limit_pct": 10, "sector": "电子" },
            { "code": "002415", "note": "折叠进来的备注" }
        ] }),
    )
    .await;
    assert_eq!(out["count"], 1, "同码折叠为一条：{out}");
    assert_eq!(out["results"][0]["ok"], true);
    let row = &out["results"][0]["watchlist"];
    assert_eq!(row["mkt"], "SZ", "首条给的市场不被第二条的裸代码冲掉");
    assert_eq!(row["limit_pct"], 10);
    assert_eq!(row["sector"], "电子");
    assert_eq!(row["name"], "海康威视");
    assert_eq!(row["note"], "折叠进来的备注", "后给的显式字段生效");
    let rows = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(rows.len(), 1);
}

#[tokio::test]
async fn remove_watchlist_dedupes_repeated_code() {
    let store = seeded_store();
    {
        let s = zimu_agent::lock(&store);
        s.add_watchlist(&new_watch("601899", "紫金矿业", "SH", zimu_domain::Kind::Stock, None, "", ""), "2026-10-30 09:00").unwrap();
    }
    let tool = RemoveWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let out = exec(&tool, json!({ "codes": ["601899", "sz601899", "601899"] })).await;
    assert_eq!(out["count"], 1, "同码重复给不产生第二条假失败：{out}");
    assert_eq!(out["removed"], 1);
    assert_eq!(out["failed"], 0);
}

#[tokio::test]
async fn add_watchlist_rejects_over_cap_and_mixed_forms() {
    let tool = AddWatchlistTool { deps: deps_with(seeded_store(), FakeApi::arc()) };

    let big: Vec<Value> = (0..21).map(|i| json!({ "code": format!("6000{i:02}") })).collect();
    let over = exec_err(&tool, json!({ "items": big })).await;
    assert!(over.contains("20") && over.contains("分批"), "{over}");

    let mixed = exec_err(&tool, json!({ "code": "600519", "items": [{ "code": "002415" }] })).await;
    assert!(mixed.contains("二选一"), "{mixed}");

    let empty = exec_err(&tool, json!({})).await;
    assert!(empty.contains("缺少标的"), "{empty}");
}

#[tokio::test]
async fn add_watchlist_bare_code_without_market_is_refused_not_guessed() {
    // B7：市场不按代码首字母猜（深市 ETF 会以 5 开头）
    let tool = AddWatchlistTool { deps: deps_with(seeded_store(), FakeApi::arc()) };
    let out = exec(&tool, json!({ "code": "002415", "name": "海康威视", "kind": "stock" })).await;
    let r = first_result(&out);
    assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("市场"), "{r}");
    assert_no_service_leak(&out.to_string(), "缺市场拒绝话术");
}

#[tokio::test]
async fn add_watchlist_rejects_bad_market_and_code_shape() {
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sz002415", "002415", "SZ", "stock", "海康威视")]));
    let tool = AddWatchlistTool { deps: deps_with(seeded_store(), fake) };

    // 北交所自 ADR-0027 起是合法市场；非法样本改用港股
    let bj = exec(&tool, json!({ "code": "bj920953", "name": "国子软件", "kind": "stock", "limit_pct": 30 })).await;
    assert_eq!(bj["results"][0]["ok"], true, "北交所应可入自选：{bj}");
    assert_eq!(bj["results"][0]["watchlist"]["mkt"], "BJ");

    let short = exec(&tool, json!({ "code": "12345", "mkt": "SH", "name": "坏代码", "kind": "stock" })).await;
    assert!(short["results"][0]["error"].as_str().unwrap().contains("6 位数字"), "{short}");

    let bad_mkt = exec(&tool, json!({ "code": "600519", "mkt": "HK", "name": "坏市场", "kind": "stock" })).await;
    assert!(bad_mkt["results"][0]["error"].as_str().unwrap().contains("SH / SZ / BJ"), "{bad_mkt}");

    // 类型取值不在词汇表内 → 整批参数拒绝（schema 级，不是逐条）
    let bad_kind = exec_err(&tool, json!({ "code": "600519", "mkt": "SH", "name": "坏类型", "kind": "futures" })).await;
    assert!(bad_kind.contains("参数不符"), "{bad_kind}");
}

#[tokio::test]
async fn add_watchlist_on_held_code_is_allowed_with_honest_note() {
    let store = seeded_store();
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("sh600519", "600519", "SH", "stock", "贵州茅台")]));
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({ "code": "sh600519", "name": "贵州茅台", "kind": "stock" })).await;
    let r = first_result(&out);
    assert_eq!(r["ok"], true);
    assert_eq!(r["watchlist"]["held"], true);
    assert!(
        r["note"].as_str().unwrap().contains("已在持仓"),
        "重叠情形必须逐条如实说明判定形态归属：{r}"
    );
    // 写入不影响持仓与现金（自选不是账本）
    let agg = zimu_agent::lock(&store).portfolio().unwrap().agg.total_assets;
    assert!(agg > 0.0);
}

#[tokio::test]
async fn remove_watchlist_batch_reports_each_and_absence_isolated() {
    let store = seeded_store();
    {
        let s = zimu_agent::lock(&store);
        s.add_watchlist(&new_watch("601899", "紫金矿业", "SH", zimu_domain::Kind::Stock, Some(10), "有色", "观察"), "2026-10-30 09:00").unwrap();
        s.add_watchlist(&new_watch("002415", "海康威视", "SZ", zimu_domain::Kind::Stock, None, "电子", "AI 视觉"), "2026-10-29 10:00").unwrap();
    }
    let tool = RemoveWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) };

    // 批量：两条在册（含前缀形态）+ 一条不在册 → 逐条回执、不连坐
    let out = exec(&tool, json!({ "codes": ["601899", "sz002415", "999999"] })).await;
    assert_eq!(out["removed"], 2);
    assert_eq!(out["failed"], 1);
    let results = out["results"].as_array().unwrap();
    assert_eq!(results[0]["removed"]["code"], "601899");
    assert_eq!(results[1]["removed"]["code"], "002415", "前缀形态同样接受");
    assert_eq!(results[2]["ok"], false);
    let miss = results[2]["error"].as_str().unwrap();
    assert!(miss.contains("自选里没有") && miss.contains("get_watchlist"), "{miss}");
    let note = out["note"].as_str().unwrap();
    assert!(note.contains("不再产生预警") && note.contains("留档保留"), "{note}");
    assert_no_service_leak(note, "remove_watchlist 批量 note");
    assert!(zimu_agent::lock(&store).watchlist().unwrap().is_empty());

    // 单条形态照旧 + 全批失败话术
    let empty = exec(&tool, json!({ "code": "601899" })).await;
    assert_eq!(empty["removed"], 0);
    assert!(empty["note"].as_str().unwrap().contains("一条都没删掉"), "{:?}", empty["note"]);

    let over: Vec<Value> = (0..21).map(|i| json!(format!("6000{i:02}"))).collect();
    let cap = exec_err(&tool, json!({ "codes": over })).await;
    assert!(cap.contains("20") && cap.contains("复述"), "{cap}");

    let mixed = exec_err(&tool, json!({ "code": "601899", "codes": ["002415"] })).await;
    assert!(mixed.contains("二选一"), "{mixed}");
}

/// ADR-0025 D2：自选三件取软门禁（自动落库 + 读回），与写账本五件同形态
#[test]
fn watchlist_tools_are_auto_commit_per_adr_0025() {
    let deps = deps_with(seeded_store(), FakeApi::arc());
    assert!(!GetWatchlistTool { deps: deps.clone() }.requires_confirmation());
    assert!(!AddWatchlistTool { deps: deps.clone() }.requires_confirmation());
    assert!(!RemoveWatchlistTool { deps }.requires_confirmation());
}

// ============================================================================
// 北交所：ADR-0026 第一步放开行情与建议链，ADR-0027 第二步放开入账（表 CHECK v6）
// ============================================================================

/// `get_quote` 早已接受 `bj` 前缀直通（B7：显式前缀不算猜）；本例锁的是 §2 新口径
/// ——北交所 ±30% 的限价带要真的挂到返回里（此前 pct 为 null，前端/文案只能写「未配置」）
#[tokio::test]
async fn get_quote_bj_prefixed_attaches_30pct_limits() {
    let fake = FakeApi::arc();
    fake.set_quote(quote_rows(&[("bj920953", "920953", "BJ", "stock", "国子软件")]));
    let tool = GetQuoteTool { deps: deps_with(seeded_store(), fake) };

    let out = exec(&tool, json!({ "codes": "bj920953" })).await;
    let q = &out["quotes"][0];
    assert_eq!(q["code"], "920953");
    assert_eq!(q["limit_pct"], 30, "03 §2 北交所 ±30%");
    // quote_rows 的 prev = 29.5：floor((2950×130+50)/100)=3835 → 38.35；×70 → 2065 → 20.65
    assert_eq!(q["limit_up"].as_f64().unwrap(), 38.35);
    assert_eq!(q["limit_down"].as_f64().unwrap(), 20.65);
}

#[tokio::test]
async fn calc_advice_accepts_bj_prefixed_code() {
    // 建议链：bj 前缀直通 + 未持有形态（03 §10），不因市场被拒；日线合成照常
    let store = seeded_store();
    let fake = FakeApi::arc();
    let mut kl = bull_kline();
    kl.symbol = "bj920953".into(); // 当日 bar 合成要求实时行与日线同标的
    fake.set_kline(kl);
    let mut q = bull_quote(); // date=今日，保证当日 bar 合成确定性
    q.quotes[0].symbol = "bj920953".into();
    q.quotes[0].code = "920953".into();
    q.quotes[0].mkt = "BJ".into();
    q.quotes[0].name = Some("国子软件".into());
    fake.set_quote(q);
    let tool = CalcAdviceTool { deps: deps_with(store.clone(), fake) };

    let out = exec(&tool, json!({ "code": "bj920953" })).await;
    let out = first_result(&out);
    assert_eq!(out["code"], "920953");
    assert_eq!(out["kline"]["bars"], 25, "当日 bar 合成（24 根日线 + 实时行）");
    assert!(out["advice_id"].as_i64().unwrap() > 0);
    assert_eq!(
        out["action"].as_str().unwrap(),
        "买入",
        "未持有偏多 → 买入形态（与 600519 的「加仓」区分）"
    );
    assert_eq!(zimu_agent::lock(&store).list_advice(Some("920953"), 1).unwrap().len(), 1);
}

#[tokio::test]
async fn add_watchlist_accepts_bj_after_adr_0027() {
    // 第二步（ADR-0027）：北交所可入自选 → 进预警判定范围；比例按 §2 走 30%
    let store = seeded_store();
    let tool = AddWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) };
    let out = exec(
        &tool,
        json!({ "code": "bj920953", "name": "国子软件", "kind": "stock", "limit_pct": 30, "note": "北交所观察" }),
    )
    .await;
    let r = first_result(&out);
    assert_eq!(r["ok"], true, "{out}");
    assert_eq!(r["watchlist"]["mkt"], "BJ");
    assert_eq!(r["watchlist"]["limit_pct"], 30);
    assert!(out["note"].as_str().unwrap().contains("预警范围"), "{:?}", out["note"]);

    let rows = zimu_agent::lock(&store).watchlist().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].mkt, "BJ");

    // 移除同样通（批量形态 + bj 前缀）
    let removed = exec(&RemoveWatchlistTool { deps: deps_with(store.clone(), FakeApi::arc()) }, json!({ "codes": ["bj920953"] })).await;
    assert_eq!(removed["removed"], 1);
    assert!(zimu_agent::lock(&store).watchlist().unwrap().is_empty());
}

/// **ADR-0025 D5**：模型可见面零服务信息——16 件领域工具的 description / 参数
/// schema 与四份技能模板正文（逐回合注入模型）都不得出现库文件名、端点、监听地址、
/// 端口、环境变量、运行时路径的指称。收口路线是「无从得知」，不是「写了禁令」。
#[test]
fn model_surface_has_no_service_internals() {
    let deps = deps_with(seeded_store(), FakeApi::arc());
    let mut scanned: Vec<(String, String)> = Vec::new();
    macro_rules! scan {
        ($tool:expr) => {{
            let t = $tool;
            scanned.push((format!("{} description", t.name()), t.description().to_string()));
            scanned.push((format!("{} schema", t.name()), t.parameters_schema().to_string()));
        }};
    }
    scan!(MarketStatusTool { deps: deps.clone() });
    scan!(GetQuoteTool { deps: deps.clone() });
    scan!(GetHoldingsTool { deps: deps.clone() });
    scan!(SimulateTradeTool { deps: deps.clone() });
    scan!(RecordTradeTool { deps: deps.clone() });
    scan!(AdjustCashTool { deps: deps.clone() });
    scan!(GetTradesTool { deps: deps.clone() });
    scan!(UpsertHoldingTool { deps: deps.clone() });
    scan!(RemoveHoldingTool { deps: deps.clone() });
    scan!(RefreshQuotesTool { deps: deps.clone() });
    scan!(CalcAdviceTool { deps: deps.clone() });
    scan!(FinalizeAdviceTool { deps: deps.clone() });
    scan!(CalcDiagnosisTool { deps: deps.clone() });
    scan!(GetWatchlistTool { deps: deps.clone() });
    scan!(AddWatchlistTool { deps: deps.clone() });
    scan!(RemoveWatchlistTool { deps });

    // 覆盖面自适：扫描的工具名集合必须与 DOMAIN_TOOL_NAMES 完全一致（漏一件即红）
    let mut names: Vec<&str> = scanned.iter().map(|(n, _)| n.split(' ').next().unwrap()).collect();
    names.sort_unstable();
    names.dedup();
    let mut expected: Vec<&str> = zimu_agent::tools::DOMAIN_TOOL_NAMES.to_vec();
    expected.sort_unstable();
    assert_eq!(names, expected, "扫描面与领域工具清单不一致");

    for (what, text) in &scanned {
        assert_no_service_leak(text, what);
    }

    // 技能模板正文与 frontmatter 同样在模型可见面上（ADR-0021 播种、逐回合注入）
    let wd = temp_working_dir("hygiene");
    let (skills, errors) = load_zimu_skills(&wd);
    assert!(errors.is_empty(), "Skill 加载错误：{errors:?}");
    assert!(!skills.is_empty(), "未加载到系统技能，卫生扫描失去意义");
    for s in &skills {
        let fm = &s.frontmatter;
        let text = format!(
            "{}\n{}\n{}\n{}",
            fm.name,
            fm.description,
            fm.tools_required.join(" "),
            s.content
        );
        assert_no_service_leak(&text, &format!("技能 {}", fm.name));
    }
    let _ = std::fs::remove_dir_all(&wd);
}

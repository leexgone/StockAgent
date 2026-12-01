//! 建议生成工具（P4-T6，ADR-0007 的结构性落地）：
//!
//! - `calc_advice`：取数（store + zimu-market）→ `zimu-domain::advice::score_advice`
//!   （03 §10 生产口径）→ **数字列逐条写入 `advice_history`**（B9：带 generated_at +
//!   data_version）→ 返回每条的 advice_id 与全部数字。
//! - `finalize_advice`：模型文案（reason/risks）**只回填文案列**——数字永不经过
//!   模型转写，留档即可回溯「当时依据什么说的」。
//!
//! 降级边界：日线拿不到 → 拒绝出该条建议（不出全中性噪声结论）；实时行情拿不到但
//! 日线可用 → price 取末根收盘并在该条里如实标注 price_source / quote_degraded。
//!
//! ## 批量面（ADR-0029，2026-12-01，`07` C20 拍板）
//!
//! 两件都支持一次调用多标的：`calc_advice` 收 `code` 或 `codes[]`，`finalize_advice`
//! 收 `advice_id/reason/risks` 或 `items[]`；单批上限 `MAX_ITEMS = 10`——**刻意窄于
//! 自选批量的 20**：每多一只就多一次日线请求，且模型要逐条写文案，10 条已够覆盖「全
//! 持仓跑一遍」，再宽会把单回合拖到分钟级（ADR-0029 D2 记取舍）。
//!
//! 动因是 2026-11-30 的 NAS 微信事故（见 `07` R18）：单标形态每只标的要**两轮 LLM
//! 往返**（`calc_advice` 出数 → `finalize_advice` 归档），N 只持仓 = 2N 轮，必然吃光
//! 回合预算。robit 0.9.0 接通 `[app] max_steps` 只是把墙挪远——**压轮数才治根**，批量
//! 后「全持仓建议」固定 2 轮。
//!
//! 四条不变量（批量只换载体，口径一条不让）：
//! ① **留档形态不变**：一只一行 `advice_history`，数字列仍由规则函数产出、文案侧只
//!    回填（ADR-0007「数字不经模型转写」红线）；批量不产生合并行。
//! ② **打分路径不变**：单标与批量走同一段逐标函数（`score_advice` 同一入口），不存在
//!    「批量近似版」——黄金向量 advice.json 计数与期望一字未动。
//! ③ **逐条独立不连坐**：某只日线缺失/类型不明/代码非法只失败它自己，其余照常出数
//!    落档，返回 `results[]` 逐条回执（形状沿用 ADR-0025 D8 自选批量）。
//! ④ **同标折叠**：裸码与前缀两种写法视为同一标的，重复给只出一行留档——否则同批写入
//!    两条几乎相同的建议，analysis 屏与 advice_id 深链都会出现分身行。
//!
//! **返回形状统一为批量信封**（`{results[], count, advised, failed, note}`，单标也给
//! 一条元素的数组，ADR-0029 D6）：与 `add_watchlist` 的既有形状一致，模型面只有一种
//! 读法；代价是单标调用的字段层级下沉一层，本批连带改了 `/建议` 模板的流程描述与
//! 既有测试的断言路径（数字值本身零变化，有对拍用例钉着）。
//!
//! 取数姿态：实时行情**合并成一次** `quote` 请求（sidecar 本就支持多标的；逐标齐发是
//! B17 的服务端版本）；日线只能逐标请求（`/kline` 是单标端点），且**串行不并发**——与
//! 调度器补量窗口的姿态一致（`scheduler.rs` 里 `for (code, sym) in &missing` 逐个
//! await）。sidecar 的限频器与熔断是进程内状态，批量若并发打满，反而把整批请求排到
//! 10s 探针超时之后。
//!
//! 模型面文案约定（`tools/mod.rs` 头）：不写表名、内部编号、端点与地址——反向断言
//! 守护测试 `model_surface_has_no_service_internals` 机械钉死。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Days;
use robit_agent::{Tool, ToolContext, ToolResult};
use serde_json::{json, Value};
use zimu_domain::advice::{score_advice, Action, AdviceInput, Horizon, PositionMode};
// ADR-0024：不再 import check/DisciplineCtx——建议链零纪律；sell_to 仅作为
// 「降到目标仓位的卖出股数」泛式保留（目标 = 得分锚 15%/减半/清仓，非纪律线）
use zimu_domain::discipline::{sell_to, SellToInput};
use zimu_domain::lot::lot_size;
use zimu_domain::Kind;
use zimu_market::clock::now_shanghai;
use zimu_market::error::MarketError;
use zimu_market::models::{KlinePayload, QuoteRow};
use zimu_market::symbols::symbol_of;
use zimu_market::synth;
use zimu_store::{HoldingRow, NewAdvice, PortfolioView};

use super::market::split_prefixed;
use super::{market_err, ok_json, store_err, store_try};
use crate::AgentDeps;

/// kline 窗口：90 个自然日 ≈ 60 个交易日（技术信号最多要 30 根窗口 + 21 根动量基期）
const KLINE_WINDOW_DAYS: u64 = 90;

/// 单批标的/文案条数上限（ADR-0029 D2；刻意窄于自选的 20，理由见模块头）
const MAX_ITEMS: usize = 10;

fn action_label(a: Action) -> &'static str {
    match a {
        Action::Add => "加仓",
        Action::Buy => "买入",
        Action::Hold => "持有",
        Action::Trim => "减仓",
        Action::Sell => "卖出",
        Action::Dca => "定投",
    }
}

fn horizon_label(h: Horizon) -> &'static str {
    match h {
        Horizon::Short => "短线",
        Horizon::ShortMid => "短中线 2–6 周",
        Horizon::Mid => "中线 1–3 月",
        Horizon::Long => "长线 6 月+",
    }
}

/// position 文案（03 §10：当前值必须是计算值；「当前 x% → 建议 y%」与原型同款）。
/// ADR-0024：上限锚「建议 ≤y%」读法随纪律出链删除——目标只有得分锚形态。
fn position_text(current: f64, suggested: Option<f64>, mode: PositionMode) -> String {
    match mode {
        PositionMode::Target => match suggested {
            Some(s) => format!("当前 {current:.1}% → 建议 {s:.0}%"),
            None => format!("当前 {current:.1}% → 建议 {current:.0}%"),
        },
        PositionMode::Maintain => format!("当前 {current:.1}% → 维持"),
        PositionMode::Dca => format!("当前 {current:.1}% → 每月定投"),
        PositionMode::Exit => format!("当前 {current:.1}% → 建议清仓"),
        PositionMode::Flat => "当前无持仓 → 观望".to_string(),
    }
}

/// 实时行情失败的如实标注（降级不拒绝：price 回退末根收盘，口径与时点如实说明）
fn quote_degrade_note(e: &MarketError) -> String {
    match e {
        MarketError::Unavailable(m) => format!(
            "实时行情不可达（{m}），price 锚回退日线末根收盘——数字口径不变，时点旧一日"
        ),
        other => format!("实时行情失败（{other}），price 锚回退日线末根收盘"),
    }
}

/// 6 位数字闸门（与自选工具/界面表单同宽；B7 不按号段猜市场）
fn code_is_well_formed(code: &str) -> bool {
    code.len() == 6 && code.chars().all(|c| c.is_ascii_digit())
}

/// 批量信封返回。`none = true`（一条都没成档/归档）时把结果标成**失败态**：
/// 单标时代「日线拿不到 → ToolResult::error」是技能模板「本工具报错 → 停止并如实
/// 转告」那条硬规则的触发条件，批量信封把它降级成 `results[i].ok=false` 会让该触发
/// 条件失效（模型见到一个"成功"的调用，里面全是失败）。故整批未成仍报 is_error，
/// content 照旧是信封 JSON，逐条 error 一样读得到（ADR-0029 D4）。
/// 部分成功报 is_error=false——那批已落档的行是真实成果，报错误会让模型误判要重跑
/// 整批（重跑 = 同一标的第二次写留档，分身行）。
fn envelope(v: &Value, none: bool) -> ToolResult {
    let mut r = ok_json(v);
    if none {
        r.is_error = true;
    }
    r
}

/// 同一标的的归一键：前缀形态与裸代码视为一体（大小写不敏感）。非 6 位码按原样
/// 留键，让非法代码各自如实报错而不是互相吞掉
fn dedupe_key(raw: &str) -> String {
    match split_prefixed(raw) {
        Some((_, c)) => c.trim().to_string(),
        None => raw.trim().to_string(),
    }
}

// ============================================================================
// 入参归一（两件共用一套形状：单标形态与批量形态二选一，混给整批拒绝）
// ============================================================================

#[derive(serde::Deserialize, Default)]
struct CalcArgs {
    #[serde(default)]
    code: String,
    #[serde(default)]
    codes: Vec<String>,
}

#[derive(serde::Deserialize, Default)]
struct FinalizeArgs {
    #[serde(default)]
    advice_id: Option<i64>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    risks: Vec<String>,
    #[serde(default)]
    items: Vec<FinalizeItem>,
}

/// 批量形态的一条文案（reason/risks 的校验规则与单标形态逐字同一条）
#[derive(serde::Deserialize, Clone, Default)]
struct FinalizeItem {
    #[serde(default)]
    advice_id: Option<i64>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    risks: Vec<String>,
}

/// `code` / `codes` → 去空白 + 保序去重 + 上限闸门。
/// 返回 `(待办写法列表, 折叠掉的条数)`；形状问题返回 Err（整批拒绝，不做部分执行）
fn normalize_calc_codes(args: &Value) -> Result<(Vec<String>, usize), String> {
    let a: CalcArgs = serde_json::from_value(args.clone()).map_err(|e| {
        format!(
            "参数不符：{e}。一只给 code（6 位数字或 sh/sz/bj 前缀形态）；多只给 codes 数组，\
             元素写法与 code 相同；两种形态二选一"
        )
    })?;
    let raw: Vec<String> = if !a.code.trim().is_empty() {
        if !a.codes.is_empty() {
            return Err(
                "code 与 codes 二选一：一只用 code，多只用 codes（不要把 code 和 codes 混着给）"
                    .to_string(),
            );
        }
        vec![a.code.clone()]
    } else {
        a.codes.clone()
    };
    if raw.is_empty() {
        return Err("缺少标的：给 code（单只）或 codes（多只）".to_string());
    }
    let raw: Vec<String> = raw.iter().map(|s| s.trim().to_string()).collect();
    if raw.iter().any(String::is_empty) {
        return Err("codes 里有空元素——每只都要是 6 位数字或带市场前缀的完整形态".to_string());
    }
    // 保序去重（裸码与前缀两种写法折叠成一条，保留首次出现的写法）
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for r in &raw {
        let key = dedupe_key(r);
        if seen.iter().any(|k| k == &key) {
            continue;
        }
        seen.push(key);
        out.push(r.clone());
    }
    let folded = raw.len() - out.len();
    if out.len() > MAX_ITEMS {
        return Err(format!(
            "一次最多 {MAX_ITEMS} 只（本次去重后仍有 {} 只）——分批出建议，每批最多 {MAX_ITEMS} 只且逐条回执；\
             单批更宽会把日线请求与文案拖到分钟级",
            out.len()
        ));
    }
    Ok((out, folded))
}

/// `advice_id` / `items` → 归一 + 同 id 折叠（后给覆盖先给，先写的文案本就永远读不到）
fn normalize_finalize_items(args: &Value) -> Result<(Vec<FinalizeItem>, usize), String> {
    let a: FinalizeArgs = serde_json::from_value(args.clone()).map_err(|e| {
        format!(
            "参数不符：{e}。一条给 advice_id + reason + risks；多条给 items 数组，\
             每项 {{advice_id, reason, risks}}；两种形态二选一"
        )
    })?;
    let single = a.advice_id.is_some() || !a.reason.trim().is_empty() || !a.risks.is_empty();
    if single && !a.items.is_empty() {
        return Err(
            "advice_id 与 items 二选一：一条用 advice_id/reason/risks，多条用 items（不要混着给）"
                .to_string(),
        );
    }
    let items: Vec<FinalizeItem> = if single {
        vec![FinalizeItem {
            advice_id: a.advice_id,
            reason: a.reason.clone(),
            risks: a.risks.clone(),
        }]
    } else {
        a.items.clone()
    };
    if items.is_empty() {
        return Err("缺少回填内容：给 advice_id + reason + risks（单条）或 items（多条）".to_string());
    }
    let mut out: Vec<FinalizeItem> = Vec::with_capacity(items.len());
    for it in items.iter() {
        if let Some(pos) = out.iter().position(|p| p.advice_id == it.advice_id) {
            out[pos] = it.clone();
        } else {
            out.push(it.clone());
        }
    }
    let folded = items.len() - out.len();
    if out.len() > MAX_ITEMS {
        return Err(format!(
            "一次最多回填 {MAX_ITEMS} 条（本次给了 {} 条）——分批归档，每批最多 {MAX_ITEMS} 条",
            out.len()
        ));
    }
    Ok((out, folded))
}

/// 文案入参的逐条校验话术（单标/批量同一条规则，措辞与旧版逐字一致）
fn text_reject(id: Option<i64>, reason: &str, risks: &[String]) -> Option<String> {
    let Some(id) = id else {
        return Some("advice_id 缺失或不是整数——取自 calc_advice 返回的 advice_id".to_string());
    };
    if reason.trim().is_empty() {
        return Some(format!(
            "advice_id {id}：reason 不能为空（结论文案，数字取自该条 calc_advice 返回）"
        ));
    }
    if risks.iter().map(String::as_str).all(|s| s.trim().is_empty()) {
        return Some(format!(
            "advice_id {id}：risks 至少一条且不可为空串（风险自陈是这个结论可能错在哪，不允许留空）"
        ));
    }
    None
}

// ============================================================================
// calc_advice
// ============================================================================

/// 解析后的待算标的（`error=Some` 表示该条形状就不合法，逐条失败不连坐）
struct Target {
    code: String,
    symbol: Option<String>,
    error: Option<String>,
}

/// 一只标的的完整计算与组装：当日 bar 合成 → 序列对齐 → price 锚 → kind →
/// `score_advice` → （模型读数, 留档行）。`Err(拒因)` = 该条不出建议（日线为空 /
/// 类型不明），**只判这一条**。
///
/// 单标与批量共用本函数——批量不是「近似版」，同一段代码同一条打分路径
/// （ADR-0029 不变量②，对拍用例 `calc_advice_batch_numbers_identical_to_single_call`）。
#[allow(clippy::too_many_arguments)]
fn score_one(
    code: &str,
    mut kpayload: KlinePayload,
    qrow: Option<&QuoteRow>,
    holding: Option<&HoldingRow>,
    portfolio: &PortfolioView,
    as_of: Option<&str>,
    quote_note: Option<&str>,
    today: &str,
    generated_at: &str,
) -> std::result::Result<(Value, NewAdvice), String> {
    // 当日 bar 合成（实时行的价/量并入日线末根，04 附录 B）
    let today_synthesized = match qrow {
        Some(row) => synth::merge_today(&mut kpayload, row, today),
        None => false,
    };

    // closes/volumes 对齐组装（无收盘的 bar 整根丢弃——两序列必须同长）
    let mut closes: Vec<f64> = Vec::new();
    let mut volumes: Vec<Option<f64>> = Vec::new();
    for b in &kpayload.kline {
        if let Some(c) = b.close {
            closes.push(c);
            volumes.push(b.volume);
        }
    }
    if closes.is_empty() {
        return Err(format!(
            "{code} 近 {KLINE_WINDOW_DAYS} 天日线为空（可能退市或长期停牌），无法出建议——\
             如实告知用户，不要编造数字"
        ));
    }

    // price 锚：实时价优先，缺省回末根收盘
    let (price, price_source) = match qrow.and_then(|r| r.price).filter(|p| *p > 0.0) {
        Some(p) => (p, "live_quote"),
        None => (*closes.last().expect("closes 非空"), "kline_last_close"),
    };
    // 该条自己的降级标注——**只在真的回退了才写**（整批 quote 失败时顶层 note 也带
    // 一份，逐条这份让只读该条的模型同样看得见「时点旧一日」）
    let degraded = match price_source {
        "live_quote" => None,
        _ => Some(match quote_note {
            Some(m) => m.to_string(),
            None => format!(
                "{code} 的实时行情未取到有效价（该标的可能停牌/退市或整行缺失），\
                 price 锚回退日线末根收盘——数字口径不变，时点旧一日"
            ),
        }),
    };

    // kind：持仓元数据优先，缺省解析行情行（sidecar 显式 kind，B7 同源）
    let kind = match holding.map(|h| h.kind) {
        Some(k) => k,
        None => {
            let raw_kind = qrow
                .map(|r| r.kind.as_str())
                .unwrap_or(kpayload.kind.as_str());
            serde_json::from_value::<Kind>(json!(raw_kind)).map_err(|_| {
                format!("无法确定 {code} 的标的类型（行情行 kind={raw_kind} 不在 stock/etf/cb 内），拒绝出建议")
            })?
        }
    };

    // 领域打分（03 §10 生产口径；黄金向量 advice.json 同款函数）
    let held = holding.is_some();
    let weight = portfolio
        .per
        .iter()
        .find(|p| p.code == code)
        .map(|p| p.weight)
        .unwrap_or(0.0);
    let out = score_advice(&AdviceInput {
        kind,
        closes,
        volumes,
        price,
        held,
        weight,
    });

    let k_end = kpayload
        .kline
        .last()
        .map(|b| b.date.clone())
        .unwrap_or_else(|| "none".into());
    let data_version = format!("adv-v1|k={k_end}|q={}", as_of.unwrap_or("none"));
    let pos_text = position_text(out.position.current, out.position.suggested, out.position.mode);
    let dims_json = serde_json::to_value(&out.dims).unwrap_or_else(|_| json!([]));

    // 降仓数量提示（sell_to 泛式：建议仓位低于当前时给可卖股数）
    // ADR-0024：目标只来自得分锚（减仓 = weight/2、卖出 = 清仓）；单票降到
    // 25% 上限的测算归 Web 端再平衡清单（前端 sellTo 现算），建议链不给。
    let sell_qty_hint = match (held, out.position.mode, out.position.suggested) {
        (true, PositionMode::Exit, _) => holding.map(|h| h.shares),
        (true, PositionMode::Target, Some(target)) if target < weight => {
            let shares = holding.map(|h| h.shares).unwrap_or(0);
            sell_to(&SellToInput {
                mv: price * shares as f64,
                price,
                total_assets: portfolio.agg.total_assets,
                target,
                lot: lot_size(kind),
            })
            .qty
            .into()
        }
        _ => None,
    };

    let name = holding
        .map(|h| h.name.clone())
        .or_else(|| qrow.and_then(|r| r.name.clone()));
    let target_price = match (out.target_lo, out.target_hi) {
        (Some(lo), Some(hi)) => json!([lo, hi]),
        _ => Value::Null,
    };

    let read = json!({
        "code": code,
        "ok": true,
        "name": name,
        "action": action_label(out.action),
        "action_code": out.action,
        "horizon": horizon_label(out.horizon),
        "score": out.score,
        "conf": out.conf,
        "target": target_price,
        "stop": out.stop,
        "position": {
            "current": out.position.current,
            "suggested": out.position.suggested,
            "mode": out.position.mode,
            "text": pos_text.clone(),
            "sell_qty_hint": sell_qty_hint,
        },
        "dims": out.dims,
        "stats": out.stats,
        "price_used": price,
        "price_source": price_source,
        "quote_degraded": degraded,
        "kline": {
            "bars": kpayload.kline.len(),
            "end": k_end,
            "today_synthesized": today_synthesized,
            "source": kpayload.source,
            "degraded": kpayload.degraded,
        },
        "data_version": data_version.clone(),
        "generated_at": generated_at,
    });
    let new = NewAdvice {
        code: code.to_string(),
        action: action_label(out.action).to_string(),
        score: out.score,
        conf: out.conf,
        target_lo: out.target_lo,
        target_hi: out.target_hi,
        stop: out.stop,
        position: pos_text,
        dims: dims_json,
        // ADR-0024：留档列保留（v5 不回滚）但恒写空数组——纪律不再进建议
        discipline_refs: json!([]),
        data_version,
        generated_at: generated_at.to_string(),
    };
    Ok((read, new))
}

pub struct CalcAdviceTool {
    pub deps: Arc<AgentDeps>,
}

#[async_trait]
impl Tool for CalcAdviceTool {
    fn name(&self) -> &str {
        "calc_advice"
    }

    fn description(&self) -> &str {
        // 模型面文案（打分口径 docs/03 §10，ADR-0007 数字归规则 / ADR-0024 纪律出链 /
        // ADR-0029 批量面）。
        concat!(
            "生成分析结论的全部数字（规则打分，数字不经模型转写）：",
            "score/conf/四维 dims/action/horizon/target 目标区间/stop 止损/position 建议仓位",
            "/中间量 stats（MA5/MA20/动量/区间位置/量比/票数），并当场逐条留档数字、返回 advice_id。",
            "结论完全由行情信号决定。",
            "**支持批量**：一只给 code，多只给 codes 数组（一次最多 10 只，超出会拒绝并要求分批；",
            "两种形态二选一；同一标的重复给只算一条）。多只时实时行情合并成一次请求、日线逐只取。",
            "输入依赖近 90 天日线，日线拿不到只拒那一条，其余照常出数落档（results 逐条回执）。",
            "返回 results 每项含该标的的全部数字与 advice_id，**数字是各条文案的唯一来源**，",
            "不得跨标的借用、不得自行编造或改写；",
            "写完各条结论/理由/风险后必须调用 finalize_advice 归档（多条用 items 一次给完），否则留档缺文案。",
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "单只标的：持仓内可用裸代码（600519）；非持仓必须带市场前缀（sh600519）。与 codes 二选一"
                },
                "codes": {
                    "type": "array",
                    "description": "批量形态：要出建议的代码列表（写法与 code 相同；一次最多 10 只，逐条独立回执，某只失败不影响其余）",
                    "maxItems": MAX_ITEMS,
                    "items": { "type": "string" }
                }
            }
        })
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        let (raws, folded) = match normalize_calc_codes(&args) {
            Ok(v) => v,
            Err(msg) => return Ok(ToolResult::error(msg)),
        };

        // ---- 组合上下文一次读齐（批量共用，避免逐条反复抢锁）----
        let (holdings, portfolio) = {
            let s = crate::lock(&self.deps.store);
            (store_try!(s.holdings()), store_try!(s.portfolio()))
        };

        // ---- 标的解析：前缀形态直通；裸代码查持仓（B7 不做号段猜测）----
        let targets: Vec<Target> = raws
            .into_iter()
            .map(|raw| match split_prefixed(&raw) {
                Some((p, c)) => Target {
                    code: c.to_string(),
                    symbol: Some(format!("{p}{c}")),
                    error: None,
                },
                None => match holdings.iter().find(|h| h.code == raw) {
                    Some(h) => Target {
                        code: raw.clone(),
                        symbol: symbol_of(&h.mkt, &h.code),
                        error: None,
                    },
                    None => Target {
                        code: raw.clone(),
                        symbol: None,
                        error: Some(format!(
                            "{raw}：不在持仓且未带市场前缀。请用 sh/sz 前缀完整形态（如 sh{raw}），\
                             或先在界面录入持仓"
                        )),
                    },
                },
            })
            .collect();

        // ---- 实时行情：全批合并一次请求（ADR-0029 D5）----
        let symbols: Vec<String> = targets.iter().filter_map(|t| t.symbol.clone()).collect();
        let mut quote_rows: Vec<QuoteRow> = Vec::new();
        let mut as_of: Option<String> = None;
        let mut quote_note: Option<String> = None;
        if !symbols.is_empty() {
            match self.deps.market.quote(&symbols).await {
                Ok(p) => {
                    as_of = Some(p.as_of.clone());
                    quote_rows = p.quotes.clone();
                }
                Err(e) => quote_note = Some(quote_degrade_note(&e)),
            }
        }

        // ---- 逐标：日线（串行）→ 打分 → 组装数字与留档行 ----
        let now = now_shanghai();
        let start = (now.date_naive() - Days::new(KLINE_WINDOW_DAYS))
            .format("%Y-%m-%d")
            .to_string();
        let today = now.date_naive().format("%Y-%m-%d").to_string();
        let generated_at = now.format("%Y-%m-%d %H:%M").to_string();

        let mut results: Vec<Value> = Vec::with_capacity(targets.len());
        let mut drafts: Vec<(usize, NewAdvice)> = Vec::new();
        for t in targets {
            let idx = results.len();
            if let Some(msg) = t.error {
                results.push(json!({ "code": t.code, "ok": false, "error": msg }));
                continue;
            }
            if !code_is_well_formed(&t.code) {
                results.push(json!({
                    "code": t.code, "ok": false,
                    "error": format!("{}：代码要 6 位数字（可带 sh/sz/bj 前缀）——先跟用户确认代码，不要猜", t.code),
                }));
                continue;
            }
            let symbol = t.symbol.clone().unwrap_or_default();
            let qrow = quote_rows.iter().find(|r| r.symbol == symbol).cloned();
            let holding = holdings.iter().find(|h| h.code == t.code);

            // 日线（硬依赖：拿不到只拒这一条，不出全中性噪声结论）
            let kpayload = match self
                .deps
                .market
                .kline(&symbol, None, Some(&start), None)
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    let msg = match e {
                        MarketError::Unavailable(m) => format!(
                            "行情服务不可达，无法生成建议（建议依赖近 {KLINE_WINDOW_DAYS} 天日线）：{m}。\
                             请稍后重试，或让用户检查行情服务是否在线"
                        ),
                        other => market_err(other).content,
                    };
                    results.push(json!({ "code": t.code, "ok": false, "error": msg }));
                    continue;
                }
            };
            // 单标/批量同一条路径（ADR-0029 不变量②）
            match score_one(
                &t.code,
                kpayload,
                qrow.as_ref(),
                holding,
                &portfolio,
                as_of.as_deref(),
                quote_note.as_deref(),
                &today,
                &generated_at,
            ) {
                Ok((read, new)) => {
                    results.push(read);
                    drafts.push((idx, new));
                }
                Err(msg) => results.push(json!({ "code": t.code, "ok": false, "error": msg })),
            }
        }

        // ---- 落档：一只一行（留档形态与单标时代逐字相同，ADR-0029 D1）----
        // 写失败只判该条——本层不做跨行回滚，也不许把没落档的行报成已留档
        let mut unwritten = 0usize;
        {
            let s = crate::lock(&self.deps.store);
            for (idx, new) in &drafts {
                match s.insert_advice(new) {
                    Ok(id) => {
                        if let Some(obj) = results[*idx].as_object_mut() {
                            obj.insert("advice_id".into(), json!(id));
                        }
                    }
                    Err(e) => {
                        unwritten += 1;
                        let msg = store_err(e).content;
                        results[*idx] = json!({
                            "code": new.code, "ok": false,
                            "error": format!("数字已算出但未写入留档：{msg}——本条未归档，不要向用户宣称已留档"),
                        });
                    }
                }
            }
        }

        let ok_count = results.iter().filter(|r| r["ok"] == json!(true)).count();
        let total = results.len();
        let failed = total - ok_count;
        let mut note = if total == 1 {
            if ok_count == 1 {
                concat!(
                    "以上数字全部由规则函数产出，数字已留档；",
                    "你文案中出现的每个数字必须原样取自本返回（conf 是样本内信号一致性、不是胜率，不得写成涨跌概率）。",
                    "本结论完全由行情信号决定。",
                    "写完文案后调用 finalize_advice(advice_id, reason, risks) 归档，risks 至少一条。",
                )
                .to_string()
            } else {
                "本次未能出建议——按 results 里的 error 如实向用户说明原因，绝对禁止凭记忆或估计编数字"
                    .to_string()
            }
        } else if ok_count == 0 {
            format!("本批 {total} 条一条都没出成——逐条看 results 里的 error，向用户如实说明失败原因，不要编数字")
        } else if failed == 0 {
            format!(
                "已批量出数并逐条留档 {ok_count} 行（一只一行、各有独立 advice_id）。\
                 请为每一条**分别**写结论/为什么/怎么做与风险自陈，再用一次 finalize_advice(items=…) \
                 整批归档；每条文案的数字只取该条自己的返回，不得跨标的借用、不得自行计算。"
            )
        } else {
            format!(
                "本批 {total} 条：出数并留档 {ok_count}，未成 {failed}——逐条独立不连坐。成档的那几条各自\
                 写文案后用一次 finalize_advice(items=…) 归档；未成的按 results 里的 error 逐条向用户说明，\
                 别只报成功数、更不要为失败的那几条编数字"
            )
        };
        if let Some(msg) = &quote_note {
            note.push_str(&format!(" 整批行情降级：{msg}"));
        }
        if folded > 0 {
            note.push_str(&format!(
                " 本次有 {folded} 条重复标的已折叠（同一标的只出一行留档）。"
            ));
        }
        if unwritten > 0 {
            note.push_str(&format!(
                " 有 {unwritten} 条数字算出但未落档（见该条 error），不得向用户宣称已留档。"
            ));
        }

        Ok(envelope(
            &json!({
                "results": results,
                "count": total,
                "advised": ok_count,
                "failed": failed,
                "note": note,
            }),
            ok_count == 0,
        ))
    }
}

// ============================================================================
// finalize_advice
// ============================================================================

pub struct FinalizeAdviceTool {
    pub deps: Arc<AgentDeps>,
}

#[async_trait]
impl Tool for FinalizeAdviceTool {
    fn name(&self) -> &str {
        "finalize_advice"
    }

    fn description(&self) -> &str {
        // 模型面文案（数字/文案分列不可互改=ADR-0007；risks 硬规则 docs/03 §10；
        // ADR-0029 批量回填）。
        concat!(
            "把你写好的建议文案回填进留档（只动 reason/risks 文案列，数字不可改写）。",
            "**支持批量**：一条给 advice_id + reason + risks；多条给 ",
            "items=[{advice_id, reason, risks}]（一次最多 10 条，两种形态二选一；",
            "同一 advice_id 重复给只保留最后一条）。",
            "每条的 reason = 结论文案（其中的数字必须原样来自该 advice_id 那次 calc_advice 的返回，",
            "并包含失效条件，如「收盘跌破止损价 x 则结论失效」）、",
            "risks = 风险自陈字符串数组（至少一条，不可为空）。",
            "逐条独立：某条文案不合规则只拒那一条，其余照常归档（results 逐条回执）。",
            "每次 calc_advice 之后必须调用本工具完成归档。",
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "advice_id": { "type": "integer", "description": "calc_advice 返回的留档 id（单条形态）。与 items 二选一" },
                "reason": { "type": "string", "description": "结论文案（数字原样取自该条 calc_advice 返回；含目标价/止损/失效条件）——单条形态用" },
                "risks": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "风险自陈，至少一条（这个结论可能错在哪）——单条形态用"
                },
                "items": {
                    "type": "array",
                    "description": "批量形态：每项 {advice_id, reason, risks}，字段规则与单条形态逐字相同；一次最多 10 条，逐条独立回执",
                    "maxItems": MAX_ITEMS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "advice_id": { "type": "integer" },
                            "reason": { "type": "string" },
                            "risks": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["advice_id", "reason", "risks"]
                    }
                }
            }
        })
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        let (items, folded) = match normalize_finalize_items(&args) {
            Ok(v) => v,
            Err(msg) => return Ok(ToolResult::error(msg)),
        };

        let mut results: Vec<Value> = Vec::with_capacity(items.len());
        let mut done = 0usize;
        {
            let s = crate::lock(&self.deps.store);
            for it in &items {
                let id_display = it
                    .advice_id
                    .map(|v| json!(v))
                    .unwrap_or(Value::Null);
                if let Some(msg) = text_reject(it.advice_id, &it.reason, &it.risks) {
                    results.push(json!({ "advice_id": id_display, "ok": false, "error": msg }));
                    continue;
                }
                let id = it.advice_id.unwrap_or_default();
                let reason = it.reason.trim().to_string();
                let risks: Vec<String> = it
                    .risks
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                match (s.finalize_advice(id, &reason, &risks), s.advice(id)) {
                    (Ok(false), _) => results.push(json!({
                        "advice_id": id, "ok": false,
                        "error": format!("advice_id {id} 不存在——先调 calc_advice 生成数字留档，再回填文案"),
                    })),
                    (Ok(true), Ok(Some(row))) => {
                        done += 1;
                        results.push(json!({
                            "advice_id": id, "ok": true,
                            "archived": serde_json::to_value(row).unwrap_or(Value::Null),
                        }));
                    }
                    (Ok(true), Ok(None)) => results.push(json!({
                        "advice_id": id, "ok": false,
                        "error": format!("advice_id {id} 文案已回填但读回为空（内部异常）——本条按未归档处理，勿宣称已留档"),
                    })),
                    (Ok(true), Err(e)) => results.push(json!({
                        "advice_id": id, "ok": false,
                        "error": format!("文案已回填但读回失败：{}", store_err(e).content),
                    })),
                    (Err(e), _) => results.push(json!({
                        "advice_id": id, "ok": false, "error": store_err(e).content,
                    })),
                }
            }
        }

        let total = results.len();
        let failed = total - done;
        let mut note = if total == 1 {
            if done == 1 {
                "已归档：数字与文案同行留档、可回溯。可在回复末尾告知用户本条建议已留档。".to_string()
            } else {
                "本条未归档——按 results 里的 error 纠正后重试（如补齐 risks）".to_string()
            }
        } else if failed == 0 {
            format!("已批量归档 {done} 条建议的文案（每条与各自的数字同行留档、可回溯）。可在回复末尾说明这些建议已留档。")
        } else if done == 0 {
            format!("本批 {total} 条一条都没归档——逐条看 results 里的 error，纠正后重提")
        } else {
            format!(
                "本批 {total} 条：归档 {done}，未成 {failed}——逐条独立不连坐，未成的按 error 纠正后补交，\
                 别只报成功数"
            )
        };
        if folded > 0 {
            note.push_str(&format!(
                " 本次有 {folded} 条重复 advice_id 已折叠（只保留最后给的那一条）。"
            ));
        }

        Ok(envelope(
            &json!({
                "results": results,
                "count": total,
                "archived": done,
                "failed": failed,
                "note": note,
            }),
            done == 0,
        ))
    }
}

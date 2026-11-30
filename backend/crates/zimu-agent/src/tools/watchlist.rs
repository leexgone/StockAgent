//! 自选观察清单工具（ADR-0025，2026-11-30）：`get_watchlist` / `add_watchlist` /
//! `remove_watchlist`——B13 自选链的智能体半边（此前只有界面能维护）。
//!
//! 复用 `zimu-store` 既有三方法（`watchlist` / `add_watchlist` / `remove_watchlist`），
//! 与 HTTP 面同一条存储路径：零新增 store 方法、零 schema 迁移、零契约变更。
//!
//! **写侧批量（2026-11-30 二批，用户拍板「改为批量操作」）**：`add_watchlist` 收
//! `code`（单条）或 `items[]`（逐条自带字段），`remove_watchlist` 收 `code` 或
//! `codes[]`；单次上限 `MAX_ITEMS = 20`，超出如实拒绝分批。批量的两条硬要求：
//! ① **逐条独立、不连坐**——一只坏代码/缺名称不影响同批其余，返回 `results[]`
//! 逐条回执（`ok` / `created` / `merged` / `sources` / `error`）+ 顶层计数；
//! ② 需要行情补齐的标的**合并成一次 quote 请求**（与调度器自选行情同姿态，
//! `03` §12）——sidecar 的限频器/熔断是进程内状态，N 次单标往返是 B17 的服务端版本。
//! 读侧本就是批量（`get_watchlist` 一次全量）。
//!
//! **本层唯一的口径动作 = 合并更新（ADR-0025 D3）**：store/HTTP 的 upsert 是整行覆盖
//! （界面表单恒提交全字段，无感），模型极易只给 `{code, name}` 改一句备注，把
//! `limit_pct` / `sector` 静默清零——`limit_pct` 清零 = 该标的涨跌停判定退化为板块
//! 推断（ETF 直接不参与），属预警能力无声降级。故工具先读现有行、未显式给出的字段
//! 带原值回写，并在每条回执里如实报告合并了哪些字段。**不提供值即保留原值，本工具
//! 不做清空**（清空走界面整行覆盖）。语义分叉成文于 `03` §12「自选清单的维护入口」。
//!
//! 定性（ADR-0025 D2）：写自选 = **判定范围变更**，不是账本写入——不动现金、不写
//! 流水、不进 recalc、不产生已实现盈亏。门禁取软形态（写账本五件同款）：
//! `requires_confirmation=false` + 自动落库 + 读回 + 宣读；移除的对话内两步确认由
//! description 与人格纪律承载（工具无状态，不实现确认参数）——批量下 = 调用前复述
//! **全部**待删行与后果，一次明确同意覆盖整批。
//!
//! 缺项补齐（D4）：`mkt` 永不猜（B7——前缀形态或显式字段二选一，`BJ` 不在取值域）；
//! `name` / `kind` 缺省且现值也无时由行情行的显式字段补齐（属标的显示属性，非账户
//! 数字）并标注来源；补不出该条失败，其余照写。代码格式闸门与界面同宽（6 位数字，
//! `frontend/src/lib/kind.ts:symbolOf` 同款）。
//!
//! 模型面文案（`tools/mod.rs` 头约定 + ADR-0025 D5）：不写表名、端点、库文件名、
//! 地址、端口、环境变量——反向断言守护测试 `model_surface_has_no_service_internals`
//! 机械钉死。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use robit_agent::{Tool, ToolContext, ToolResult};
use serde_json::{json, Value};
use zimu_domain::Kind;
use zimu_market::models::{QuotePayload, QuoteRow, QuoteStatus};
use zimu_market::symbols::symbol_of;
use zimu_store::{NewWatchlist, WatchlistError, WatchlistRow};

use super::market::split_prefixed;
use super::{market_err, now_ts, ok_json, store_err, store_try};
use crate::AgentDeps;

/// 单次调用的条数上限（守卫取向同 B17：不做无上限齐发，超出如实拒绝分批）
const MAX_ITEMS: usize = 20;

/// WatchlistError → 面向对话文本：BadInput 校验细节如实透传（模型可转述纠正），
/// Store 走脱敏通道（细节进日志）——与 upsert_holding 的错误分层同款
fn watchlist_err(e: WatchlistError) -> String {
    let described = e.to_string();
    match e {
        WatchlistError::BadInput(_) => format!("自选写入被拒：{described}"),
        // 统一脱敏话术（细节进日志）——批量路径要字符串而非 ToolResult，不能整批早退
        WatchlistError::Store(_) => store_err(described).content,
    }
}

/// 自选行的模型面形态：store 行 + 现算 `held`（该代码是否同时在持仓里）
fn row_with_held(row: &WatchlistRow, held: bool) -> Value {
    let mut v = serde_json::to_value(row).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("held".into(), json!(held));
    }
    v
}

/// 行情行的 kind 解析（sidecar 显式字段，与 get_quote 同款容错；未知值不猜）
fn kind_from_quote(row: &QuoteRow) -> Option<Kind> {
    if row.status != QuoteStatus::Ok {
        return None;
    }
    serde_json::from_value::<Kind>(json!(row.kind)).ok()
}

/// 代码清洗：接受前缀形态（拆出市场）；返回 `(code, 前缀给出的市场, 是否北交所)`
fn parse_code(raw: &str) -> (String, Option<String>, bool) {
    match split_prefixed(raw) {
        Some((p, c)) => (
            c.to_string(),
            Some(p.to_ascii_uppercase()),
            p.eq_ignore_ascii_case("bj"),
        ),
        None => (raw.trim().to_string(), None, false),
    }
}

/// 6 位数字闸门（与界面表单/symbolOf 同宽）
fn code_is_well_formed(code: &str) -> bool {
    code.len() == 6 && code.chars().all(|c| c.is_ascii_digit())
}

/// 请求归一：`code` 与 `items`/`codes` 二选一；返回 `(条目, 全局错误)`
fn normalize_add(args: &Value) -> Result<Vec<AddItem>, String> {
    let a: AddArgs = serde_json::from_value(args.clone()).map_err(|e| {
        format!(
            "参数不符：{e}。一只给 code（6 位数字或 sh/sz 前缀形态）；多只给 items 数组，\
             每项 {{code, name?, mkt?, kind?, limit_pct?, sector?, note?}}；两种形态二选一"
        )
    })?;
    let has_code = !a.code.trim().is_empty();
    if has_code && !a.items.is_empty() {
        return Err("code 与 items 二选一：一只用 code，多只用 items（不要把 code 和 items 混着给）".to_string());
    }
    let items = if has_code {
        vec![AddItem {
            code: a.code.clone(),
            name: a.name.clone(),
            mkt: a.mkt.clone(),
            kind: a.kind,
            limit_pct: a.limit_pct,
            sector: a.sector.clone(),
            note: a.note.clone(),
        }]
    } else {
        a.items
    };
    if items.is_empty() {
        return Err("缺少标的：给 code（单只）或 items（多只）".to_string());
    }
    // 同一标的在一批里出现多次 → 先折叠成一条（后给的字段覆盖先给的）。不折叠的话，
    // 后一条按「新建」合并空字段，会把前一条刚写进去的 limit_pct/sector/note 清空
    let items = fold_duplicates(items);
    if items.len() > MAX_ITEMS {
        return Err(format!(
            "一次最多 {MAX_ITEMS} 条（本次去重后仍有 {} 条）——分批记，每批最多 {MAX_ITEMS} 条且逐条回执",
            items.len()
        ));
    }
    Ok(items)
}

/// 批次内同标的折叠：键 = 合法 6 位代码（前缀形态与裸代码视为同一标的），
/// 非法代码各留一条让逐条错误如实呈现；字段后给覆盖先给
fn fold_duplicates(reqs: Vec<AddItem>) -> Vec<AddItem> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, AddItem> = HashMap::new();
    for req in reqs {
        let raw = req.code.trim().to_string();
        let (digits, _, _) = parse_code(&raw);
        let key = if code_is_well_formed(&digits) { digits } else { raw.clone() };
        if let Some(prev) = by_key.get_mut(&key) {
            if !req.name.trim().is_empty() {
                prev.name = req.name.clone();
            }
            if !req.mkt.trim().is_empty() {
                prev.mkt = req.mkt.clone();
            }
            if req.kind.is_some() {
                prev.kind = req.kind;
            }
            if req.limit_pct.is_some() {
                prev.limit_pct = req.limit_pct;
            }
            if !req.sector.trim().is_empty() {
                prev.sector = req.sector.clone();
            }
            if !req.note.trim().is_empty() {
                prev.note = req.note.clone();
            }
        } else {
            let mut first = req;
            first.code = raw;
            order.push(key.clone());
            by_key.insert(key, first);
        }
    }
    order.into_iter().filter_map(|k| by_key.remove(&k)).collect()
}

fn normalize_codes(args: &Value) -> Result<Vec<String>, String> {
    let a: RemoveArgs = serde_json::from_value(args.clone())
        .map_err(|e| format!("参数不符：{e}。一只给 code，多只给 codes 数组（两种形态二选一）"))?;
    let has_code = !a.code.trim().is_empty();
    if has_code && !a.codes.is_empty() {
        return Err("code 与 codes 二选一：一只用 code，多只用 codes".to_string());
    }
    let list = if has_code { vec![a.code.clone()] } else { a.codes.clone() };
    if list.is_empty() {
        return Err("缺少标的：给 code（单只）或 codes（多只）".to_string());
    }
    // 去重（同码重复给会第二条报「不在清单里」的假失败）；非法码各留一条如实报错
    let mut seen: HashSet<String> = HashSet::new();
    let list: Vec<String> = list
        .into_iter()
        .filter(|raw| {
            let (digits, _, _) = parse_code(raw);
            let key = if code_is_well_formed(&digits) { digits } else { raw.trim().to_string() };
            seen.insert(key)
        })
        .collect();
    if list.len() > MAX_ITEMS {
        return Err(format!(
            "一次最多 {MAX_ITEMS} 条（本次给了 {} 条）——分批移除，且每批都要先向用户复述待删行",
            list.len()
        ));
    }
    Ok(list)
}

/// 自选写侧单条输入（除 code 外全可选：未提供 = 保留原值，见模块头 D3）
#[derive(serde::Deserialize, Clone)]
struct AddItem {
    code: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mkt: String,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    limit_pct: Option<i64>,
    #[serde(default)]
    sector: String,
    #[serde(default)]
    note: String,
}

#[derive(serde::Deserialize, Default)]
struct AddArgs {
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mkt: String,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    limit_pct: Option<i64>,
    #[serde(default)]
    sector: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    items: Vec<AddItem>,
}

#[derive(serde::Deserialize, Default)]
struct RemoveArgs {
    #[serde(default)]
    code: String,
    #[serde(default)]
    codes: Vec<String>,
}

/// 归一后的待写草稿（一标的一份）
struct Draft {
    code: String,
    mkt: String,
    name: String,
    kind: Option<Kind>,
    limit_pct: Option<i64>,
    sector: String,
    note: String,
    merged: Vec<&'static str>,
    created: bool,
    /// 需要行情补名称/类型时的查询代码；None = 字段齐备不打行情
    need_symbol: Option<String>,
    error: Option<String>,
}

pub struct GetWatchlistTool {
    pub deps: Arc<AgentDeps>,
}

#[async_trait]
impl Tool for GetWatchlistTool {
    fn name(&self) -> &str {
        "get_watchlist"
    }

    fn description(&self) -> &str {
        concat!(
            "查主人的自选观察清单（无参数，一次全量，按加入时间序）：代码、名称、市场、类型、",
            "涨跌停比例、行业、观察备注、加入时间，并现算 held 标出该代码是否同时持有。",
            "自选是观察性标的——不进组合、不计权重与盈亏，预警只按观察形态判定",
            "（盯涨跌停/放量/转债强赎与临近到期，不盯成本与止盈止损）。",
            "清单里没有行情价：要最新价把 mkt 转小写拼在 code 前（如 sh600519）再调 get_quote。",
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn requires_confirmation(&self) -> bool {
        false
    }

    async fn execute(
        &self,
        _args: Value,
        _ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        let s = crate::lock(&self.deps.store);
        let rows = store_try!(s.watchlist());
        let held: HashSet<String> = store_try!(s.holdings())
            .into_iter()
            .map(|h| h.code)
            .collect();
        drop(s);

        let count = rows.len();
        let items: Vec<Value> = rows
            .iter()
            .map(|r| row_with_held(r, held.contains(&r.code)))
            .collect();
        let note = if count == 0 {
            concat!(
                "自选清单还是空的——如实告诉主人还没有观察标的；",
                "需要的话可以替她记一只或一批（给代码 + 市场，名称与类型可由行情补齐）。",
            )
        } else {
            concat!(
                "held=true 的行已在持仓里，预警按持仓形态判定，这条自选只作观察备注载体；",
                "held=false 是纯观察标的。改动清单用 add_watchlist / remove_watchlist（可批量）。",
            )
        };
        Ok(ok_json(&json!({ "watchlist": items, "count": count, "note": note })))
    }
}

pub struct AddWatchlistTool {
    pub deps: Arc<AgentDeps>,
}

#[async_trait]
impl Tool for AddWatchlistTool {
    fn name(&self) -> &str {
        "add_watchlist"
    }

    fn description(&self) -> &str {
        concat!(
            "把标的加入主人的自选观察清单，或更新已有行；**支持批量**。参数：一只给 ",
            "code（6 位数字，或 sh/sz 前缀完整形态如 sh600519——前缀即市场）；多只给 ",
            "items=[{code, name?, mkt?, kind?, limit_pct?, sector?, note?}]（逐条各给字段，",
            "一次最多 20 条，超出会拒绝并要求分批；code 与 items 二选一）。",
            "**按代码幂等**：已存在则更新，加入时间保留首次值。**只提供要改的字段**——未给出的",
            "一律保留原值（本工具不清空任何字段，要清空走界面整行覆盖），所以改备注不会顺手",
            "清掉涨跌停比例与行业。mkt(SH|SZ) 裸代码时必须给，不按代码首字母猜市场；北交所标的",
            "暂不入自选（行情与建议可先查，入账等存储侧放开另案）；",
            "name / kind 不给时用现值，现值也没有则由行情数据补齐（缺的标的合并成一次行情请求，",
            "返回的 sources 标注来源）。limit_pct 不给 = 保留原值，新建留空按板块推断",
            "（ETF 常推不出 → 该标的不参与涨跌停判定）。",
            "返回 results 逐条回执（ok/created/merged/sources/watchlist），某条失败不影响其余；",
            "同一标的在一批里重复给（含裸码与前缀两种写法）会合并成一条、后给的字段覆盖先给的，",
            "只落库一次；写完**逐行**向用户宣读，并说明这些标的自下一轮行情起进入预警范围。",
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "code": { "type": "string", "description": "单只标的：6 位数字，或带市场前缀的完整形态（sh600519 / sz002415）。与 items 二选一" },
                "name": { "type": "string", "description": "名称（可不给：有现值用现值，否则由行情补齐）——单条形态用" },
                "mkt":  { "type": "string", "enum": ["SH", "SZ"], "description": "市场；给了前缀形态可省，裸代码必须给（不按代码猜）" },
                "kind": { "type": "string", "enum": ["stock", "etf", "cb"], "description": "类型；不给时用现值或行情补齐（类型决定涨跌停推断与转债类判定）" },
                "limit_pct": { "type": ["integer", "null"], "description": "涨跌停 %（如 10 / 20）；不给 = 保留原值，新建留空按板块推断" },
                "sector": { "type": "string", "description": "行业（不给 = 保留原值）" },
                "note":   { "type": "string", "description": "观察理由/备注（不给 = 保留原值，纯展示不参与计算）" },
                "items": {
                    "type": "array",
                    "description": "批量形态：每项字段同上（code 必填，其余可省 = 保留原值/由行情补齐）；一次最多 20 条，逐条独立回执",
                    "maxItems": MAX_ITEMS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "code": { "type": "string" },
                            "name": { "type": "string" },
                            "mkt": { "type": "string", "enum": ["SH", "SZ"] },
                            "kind": { "type": "string", "enum": ["stock", "etf", "cb"] },
                            "limit_pct": { "type": ["integer", "null"] },
                            "sector": { "type": "string" },
                            "note": { "type": "string" }
                        },
                        "required": ["code"]
                    }
                }
            }
        })
    }

    fn requires_confirmation(&self) -> bool {
        // ADR-0025 D2：软门禁（自动落库 + 读回 + 宣读），与写账本五件同款形态
        false
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        let reqs = match normalize_add(&args) {
            Ok(v) => v,
            Err(msg) => return Ok(ToolResult::error(msg)),
        };

        // ---- 一次性读现值与持仓（批量共用，避免逐条反复抢锁）----
        let (existing_map, held_set) = {
            let s = crate::lock(&self.deps.store);
            let map: HashMap<String, WatchlistRow> =
                store_try!(s.watchlist()).into_iter().map(|r| (r.code.clone(), r)).collect();
            let held: HashSet<String> =
                store_try!(s.holdings()).into_iter().map(|h| h.code).collect();
            (map, held)
        };

        // ---- 逐条归一（解析/校验/合并现值），坏条目只标该条 error ----
        let mut drafts: Vec<Draft> = Vec::with_capacity(reqs.len());
        for req in &reqs {
            let raw = req.code.trim().to_string();
            let (code, prefix_mkt, bj) = parse_code(&raw);
            let fail = |msg: String| Draft {
                code: raw.clone(),
                mkt: String::new(),
                name: String::new(),
                kind: None,
                limit_pct: None,
                sector: String::new(),
                note: String::new(),
                merged: Vec::new(),
                created: false,
                need_symbol: None,
                error: Some(msg),
            };
            if bj {
                drafts.push(fail(
                    "自选观察清单暂不支持北交所标的（市场只认 SH / SZ）；它的行情与建议可以先查，\
                     入自选等存储侧放开后再记"
                        .to_string(),
                ));
                continue;
            }
            if !code_is_well_formed(&code) {
                drafts.push(fail(format!(
                    "{raw}：代码要 6 位数字（可带 sh/sz 前缀）——先跟用户确认代码，不要猜"
                )));
                continue;
            }
            let arg_mkt = req.mkt.trim().to_ascii_uppercase();
            if !arg_mkt.is_empty() && arg_mkt != "SH" && arg_mkt != "SZ" {
                drafts.push(fail(format!(
                    "市场码非法：{}（只接受 SH / SZ；北交所标的暂不支持自选观察）",
                    req.mkt.trim()
                )));
                continue;
            }
            let existing = existing_map.get(&code);
            let mkt = match (!arg_mkt.is_empty())
                .then_some(arg_mkt.clone())
                .or_else(|| prefix_mkt.clone())
                .or_else(|| existing.map(|e| e.mkt.clone()))
            {
                Some(m) => m,
                None => {
                    drafts.push(fail(format!(
                        "{code}：缺市场。请给 SH / SZ，或用 sh{code} / sz{code} 前缀形态——\
                         市场不按代码首字母猜（深市 ETF 会以 5 开头），先问用户属于沪市还是深市"
                    )));
                    continue;
                }
            };

            // 合并：未提供的字段原样带回（本工具不做清空）
            let mut merged: Vec<&'static str> = Vec::new();
            let mut name = req.name.trim().to_string();
            if name.is_empty() {
                if let Some(e) = existing {
                    name = e.name.clone();
                    merged.push("name");
                }
            }
            let mut kind = req.kind;
            if kind.is_none() {
                if let Some(e) = existing {
                    kind = Some(e.kind);
                    merged.push("kind");
                }
            }
            let limit_pct = match req.limit_pct {
                Some(v) => Some(v),
                None => {
                    if existing.is_some() {
                        merged.push("limit_pct");
                    }
                    existing.and_then(|e| e.limit_pct)
                }
            };
            let sector = if req.sector.trim().is_empty() {
                if existing.is_some() {
                    merged.push("sector");
                }
                existing.map(|e| e.sector.clone()).unwrap_or_default()
            } else {
                req.sector.trim().to_string()
            };
            let note = if req.note.trim().is_empty() {
                if existing.is_some() {
                    merged.push("note");
                }
                existing.map(|e| e.note.clone()).unwrap_or_default()
            } else {
                req.note.trim().to_string()
            };

            // 名称或类型仍缺 → 需要行情；拼不出 symbol 直接判该条失败
            let need_symbol = if name.is_empty() || kind.is_none() {
                match symbol_of(&mkt, &code) {
                    Some(sym) => Some(sym),
                    None => {
                        drafts.push(fail(format!(
                            "{code}：市场码拼不出查询代码（应为 SH / SZ）"
                        )));
                        continue;
                    }
                }
            } else {
                None
            };

            drafts.push(Draft {
                code,
                mkt,
                name,
                kind,
                limit_pct,
                sector,
                note,
                merged,
                created: existing.is_none(),
                need_symbol,
                error: None,
            });
        }

        // ---- 行情补齐：全批缺名称/类型的标的合并一次请求（sidecar 逐标的缓存 +
        //      补齐兜底，03 §12 与调度器同姿态）；失败只判依赖行情的条目，其余照写 ----
        let symbols: Vec<String> = {
            let mut seen = HashSet::new();
            drafts
                .iter()
                .filter(|d| d.error.is_none() && d.need_symbol.is_some())
                .filter_map(|d| d.need_symbol.clone())
                .filter(|s| seen.insert(s.clone()))
                .collect()
        };
        let mut payload: Option<QuotePayload> = None;
        let mut quote_error: Option<String> = None;
        if !symbols.is_empty() {
            match self.deps.market.quote(&symbols).await {
                Ok(p) => payload = Some(p),
                Err(e) => quote_error = Some(market_err(e).content),
            }
        }

        // ---- 逐条落库（互不连坐）----
        let now = now_ts();
        let mut results: Vec<Value> = Vec::with_capacity(drafts.len());
        let mut ok_count = 0usize;
        for d in drafts {
            if let Some(msg) = d.error {
                results.push(json!({ "code": d.code, "ok": false, "error": msg }));
                continue;
            }
            let mut sources = serde_json::Map::new();
            let mut draft = d;
            // 需要行情但行情整体失败 → 该条失败（不猜名称/类型）
            if draft.need_symbol.is_some() {
                if let Some(msg) = &quote_error {
                    results.push(json!({
                        "code": draft.code, "ok": false,
                        "error": format!("缺名称或类型，且行情未能补齐：{msg}"),
                    }));
                    continue;
                }
                let sym = draft.need_symbol.clone().unwrap_or_default();
                let usable = payload
                    .as_ref()
                    .and_then(|p| p.quotes.iter().find(|r| r.symbol == sym))
                    .filter(|r| r.status == QuoteStatus::Ok);
                if draft.name.is_empty() {
                    match usable.and_then(|r| r.name.clone()).filter(|n| !n.trim().is_empty()) {
                        Some(n) => {
                            draft.name = n;
                            sources.insert("name".into(), json!("quote"));
                        }
                        None => {
                            results.push(json!({
                                "code": draft.code, "ok": false,
                                "error": "缺名称，行情里也没读到该标的的名称——向用户确认名称后再记，不要凭记忆或代码猜",
                            }));
                            continue;
                        }
                    }
                }
                if draft.kind.is_none() {
                    match usable.and_then(kind_from_quote) {
                        Some(k) => {
                            draft.kind = Some(k);
                            sources.insert("kind".into(), json!("quote"));
                        }
                        None => {
                            results.push(json!({
                                "code": draft.code, "ok": false,
                                "error": "缺类型，行情也未能给出该标的的类型——请向用户确认是股票 / ETF / 可转债（类型决定涨跌停比例与转债类判定）",
                            }));
                            continue;
                        }
                    }
                }
            }
            let kind = match draft.kind {
                Some(k) => k,
                None => {
                    results.push(json!({
                        "code": draft.code, "ok": false,
                        "error": "缺类型，且无现值可继承——向用户确认标的类型后再记",
                    }));
                    continue;
                }
            };
            let req = NewWatchlist {
                code: draft.code.clone(),
                name: draft.name.clone(),
                mkt: draft.mkt.clone(),
                kind,
                limit_pct: draft.limit_pct,
                sector: draft.sector.clone(),
                note: draft.note.clone(),
            };
            let s = crate::lock(&self.deps.store);
            let row = match s.add_watchlist(&req, &now) {
                Ok(r) => r,
                Err(e) => {
                    results.push(json!({
                        "code": draft.code, "ok": false, "error": watchlist_err(e),
                    }));
                    continue;
                }
            };
            let held = held_set.contains(&row.code);
            let mut item_note = String::new();
            if !sources.is_empty() {
                item_note.push_str("name/kind 由行情数据补齐（见 sources），向用户说明该来源。");
            }
            if row.limit_pct.is_none() {
                item_note.push_str(
                    " 涨跌停比例未配置，判定按板块推断；推不出的类型（如 ETF）不参与涨跌停判定，如实说明。",
                );
            }
            if held {
                item_note.push_str(" 该标的已在持仓中，预警按持仓形态判定，这条自选只作观察备注载体。");
            }
            results.push(json!({
                "code": row.code,
                "ok": true,
                "created": draft.created,
                "merged": draft.merged,
                "sources": Value::Object(sources),
                "watchlist": row_with_held(&row, held),
                "note": item_note,
            }));
            ok_count += 1;
        }

        let failed = results.len() - ok_count;
        let added = results
            .iter()
            .filter(|r| r["ok"] == json!(true) && r["created"] == json!(true))
            .count();
        let updated = ok_count - added;
        let total = results.len();
        let mut note = if total == 1 && failed == 0 {
            let first = &results[0]["watchlist"];
            let mut single = format!(
                "已{}自选：{}（{}）。向用户宣读整行（代码/名称/市场/类型/涨跌停比例/行业/备注）。",
                if results[0]["created"] == json!(true) { "记入" } else { "更新" },
                first["name"].as_str().unwrap_or_default(),
                first["code"].as_str().unwrap_or_default(),
            );
            if results[0]["created"] != json!(true) {
                single.push_str("未提供的字段保留原值（见 merged），没有被动过。");
            }
            single
        } else if failed == 0 {
            format!("已批量处理 {total} 条（新记入 {added}，更新 {updated}）。逐行向用户宣读。")
        } else if ok_count == 0 {
            format!("本批 {total} 条全部未写入——逐条看 results 里的 error，纠正后再记或向用户说明")
        } else {
            format!(
                "本批 {total} 条：写入 {ok_count}（新记入 {added}，更新 {updated}），失败 {failed}——\
                 逐条独立不连坐，向用户分别说明成功行与失败原因，别只报成功数"
            )
        };
        if ok_count > 0 {
            note.push_str(
                " 写入成功的标的自下一轮行情起进入预警范围（观察形态：只盯涨跌停/放量/转债强赎与\
                 临近到期，不盯成本与止盈止损）。",
            );
        }
        Ok(ok_json(&json!({
            "results": results,
            "count": results.len(),
            "added": added,
            "updated": updated,
            "failed": failed,
            "note": note,
        })))
    }
}

pub struct RemoveWatchlistTool {
    pub deps: Arc<AgentDeps>,
}

#[async_trait]
impl Tool for RemoveWatchlistTool {
    fn name(&self) -> &str {
        "remove_watchlist"
    }

    fn description(&self) -> &str {
        concat!(
            "把标的从自选观察清单移除，**支持批量**。参数：一只给 code，多只给 codes 数组",
            "（一次最多 20 条，超出会拒绝并要求分批）；两者二选一。代码可带 sh/sz 前缀。",
            "**对话内两步确认**：调用前先向用户复述将被移除的**全部**行（代码/名称/市场/类型/",
            "行业/备注，取自 get_watchlist 现值）与后果，得到一次明确同意即覆盖整批；",
            "用户只点名其中几只时就只删那几只，不要顺手清掉没被点名的行。",
            "语义：这些标的此后不再产生预警；历史预警、建议留档、持仓、现金、交易流水一律不动，",
            "重新记入即恢复监控。返回 results 逐条回执，不在清单里的标的那条失败、其余照删；",
            "同一代码重复给会去重，只算一条。",
        )
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "code": { "type": "string", "description": "要移出自选的单只代码（6 位数字，可带 sh/sz 前缀）。与 codes 二选一" },
                "codes": {
                    "type": "array",
                    "description": "批量形态：要移除的代码列表（一次最多 20 条，逐条独立回执）",
                    "maxItems": MAX_ITEMS,
                    "items": { "type": "string" }
                }
            }
        })
    }

    fn requires_confirmation(&self) -> bool {
        // ADR-0025 D2：软门禁 + 两步确认纪律句（与 remove_holding 同形态，批量下一次确认覆盖整批）
        false
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        let list = match normalize_codes(&args) {
            Ok(v) => v,
            Err(msg) => return Ok(ToolResult::error(msg)),
        };
        let mut results: Vec<Value> = Vec::with_capacity(list.len());
        let mut removed_count = 0usize;
        for raw in list {
            let raw = raw.trim().to_string();
            if raw.is_empty() {
                results.push(json!({
                    "code": raw, "ok": false, "error": "空代码——需要 code（6 位数字，可带 sh/sz 前缀）",
                }));
                continue;
            }
            let (code, _, bj) = parse_code(&raw);
            if bj || !code_is_well_formed(&code) {
                results.push(json!({
                    "code": raw, "ok": false,
                    "error": "代码要 6 位数字（可带 sh/sz 前缀），北交所标的本就不在自选观察范围内",
                }));
                continue;
            }
            let s = crate::lock(&self.deps.store);
            match s.remove_watchlist(&code) {
                Ok(Some(row)) => {
                    results.push(json!({ "code": code, "ok": true, "removed": row }));
                    removed_count += 1;
                }
                Ok(None) => results.push(json!({
                    "code": code, "ok": false,
                    "error": format!("自选里没有 {code}（get_watchlist 可查当前自选清单）"),
                })),
                Err(e) => results.push(json!({
                    "code": code, "ok": false, "error": watchlist_err(e),
                })),
            }
        }
        let failed = results.len() - removed_count;
        let total = results.len();
        let mut note = if total == 1 && failed == 0 {
            "已移出自选。向用户宣读被移除的行。".to_string()
        } else if failed == 0 {
            format!("已批量移除 {removed_count} 条。逐行向用户宣读被移除的行。")
        } else if removed_count == 0 {
            format!("本批 {total} 条一条都没删掉——逐条看 results 里的 error，向用户如实说明")
        } else {
            format!(
                "本批 {total} 条：移除 {removed_count}，未删成 {failed}（含不在清单里的）——逐条独立不连坐，\
                 向用户分别说明，别只报成功数"
            )
        };
        if removed_count > 0 {
            note.push_str(
                " 说明后果：这些标的此后不再产生预警；历史预警与建议留档保留不动，持仓、现金、交易流水\
                 三不动；重新记入即恢复监控。",
            );
        }
        Ok(ok_json(&json!({
            "results": results,
            "count": results.len(),
            "removed": removed_count,
            "failed": failed,
            "note": note,
        })))
    }
}

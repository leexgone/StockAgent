//! 契约测试（P4-T5，验收「样例响应过 schema 校验」）：
//!
//! 1. `docs/api/openapi.json` 与代码生成的 `openapi_json()` 逐字节一致——
//!    契约文档永不手改，改结构体/标注后必须再生成；
//! 2. seeded 测试服务全端点的**实时响应**过其声明的响应 schema（jsonschema，
//!    draft 2020-12，$ref 解析自 components.schemas）；
//! 3. `fixtures/api/` 的**提交样例**同样过 schema 校验（样例永不腐烂，
//!    前端移植时可直接当 mock 数据用）。
//!
//! 工件再生成：
//! ```powershell
//! cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json   # 契约文档
//! $env:ZIMU_REGEN_API_SAMPLES='1'; cargo test -p zimu-server --test contract  # 响应样例
//! ```
//!
//! 全部离线：FakeApi 注入行情（tests/common），真实 HTTP 打本机回环临时端口。

mod common;

use std::path::{Path, PathBuf};

use common::*;
use serde_json::{json, Value};
use zimu_market::error::MarketError;
use zimu_market::models::*;
use zimu_store::{EquitySnapshotRow, NewAdvice, NewAlert, NewWatchlist};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn samples_dir() -> PathBuf {
    repo_root().join("fixtures/api")
}

fn regen_samples() -> bool {
    std::env::var("ZIMU_REGEN_API_SAMPLES").is_ok()
}

fn load_doc() -> Value {
    let p = repo_root().join("docs/api/openapi.json");
    let raw = std::fs::read_to_string(&p).unwrap_or_else(|e| {
        panic!(
            "读取 {} 失败：{e}；先跑 cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json",
            p.display()
        )
    });
    serde_json::from_str(&raw).expect("openapi.json 是合法 JSON")
}

// ============================================================================
// schema 校验装置（jsonschema，draft 2020-12）
// ============================================================================

/// JSON Pointer 段转义（路径段里有 `/` 与 `{}`）
fn esc(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

/// `#/components/schemas/X` → `#/$defs/X`：jsonschema crate 按根文档解析内部
/// $ref，把 OpenAPI 的 components.schemas 挂成 $defs 即可全文档解析。
fn rewrite_refs(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                if let Some(name) = r.strip_prefix("#/components/schemas/") {
                    map.insert("$ref".into(), Value::String(format!("#/$defs/{name}")));
                }
            }
            for val in map.values_mut() {
                rewrite_refs(val);
            }
        }
        Value::Array(arr) => {
            for val in arr {
                rewrite_refs(val);
            }
        }
        _ => {}
    }
}

/// 以「schema + 全文档 components.schemas 作 $defs」建校验器
fn schema_validator(doc: &Value, mut schema: Value) -> jsonschema::Validator {
    let mut defs = doc
        .pointer("/components/schemas")
        .expect("契约文档必须有 components.schemas")
        .clone();
    rewrite_refs(&mut defs);
    rewrite_refs(&mut schema);
    let obj = schema.as_object_mut().expect("响应 schema 是对象");
    obj.insert("$defs".into(), defs);
    obj.insert(
        "$schema".into(),
        json!("https://json-schema.org/draft/2020-12/schema"),
    );
    jsonschema::validator_for(&schema).expect("schema 可编译")
}

/// 取文档里某端点某状态码声明的 application/json 响应 schema 建校验器
fn response_validator(doc: &Value, method: &str, path: &str, status: u16) -> jsonschema::Validator {
    let ptr = format!(
        "/paths/{}/{method}/responses/{status}/content/application~1json/schema",
        esc(path)
    );
    let schema = doc
        .pointer(&ptr)
        .unwrap_or_else(|| panic!("契约文档缺响应 schema：{ptr}"))
        .clone();
    schema_validator(doc, schema)
}

fn validate(label: &str, v: &jsonschema::Validator, body: &Value) {
    let errors: Vec<String> = v.iter_errors(body).map(|e| e.to_string()).collect();
    assert!(
        errors.is_empty(),
        "{label} 未过 schema 校验（{} 处）：\n{}",
        errors.len(),
        errors.join("\n")
    );
}

/// 实时响应过 schema；样例同步：regen 模式写 `fixtures/api/<name>.json`，
/// 常规模式校验已提交样例（样例与实时响应过同一个校验器）。
fn check(doc: &Value, name: &str, method: &str, path: &str, status: u16, body: &Value) {
    let v = response_validator(doc, method, path, status);
    validate(&format!("实时响应 {name}"), &v, body);
    let file = samples_dir().join(format!("{name}.json"));
    if regen_samples() {
        std::fs::create_dir_all(samples_dir()).expect("建 fixtures/api 目录");
        let pretty = serde_json::to_string_pretty(body).expect("响应可序列化") + "\n";
        std::fs::write(&file, pretty).expect("写样例文件");
    } else {
        let raw = std::fs::read_to_string(&file).unwrap_or_else(|e| {
            panic!(
                "样例 {} 缺失：{e}；先跑 ZIMU_REGEN_API_SAMPLES=1 cargo test -p zimu-server --test contract",
                file.display()
            )
        });
        let sample: Value = serde_json::from_str(&raw).expect("样例是合法 JSON");
        validate(&format!("样例 {name}"), &v, &sample);
    }
}

async fn get(http: &reqwest::Client, base: &str, path: &str) -> (u16, Value) {
    let r = http.get(format!("{base}{path}")).send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json::<Value>().await.unwrap())
}

async fn post(http: &reqwest::Client, base: &str, path: &str, body: Value) -> (u16, Value) {
    let r = http.post(format!("{base}{path}")).json(&body).send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json::<Value>().await.unwrap())
}

async fn put(http: &reqwest::Client, base: &str, path: &str, body: Value) -> (u16, Value) {
    let r = http.put(format!("{base}{path}")).json(&body).send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json::<Value>().await.unwrap())
}

async fn delete(http: &reqwest::Client, base: &str, path: &str) -> (u16, Value) {
    let r = http.delete(format!("{base}{path}")).send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json::<Value>().await.unwrap())
}

// ============================================================================
// 1. 契约文档新鲜度
// ============================================================================

#[test]
fn checked_in_openapi_json_is_up_to_date() {
    let expected = zimu_server::openapi::openapi_json();
    let p = repo_root().join("docs/api/openapi.json");
    let actual = std::fs::read_to_string(&p).unwrap_or_else(|e| {
        panic!("读取 {} 失败：{e}", p.display())
    });
    assert_eq!(
        actual, expected,
        "docs/api/openapi.json 与代码不一致：改契约后跑 \
         cargo test -p zimu-server --lib -- --ignored regenerate_openapi_json"
    );
}

// ============================================================================
// 2+3. 全端点实时响应 + 提交样例过 schema
// ============================================================================

#[tokio::test]
async fn live_responses_and_samples_pass_schema() {
    let doc = load_doc();
    let fake = FakeApi::new();
    let today = today();
    fake.set_quote(Ok(qpayload(vec![
        qrow("sh600519", "stock", Some(1437.0), Some(1421.0), QuoteStatus::Ok, Some(&today)),
        qrow("sh510300", "etf", Some(4.1), Some(4.05), QuoteStatus::Ok, Some(&today)),
        qrow("sz128136", "cb", None, None, QuoteStatus::NoData, None),
    ])));
    fake.set_kline(Ok(kline_payload("sh600519", "stock", 1421.0, &today)));
    fake.set_cb(Ok(cb_list_payload()));
    fake.set_calendar(Ok(calendar_payload(&today)));
    fake.set_health(Ok(SidecarHealth {
        ok: true,
        version: Some("0.1.0".into()),
        rest: Default::default(),
    }));
    // alerts 面样例种子（P4-T7）：1 条待处理预警 + 1 行当日快照。
    // 快照数字 = 种子组合 recalc agg 原值（样例可直接当前端 mock）
    let store = seed();
    store
        .insert_alert(&NewAlert {
            ts: format!("{today} 10:30"),
            code: "600519".into(),
            name: "贵州茅台".into(),
            alert_type: "跌破成本".into(),
            level: "down".into(),
            text: "现价 1,437.00 低于成本 1,500.39，浮亏 -4.22%".into(),
        })
        .unwrap();
    let agg = store.portfolio().unwrap().agg;
    store
        .upsert_equity_snapshot(&EquitySnapshotRow::from_agg(
            &today,
            &format!("{today} 15:05"),
            &agg,
        ))
        .unwrap();
    // advice / push_log 样例种子（P5-T2）：1 条已回填文案的留档 + 1 条复盘受理留痕。
    // dims 为 03 §10 固定四维 [{k,s,t}]；数字列写入后不经模型转写（ADR-0007）
    let adv_id = store
        .insert_advice(&NewAdvice {
            code: "600519".into(),
            action: "持有".into(),
            score: 62.0,
            conf: 55.0,
            target_lo: Some(1580.0),
            target_hi: Some(1720.0),
            stop: Some(1420.0),
            position: "当前 34.4% → 建议 30%".into(),
            dims: serde_json::json!([
                {"k": "技术", "s": 66.0, "t": "20 日线上行，量能温和"},
                {"k": "基本面", "s": 70.0, "t": "业绩与现金流稳健"},
                {"k": "资金", "s": 55.0, "t": "北向资金持平"},
                {"k": "消息", "s": 58.0, "t": "无重大公告"}
            ]),
            discipline_refs: serde_json::json!([
                {"rule": "single_stock", "label": "单票仓位参考线", "value": 34.4, "threshold": 25.0, "text": "当前 34.4% 已越 25% 单票参考线：建议锚为上限，是否执行由你拍板"}
            ]),
            data_version: format!("adv-v1|k=none|q={today} 10:30"),
            generated_at: format!("{today} 10:35"),
        })
        .unwrap();
    store
        .finalize_advice(
            adv_id,
            "估值与趋势都在舒适区，维持持有；跌破止损 1420.00 再谈减仓。",
            &["白酒需求波动可能压制估值".to_string()],
        )
        .unwrap();
    store
        .insert_push_log(
            &format!("{today} 15:05"),
            "agent",
            "post_market_review",
            true,
            "复盘已注入 agent 会话（契约样例种子）",
        )
        .unwrap();
    // watchlist 样例种子（P5-T2，B13）：一条观察标的（非持仓）
    store
        .add_watchlist(
            &NewWatchlist {
                code: "002415".into(),
                name: "海康威视".into(),
                mkt: "SZ".into(),
                kind: zimu_domain::Kind::Stock,
                limit_pct: Some(10),
                sector: "电子".into(),
                note: "观察：AI 视觉商业化".into(),
            },
            "2026-10-28 09:30",
        )
        .unwrap();
    // chat 档案种子（T3/ADR-0011）：一轮 user → tool（展示快照）→ assistant 升序。
    // 内容全确定性（固定 ts/文本），样例永不腐烂；tool_json 的 arguments 与
    // recorder 落库形态一致（原始 JSON 串，前端 chatHydrate 解析）。
    store
        .append_chat_message("web", "user", "茅台现在什么价", None, "2026-11-07 10:30")
        .unwrap();
    let tool_json = json!({
        "name": "get_quote",
        "arguments": json!({"codes": ["sh600519"]}).to_string(),
        "result": json!({
            "sh600519": {"name": "贵州茅台", "price": 1437.0, "change_pct": 1.13, "status": "ok"},
            "errors": []
        })
        .to_string(),
        "is_error": false,
    })
    .to_string();
    store
        .append_chat_message("web", "tool", "", Some(&tool_json), "2026-11-07 10:30")
        .unwrap();
    store
        .append_chat_message(
            "web",
            "assistant",
            "结论：现价 1437.00（+1.13%），维持持有。",
            None,
            "2026-11-07 10:31",
        )
        .unwrap();
    // 通道绑定种子（T5）：一条已绑定私聊，列表样例有真实形态
    store
        .bind_channel("qq", "private:SEED", "private", "契约种子", "2026-11-07 09:00")
        .unwrap();
    // 微信绑定种子（ADR-0017）：channel 词汇向前兼容（无 CHECK），
    // chat_id = private:{ilink_user_id} 形态（微信仅 1:1）
    store
        .bind_channel("wechat", "private:WXSEED", "private", "微信契约种子", "2026-11-17 09:00")
        .unwrap();
    // 微信推送留痕种子：ts 早于今日 15:05（push_logs ts DESC，b[0] 仍是
    // agent 的 post_market_review——下方断言不动）
    store
        .insert_push_log(
            &format!("{today} 10:00"),
            "wechat",
            "alert_push",
            true,
            "预警 600519 stop_loss → private:WXSEED：已送达（契约样例种子）",
        )
        .unwrap();
    // 待绑定观察种子（ADR-0017 D3 补记）：一条 wechat 未绑定来消息尝试
    let pending = zimu_server::pending_bindings::PendingBindings::default();
    pending.record("wechat", "private:WXPENDING", "你好（待绑定样例）");
    let base = spawn_api_with_pending(fake.clone(), store, pending).await;
    let http = reqwest::Client::new();

    // ---- holdings 面（P4-T1）----
    let (s, b) = get(&http, &base, "/api/holdings").await;
    assert_eq!(s, 200);
    check(&doc, "holdings", "get", "/api/holdings", 200, &b);

    // 空 patch = 读当前账户（缺失字段保持原值语义）
    let (s, b) = post(&http, &base, "/api/account", json!({})).await;
    assert_eq!(s, 200);
    check(&doc, "account", "post", "/api/account", 200, &b);

    // ---- market 面（P4-T4）：refresh 回写后 600519 有 prev=1421 / limit_pct=10 ----
    let (s, b) = post(&http, &base, "/api/market/refresh", json!(null)).await;
    assert_eq!(s, 200);
    check(&doc, "refresh", "post", "/api/market/refresh", 200, &b);

    // 422：委托价 1600 > limit_up 1563.10（1421×1.1，03 §2 整数单元 half-up）
    let (s, b) = post(
        &http,
        &base,
        "/api/holdings/trade",
        json!({"code": "600519", "side": "buy", "qty": 100, "price": 1600.0}),
    )
    .await;
    assert_eq!(s, 422);
    assert_eq!(b["error"], json!("out_of_limit_range"));
    check(&doc, "error_out_of_limit", "post", "/api/holdings/trade", 422, &b);

    // 404：卖出未持有标的
    let (s, b) = post(
        &http,
        &base,
        "/api/holdings/trade",
        json!({"code": "600000", "side": "sell", "qty": 100, "price": 10.0}),
    )
    .await;
    assert_eq!(s, 404);
    check(&doc, "error_no_holding", "post", "/api/holdings/trade", 404, &b);

    // 201：加仓已持有 ETF（无 limit_pct 配置 → 跳过区间拦截）
    let (s, b) = post(
        &http,
        &base,
        "/api/holdings/trade",
        json!({"code": "510300", "side": "buy", "qty": 1000, "price": 4.1, "note": "契约样例：加仓"}),
    )
    .await;
    assert_eq!(s, 201);
    check(&doc, "trade_receipt", "post", "/api/holdings/trade", 201, &b);

    let (s, b) = get(&http, &base, "/api/trades?limit=50").await;
    assert_eq!(s, 200);
    check(&doc, "trades", "get", "/api/trades", 200, &b);

    let (s, b) = get(&http, &base, "/api/market/status").await;
    assert_eq!(s, 200);
    check(&doc, "market_status", "get", "/api/market/status", 200, &b);

    let (s, b) = get(&http, &base, "/api/market/quote?codes=sh600519,sh510300,sz128136").await;
    assert_eq!(s, 200);
    check(&doc, "quote", "get", "/api/market/quote", 200, &b);

    // with_today=true：日线尾部=昨天 + 实时行 ok → 合成当日 bar（04 附录 B）
    let (s, b) = get(&http, &base, "/api/market/kline/sh600519?with_today=true").await;
    assert_eq!(s, 200);
    assert_eq!(b["today_synthesized"], json!(true));
    check(&doc, "kline", "get", "/api/market/kline/{symbol}", 200, &b);

    let (s, b) = get(&http, &base, "/api/market/cb_list").await;
    assert_eq!(s, 200);
    check(&doc, "cb_list", "get", "/api/market/cb_list", 200, &b);

    let (s, b) = get(&http, &base, "/api/market/calendar").await;
    assert_eq!(s, 200);
    check(&doc, "calendar", "get", "/api/market/calendar", 200, &b);

    // ---- alerts 面（P4-T7）：读取 / 归档 / 净值快照 ----
    let (s, b) = get(&http, &base, "/api/alerts?limit=50").await;
    assert_eq!(s, 200);
    check(&doc, "alerts", "get", "/api/alerts", 200, &b);

    let (s, b) = post(&http, &base, "/api/alerts/1/done", json!(null)).await;
    assert_eq!(s, 200);
    assert_eq!(b["done"], json!(true));
    check(&doc, "alert_done", "post", "/api/alerts/{id}/done", 200, &b);

    let (s, b) = get(&http, &base, "/api/equity_snapshots?limit=120").await;
    assert_eq!(s, 200);
    check(&doc, "equity_snapshots", "get", "/api/equity_snapshots", 200, &b);

    // ---- advice / push_log 面（P5-T2 读端点）----
    let (s, b) = get(&http, &base, "/api/advice?limit=50").await;
    assert_eq!(s, 200);
    assert_eq!(b[0]["code"], json!("600519"));
    assert_eq!(b[0]["reason"], json!("估值与趋势都在舒适区，维持持有；跌破止损 1420.00 再谈减仓。"));
    check(&doc, "advice", "get", "/api/advice", 200, &b);

    // code 过滤：命中与未命中
    let (s, b) = get(&http, &base, "/api/advice?code=600519").await;
    assert_eq!(s, 200);
    assert_eq!(b.as_array().unwrap().len(), 1);
    let (s, b) = get(&http, &base, "/api/advice?code=000001").await;
    assert_eq!(s, 200);
    assert_eq!(b, json!([]));

    let (s, b) = get(&http, &base, "/api/push_logs?limit=50").await;
    assert_eq!(s, 200);
    assert_eq!(b[0]["kind"], json!("post_market_review"));
    check(&doc, "push_logs", "get", "/api/push_logs", 200, &b);

    // ---- watchlist 面（P5-T2，B13 定稿）：CRUD + 错误契约 ----
    let (s, b) = get(&http, &base, "/api/watchlist").await;
    assert_eq!(s, 200);
    assert_eq!(b[0]["code"], json!("002415"));
    check(&doc, "watchlist", "get", "/api/watchlist", 200, &b);

    // upsert：新增 601899（样例）
    let (s, b) = post(
        &http,
        &base,
        "/api/watchlist",
        json!({"code": "601899", "name": "紫金矿业", "mkt": "SH", "kind": "stock",
               "limit_pct": 10, "sector": "有色金属", "note": "与现有有色仓位重叠"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["code"], json!("601899"));
    check(&doc, "watchlist_add", "post", "/api/watchlist", 200, &b);

    let (s, b) = delete(&http, &base, "/api/watchlist/601899").await;
    assert_eq!(s, 200);
    assert_eq!(b["note"], json!("与现有有色仓位重叠"));
    check(&doc, "watchlist_removed", "delete", "/api/watchlist/{code}", 200, &b);

    // 404：移除不存在的自选
    let (s, b) = delete(&http, &base, "/api/watchlist/999999").await;
    assert_eq!(s, 404);
    assert_eq!(b["error"], json!("no_watchlist_item"));
    check(&doc, "error_no_watchlist_item", "delete", "/api/watchlist/{code}", 404, &b);

    // 400：市场码非法（B7 显式 mkt，不按代码猜）。BJ 自 ADR-0027 起是合法市场，
    // 非法样本改用港股
    let (s, b) = post(
        &http,
        &base,
        "/api/watchlist",
        json!({"code": "000001", "name": "测试", "mkt": "HK", "kind": "stock"}),
    )
    .await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], json!("bad_input"));

    // 200：北交所入自选（ADR-0027 / schema v6 放宽 mkt CHECK 到 SH|SZ|BJ）
    let (s, b) = post(
        &http,
        &base,
        "/api/watchlist",
        json!({"code": "920953", "name": "国子软件", "mkt": "BJ", "kind": "stock",
               "limit_pct": 30, "note": "北交所观察"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["mkt"], json!("BJ"));
    assert_eq!(b["limit_pct"], json!(30));
    check(&doc, "watchlist_add", "post", "/api/watchlist", 200, &b);
    let (s, _) = delete(&http, &base, "/api/watchlist/920953").await;
    assert_eq!(s, 200, "BJ 行可正常移除（同一 CRUD 面）");

    // ---- 持仓直接维护面（ADR-0009 / 03 §13：快照校正）----
    // upsert 新建：奇零股 150（lot 校验只约束委托路径）；响应 = 维护后组合全景
    let (s, b) = put(
        &http,
        &base,
        "/api/holdings/601899",
        json!({"name": "紫金矿业", "mkt": "SH", "kind": "stock", "sector": "有色金属",
               "shares": 150, "cost": 17.35, "limit_pct": 10, "note": "初始化映射（券商存量）"}),
    )
    .await;
    assert_eq!(s, 200);
    let row = b["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["code"] == "601899")
        .expect("601899 已写入持仓");
    assert_eq!(row["shares"], json!(150));
    check(&doc, "holding_upsert", "put", "/api/holdings/{code}", 200, &b);

    // 校正：改数量/成本（limit_pct 缺省 = 保留原值；不动现金/trades 的断言在 zimu-store 单测）
    let (s, b) = put(
        &http,
        &base,
        "/api/holdings/601899",
        json!({"name": "紫金矿业", "mkt": "SH", "kind": "stock", "sector": "有色金属",
               "shares": 300, "cost": 16.8}),
    )
    .await;
    assert_eq!(s, 200);
    let row = b["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["code"] == "601899")
        .unwrap();
    assert_eq!(row["shares"], json!(300));
    assert_eq!(row["limit_pct"], json!(10), "limit_pct 缺省保留原值");

    // 维护留痕：create + update 两条，最新在前
    let (s, b) = get(&http, &base, "/api/holding_edits?limit=50").await;
    assert_eq!(s, 200);
    assert_eq!(b.as_array().unwrap().len(), 2);
    assert_eq!(b[0]["op"], json!("update"));
    assert_eq!(b[0]["before"]["shares"], json!(150));
    assert_eq!(b[0]["after"]["shares"], json!(300));
    assert_eq!(b[1]["op"], json!("create"));
    assert!(b[1]["before"].is_null());
    check(&doc, "holding_edits", "get", "/api/holding_edits", 200, &b);

    // 删除：响应 = 删除后组合全景（trades 历史保留的断言在 zimu-store 单测）
    let (s, b) = delete(&http, &base, "/api/holdings/601899").await;
    assert_eq!(s, 200);
    assert!(b["holdings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|h| h["code"] != "601899"));
    check(&doc, "holding_deleted", "delete", "/api/holdings/{code}", 200, &b);

    // 404：删除不存在的持仓（与交易卖出同款错误码 no_holding）
    let (s, b) = delete(&http, &base, "/api/holdings/999999").await;
    assert_eq!(s, 404);
    assert_eq!(b["error"], json!("no_holding"));

    // 400：代码非 6 位数字
    let (s, b) = put(
        &http,
        &base,
        "/api/holdings/60051",
        json!({"name": "测试", "mkt": "SH", "kind": "stock", "shares": 100, "cost": 10.0}),
    )
    .await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], json!("bad_input"));

    // ---- 错误契约 ----
    // 归档不存在的预警 → 404 no_alert
    let (s, b) = post(&http, &base, "/api/alerts/999/done", json!(null)).await;
    assert_eq!(s, 404);
    assert_eq!(b["error"], json!("no_alert"));
    check(&doc, "error_no_alert", "post", "/api/alerts/{id}/done", 404, &b);

    let (s, b) = get(&http, &base, "/api/market/quote?codes=").await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], json!("bad_params"));
    check(&doc, "error_bad_params", "get", "/api/market/quote", 400, &b);

    // sidecar 挂了：quote 503 / refresh 503（降级信号，04 附录 B 三分类）
    fake.set_quote(Err(MarketError::Unavailable("契约测试：模拟 sidecar 停止".into())));
    let (s, b) = get(&http, &base, "/api/market/quote?codes=sh600519").await;
    assert_eq!(s, 503);
    assert_eq!(b["error"], json!("market_unavailable"));
    check(&doc, "error_market_unavailable", "get", "/api/market/quote", 503, &b);
    let (s, b) = post(&http, &base, "/api/market/refresh", json!(null)).await;
    assert_eq!(s, 503);
    validate(
        "实时响应 refresh 503",
        &response_validator(&doc, "post", "/api/market/refresh", 503),
        &b,
    );

    // ---- Web 会话档案（T3）：读取 → 重置 → 读空 的完整生命周期 ----
    let (s, b) = get(&http, &base, "/api/chat/history").await;
    assert_eq!(s, 200);
    assert_eq!(b["messages"].as_array().unwrap().len(), 3);
    assert_eq!(b["has_more"], json!(false));
    check(&doc, "chat_history", "get", "/api/chat/history", 200, &b);

    // 问答推送（P7-T8）：契约服务器未装配通道闭包（空 vec）→ ok=false 如实
    let (s, b) = post(&http, &base, "/api/chat/push_last", json!(null)).await;
    assert_eq!(s, 200);
    assert_eq!(b["ok"], json!(false));
    assert!(b["detail"].as_str().unwrap().contains("未启用任何 IM 通道"));
    check(&doc, "chat_push_last", "post", "/api/chat/push_last", 200, &b);

    let (s, b) = post(&http, &base, "/api/chat/reset", json!(null)).await;
    assert_eq!(s, 200);
    assert_eq!(b["cleared"], json!(3));
    // 契约服务器的缺省钩子恒报离线（common::no_reset_hook）——档案照常清
    assert_eq!(b["agent_signaled"], json!(false));
    check(&doc, "chat_reset", "post", "/api/chat/reset", 200, &b);

    let (s, b) = get(&http, &base, "/api/chat/history").await;
    assert_eq!(s, 200);
    assert!(b["messages"].as_array().unwrap().is_empty(), "reset 后档案为空");

    // reset 后无 assistant 消息 → push_last 400 bad_input（如实拒绝）
    let (s, b) = post(&http, &base, "/api/chat/push_last", json!(null)).await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], json!("bad_input"));
    validate(
        "实时响应 push_last 400",
        &response_validator(&doc, "post", "/api/chat/push_last", 400),
        &b,
    );

    // ---- 通道绑定（T5/拍板⑤）：列表 → 绑定 → 非法 kind → 解绑 → 幂等 404 ----
    let (s, b) = get(&http, &base, "/api/channel_bindings").await;
    assert_eq!(s, 200);
    assert_eq!(b.as_array().unwrap().len(), 2, "qq + wechat 种子绑定可见");
    check(&doc, "channel_bindings", "get", "/api/channel_bindings", 200, &b);

    let (s, b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "qq", "chat_id": "group:NEW", "kind": "group", "label": "家庭群"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["active"], json!(true));
    check(&doc, "channel_binding_row", "post", "/api/channel_bindings", 200, &b);

    let (s, b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "qq", "chat_id": "x", "kind": "channel", "label": ""}),
    )
    .await;
    assert_eq!(s, 400);
    assert_eq!(b["error"], json!("bad_input"));
    check(&doc, "error_bad_binding", "post", "/api/channel_bindings", 400, &b);

    let (s, b) = delete(&http, &base, "/api/channel_bindings/qq/private:SEED").await;
    assert_eq!(s, 200);
    assert_eq!(b["unbound"], json!(true));
    check(&doc, "channel_unbound", "delete", "/api/channel_bindings/{channel}/{chat_id}", 200, &b);

    // 解绑幂等：二次删除未命中 → 404（留痕行还在，active=0）
    let (s, b) = delete(&http, &base, "/api/channel_bindings/qq/private:SEED").await;
    assert_eq!(s, 404);
    assert_eq!(b["error"], json!("no_binding"));
    check(&doc, "error_no_binding", "delete", "/api/channel_bindings/{channel}/{chat_id}", 404, &b);

    // ---- 微信绑定回环（ADR-0017）：端点零改动消费 wechat 词汇，kind 恒 private ----
    let (s, b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "wechat", "chat_id": "private:WXNEW", "kind": "private", "label": "微信回环"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["channel"], json!("wechat"));
    assert_eq!(b["active"], json!(true));
    check(&doc, "channel_binding_wechat", "post", "/api/channel_bindings", 200, &b);

    // channel 过滤：只回微信行（WXSEED + WXNEW），不串 qq
    let (s, b) = get(&http, &base, "/api/channel_bindings?channel=wechat").await;
    assert_eq!(s, 200);
    let rows = b.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["channel"] == json!("wechat")));

    // 解绑 + 幂等 404（chat_id 含 private: 前缀的 path 参数回环）
    let (s, b) = delete(&http, &base, "/api/channel_bindings/wechat/private:WXNEW").await;
    assert_eq!(s, 200);
    assert_eq!(b["unbound"], json!(true));
    let (s, b) = delete(&http, &base, "/api/channel_bindings/wechat/private:WXNEW").await;
    assert_eq!(s, 404);
    assert_eq!(b["error"], json!("no_binding"));

    // ---- 飞书绑定回环（ADR-0033 D2）：通道词汇表零改动即消费新通道 ----
    // 本批接入的**契约面证据**：channel 列是自由字符串（v4 建表无 CHECK）、四个端点
    // 无一处平台特判，故新增通道不需要迁移也不需要新端点——这里跑一次完整回环，
    // 免得"应该兼容"停留在推断。chat_id 用飞书真实形态 `user:{open_id}`（robit
    // inbound_map.rs:82-91），它同时是出站寻址协议（前缀定 receive_id_type）。
    let (s, b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "feishu", "chat_id": "user:ou_feishu_owner", "kind": "private", "label": "飞书回环"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(b["channel"], json!("feishu"));
    assert_eq!(b["active"], json!(true));

    // channel 过滤按通道隔离（feishu 行不与 qq/wechat 串台）
    let (s, b) = get(&http, &base, "/api/channel_bindings?channel=feishu").await;
    assert_eq!(s, 200);
    assert_eq!(b.as_array().unwrap().len(), 1);
    assert_eq!(b[0]["chat_id"], json!("user:ou_feishu_owner"));
    assert_eq!(b[0]["kind"], json!("private"));

    // 群聊键**存得下**（后端不拒，kind 只校验 private/group）：D6 的「首发不放行」
    // 是界面与流程闸门，不是 API 特判——改判 `07` C26 时后端零改动。
    let (s, _b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "feishu", "chat_id": "chat:oc_feishu_group", "kind": "group", "label": "群聊形态可存"}),
    )
    .await;
    assert_eq!(s, 200, "feishu+group 不拒（词汇向前兼容，ADR-0017 D5）");

    // 解绑两行（不留残余给后续断言）
    for id in ["user:ou_feishu_owner", "chat:oc_feishu_group"] {
        let path = "/api/channel_bindings/feishu/".to_string() + id;
        let (s, _) = delete(&http, &base, &path).await;
        assert_eq!(s, 200, "解绑 {id}");
    }

    // ---- 待绑定队列（ADR-0017 D3 补记）：观察自动列出 → 一键绑定即移除 ----
    let (s, b) = get(&http, &base, "/api/channel_bindings/pending").await;
    assert_eq!(s, 200);
    assert_eq!(b.as_array().unwrap().len(), 1, "种子观察记录可见");
    assert_eq!(b[0]["channel"], json!("wechat"));
    assert_eq!(b[0]["chat_id"], json!("private:WXPENDING"));
    assert_eq!(b[0]["hits"], json!(1));
    check(&doc, "pending_bindings", "get", "/api/channel_bindings/pending", 200, &b);

    // 一键绑定（前端待绑定卡同款动作）→ 队列移除（授权完成）
    let (s, _b) = post(
        &http,
        &base,
        "/api/channel_bindings",
        json!({"channel": "wechat", "chat_id": "private:WXPENDING", "kind": "private", "label": "一键绑定"}),
    )
    .await;
    assert_eq!(s, 200);
    let (s, b) = get(&http, &base, "/api/channel_bindings/pending").await;
    assert_eq!(s, 200);
    assert_eq!(b, json!([]), "绑定成功后观察记录移除");

    // 契约文档自身也可在线取（与仓库文件同内容）
    let (s, b) = get(&http, &base, "/api/openapi.json").await;
    assert_eq!(s, 200);
    assert_eq!(b, doc, "运行时 /api/openapi.json 与仓库文件同源");
}

/// health 实现在 bin（main.rs），lib 测试服务器不含该路由——样例手写提交，
/// 这里过 Health schema；bin 侧另有键集一致单测（main.rs tests）守漂移。
#[test]
fn committed_health_sample_passes_schema() {
    let doc = load_doc();
    let v = schema_validator(&doc, json!({ "$ref": "#/components/schemas/Health" }));
    let raw = std::fs::read_to_string(samples_dir().join("health.json"))
        .expect("fixtures/api/health.json 必须提交在仓库");
    let sample: Value = serde_json::from_str(&raw).expect("样例是合法 JSON");
    validate("样例 health", &v, &sample);
}

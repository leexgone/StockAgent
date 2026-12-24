//! 费用估算（03 §3 / §3.1）：佣金、印花税、过户费三分项。
//!
//! P7-T31（ADR-0035）起，费率从「代码写死的单一规则」升级为**入参**：
//! - `profile`：品种 × 市场费率档（缺省 = 本模块 `FeeProfile::builtin(kind)`，即 03 §3 表）；
//! - `fees`：券商实收整包覆盖（三项 + 来源），给出即**不计算**，三项原样入账。
//!
//! 口径仍然是本模块的纯函数——**配置是输入，不是全局状态**：无 I/O、无时钟、无 env，
//! store / 工具层只负责把两者喂进来（分层边界见 04 附录 B「各层都不定义数字口径」）。
//!
//! 输出保留原始精度不做分位舍入（03 附录约定 5）；界面免责句按 `source` 分支（03 §3.1）。

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Kind, Side};

// ============================================================================
// 内置缺省（03 §3 表）
// ============================================================================

/// 百万分率的分母：`rate(bp) = bp / RATE_DENOM`。
///
/// **必须是除法**（03 §3）：`bp as f64 / 1e6` 与十进制字面量（如 `0.00025`）同为真值的
/// 最接近 f64 ⇒ 逐位相等；写成 `× 1e-6` 会先把 1e-6 舍入一次再乘，可能差 1 ulp，
/// 压线的临界用例（amount = 20000 / 20400，见 `fees-comm-exact-5`）就会翻。
/// 换算唯一出处 = [`rate_from_bp`]，禁止第二处换算（守卫测试 `rate_bp_bitwise_legacy`）。
pub const RATE_DENOM: f64 = 1_000_000.0;

/// 内置缺省佣金费率：万 2.5（百万分率）
pub const COMMISSION_BP: i64 = 250;
/// 内置缺省印花税率：0.05%（百万分率，仅卖出侧生效）
pub const STAMP_BP: i64 = 500;
/// 内置缺省过户费率：0.001%（百万分率，双向）
pub const TRANSFER_BP: i64 = 10;
/// 内置缺省单笔最低佣金（元）
pub const MIN_COMMISSION: f64 = 5.0;

/// 兼容别名：03 §3 正文以浮点叙述内置 stock 档，语义 = 内置档的构成值。
/// 新代码走 [`rate_from_bp`] / [`FeeProfile::builtin`]，不要再直接乘这些常量。
pub const COMMISSION_RATE: f64 = 0.00025;
/// 同 [`COMMISSION_RATE`]（0.05%）
pub const STAMP_TAX_RATE: f64 = 0.0005;
/// 同 [`COMMISSION_RATE`]（0.001%）
pub const TRANSFER_FEE_RATE: f64 = 0.00001;

/// 百万分率 → f64 费率（换算唯一出处，逐位等价性见 [`RATE_DENOM`] 注释）。
pub fn rate_from_bp(bp: i64) -> f64 {
    bp as f64 / RATE_DENOM
}

/// 费用来源：这组数字**是谁给的**（落库 `trades.fee_source`，审计面，03 §3.1）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum FeeSource {
    /// 按缺省表 / 配置档推算
    #[default]
    ModelEstimate,
    /// 券商对账单 / 交割单读数
    BrokerStatement,
    /// 主人口述
    UserInput,
}

/// 计算规则：**这个数是怎么来的**（计算时属性，只回显不落库，03 §3.1）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum FeeRule {
    /// 内置缺省表（无配置行命中）
    #[default]
    Default,
    /// 命中品种 × 市场配置档
    Profile,
    /// 外部整包覆盖，未计算
    Override,
}

/// 品种 × 市场费率档。**费率以整数百万分率存储**（万 2.5 = 250）：入库无浮点精度损失、
/// 跨语言可逐位对拍，浮点只在 [`rate_from_bp`] 一处产生。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct FeeProfile {
    /// 佣金百万分率：0 = 免佣
    pub commission_bp: i64,
    /// 单笔佣金最低值（元）：0 = 无最低
    pub commission_min: f64,
    /// 印花税百万分率（仅卖出侧生效）：0 = 不收
    pub stamp_bp: i64,
    /// 过户费百万分率（双向）：0 = 不收
    pub transfer_bp: i64,
    /// 档位出处标注：构造处给（[`FeeProfile::builtin`] → `Default`，配置行 → `Profile`）
    #[serde(default)]
    pub rule: FeeRule,
}

impl FeeProfile {
    /// 内置缺省档（03 §3 表）。市场维度**不在**内置表内——市场差异（北交所费率、
    /// 深沪转债细则）由配置行覆盖（P7-T32），内置表只表达品种常识。
    ///
    /// 注意 `cb` 此刻仍是「万 2.5 / 最低 5 元」：本批（P7-T31）零行为变更，
    /// 转债免佣（2026-12-23 东方财富交割单实测 0.000）随 P7-T32 翻表，
    /// 同步翻 `fixtures/golden/fees.json` 的 `fees-cb-buy` 与 `dilution.json` 的 `dil-cb-sell`。
    pub fn builtin(kind: Kind) -> Self {
        let (commission_bp, stamp_bp, transfer_bp) = match kind {
            Kind::Stock => (COMMISSION_BP, STAMP_BP, TRANSFER_BP),
            // ETF 与转债免印花税、免过户费（03 §3）
            Kind::Etf | Kind::Cb => (COMMISSION_BP, 0, 0),
        };
        Self {
            commission_bp,
            commission_min: MIN_COMMISSION,
            stamp_bp,
            transfer_bp,
            rule: FeeRule::Default,
        }
    }
}

/// 券商实收整包覆盖（03 §3.1 第 1 条）。
///
/// **三项 + 来源全部必填**：serde 层即强制整包，不给部分覆盖的入口——否则「佣金是券商的、
/// 印花税是估的」会让单一 `source` 失真（交割单本来就三项齐全）。`0` 是合法值，
/// 与「未给覆盖」严格区分（`Option<FeesOverride>` 的 None）。
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, ToSchema)]
pub struct FeesOverride {
    pub commission: f64,
    pub stamp_tax: f64,
    pub transfer_fee: f64,
    pub source: FeeSource,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct FeeInput {
    pub kind: Kind,
    pub side: Side,
    pub qty: f64,
    pub price: f64,
    /// 缺省 = [`FeeProfile::builtin(kind)`]
    #[serde(default)]
    pub profile: Option<FeeProfile>,
    /// 缺省 = 走计算；给出 = 三项原样入账（`amount` 仍现算，03 §3.1 第 1 条）
    #[serde(default)]
    pub fees: Option<FeesOverride>,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct FeeBreakdown {
    pub amount: f64,
    pub commission: f64,
    pub stamp_tax: f64,
    pub transfer_fee: f64,
    pub total: f64,
    /// 本次三分项是缺省表 / 配置档 / 外部覆盖算出来的（只回显，不落库）
    pub rule: FeeRule,
    /// 数字来源（落库 `trades.fee_source`）
    pub source: FeeSource,
}

/// 费用估算（03 §3）。取源优先级：`fees` 覆盖 > `profile` 配置档 > 内置缺省表。
///
/// ETF 与转债免印花税、免过户费由缺省表的 `stamp_bp = transfer_bp = 0` 表达；
/// 转债「转股」的费用税务不同，范围外（03 §3 ⚠️ 留扩展位）。
pub fn fee(input: FeeInput) -> FeeBreakdown {
    // amount 恒现算：覆盖只替费用，不替成交额（03 §3.1 第 1 条）
    let amount = input.qty * input.price;
    let (commission, stamp_tax, transfer_fee, rule, source) = match input.fees {
        Some(o) => (
            o.commission,
            o.stamp_tax,
            o.transfer_fee,
            FeeRule::Override,
            o.source,
        ),
        None => {
            let p = input
                .profile
                .unwrap_or_else(|| FeeProfile::builtin(input.kind));
            let commission = p.commission_min.max(amount * rate_from_bp(p.commission_bp));
            let stamp_tax = if input.side == Side::Sell {
                amount * rate_from_bp(p.stamp_bp)
            } else {
                0.0
            };
            let transfer_fee = amount * rate_from_bp(p.transfer_bp);
            (
                commission,
                stamp_tax,
                transfer_fee,
                p.rule,
                FeeSource::ModelEstimate,
            )
        }
    };
    // 累加顺序与原型一致：((佣金 + 印花) + 过户)（03 附录约定 7）。
    // 覆盖态同样只替三分项、total 现算——不接受调用方传第四个「合计」入口。
    let total = commission + stamp_tax + transfer_fee;
    FeeBreakdown {
        amount,
        commission,
        stamp_tax,
        transfer_fee,
        total,
        rule,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inp(kind: Kind, side: Side, qty: f64, price: f64) -> FeeInput {
        FeeInput {
            kind,
            side,
            qty,
            price,
            profile: None,
            fees: None,
        }
    }

    #[test]
    fn min_commission_floor() {
        let f = fee(inp(Kind::Stock, Side::Buy, 100.0, 25.0));
        assert_eq!(f.commission, 5.0);
        assert!((f.total - 5.025).abs() < 1e-9);
    }

    /// **1-ulp 守卫**（03 §3 的 `rate` 必须是除法）：三个内置档换算必须与浮点字面量
    /// 逐位相等，否则 `fees-comm-exact-5` / `fees-comm-just-above` 这类压线用例会翻。
    #[test]
    fn rate_bp_bitwise_legacy() {
        assert_eq!(rate_from_bp(COMMISSION_BP), COMMISSION_RATE);
        assert_eq!(rate_from_bp(STAMP_BP), STAMP_TAX_RATE);
        assert_eq!(rate_from_bp(TRANSFER_BP), TRANSFER_FEE_RATE);
        assert_eq!(rate_from_bp(0), 0.0);
        // 反面示范（只作说明，不参与断言）：`250.0 * 1e-6` 与 `250.0 / 1e6` 可能不同
    }

    /// 内置 stock 档在**费率生效区间**（未被最低值托底）必须与升级前的旧算式逐位相同。
    /// 手算：amount = 1000×1618 = 1618000，佣金 404.5、印花 809、过户 16.18。
    #[test]
    fn builtin_stock_bitwise_legacy_formula() {
        let amount = 1000.0 * 1618.0;
        let legacy_total = {
            let c = (amount * COMMISSION_RATE).max(MIN_COMMISSION);
            let s = amount * STAMP_TAX_RATE;
            let t = amount * TRANSFER_FEE_RATE;
            (c + s) + t
        };
        let f = fee(inp(Kind::Stock, Side::Sell, 1000.0, 1618.0));
        assert_eq!(f.total, legacy_total);
        assert_eq!(f.commission, 404.5);
        assert_eq!(f.rule, FeeRule::Default);
        assert_eq!(f.source, FeeSource::ModelEstimate);
    }

    /// 覆盖态：三项原样、`amount` 仍现算、`total` 仍现算（不给第四个合计入口）
    #[test]
    fn override_keeps_amount_and_recomputes_total() {
        let f = fee(FeeInput {
            fees: Some(FeesOverride {
                commission: 3.17,
                stamp_tax: 6.25,
                transfer_fee: 0.125,
                source: FeeSource::UserInput,
            }),
            ..inp(Kind::Stock, Side::Sell, 1000.0, 12.5)
        });
        assert_eq!(f.amount, 12500.0);
        assert!((f.total - 9.545).abs() < 1e-9);
        assert_eq!(f.rule, FeeRule::Override);
        assert_eq!(f.source, FeeSource::UserInput);
    }

    /// **「0」与「未配置」必须区分**（需求 P0-1 硬要求）：同一笔转债买入，
    /// 无 profile → 最低佣金 5 元且 `rule = default`；显式给一张全 0 档 → 0 元且 `rule = profile`。
    #[test]
    fn zero_is_distinguishable_from_unset() {
        let unset = fee(inp(Kind::Cb, Side::Buy, 10.0, 100.0));
        assert_eq!(unset.commission, 5.0);
        assert_eq!(unset.rule, FeeRule::Default);

        let zeroed = fee(FeeInput {
            profile: Some(FeeProfile {
                commission_bp: 0,
                commission_min: 0.0,
                stamp_bp: 0,
                transfer_bp: 0,
                rule: FeeRule::Profile,
            }),
            ..inp(Kind::Cb, Side::Buy, 10.0, 100.0)
        });
        assert_eq!(zeroed.commission, 0.0);
        assert_eq!(zeroed.total, 0.0);
        assert_eq!(zeroed.rule, FeeRule::Profile);
        // 计算路径的来源仍是估算（覆盖才改 source）
        assert_eq!(zeroed.source, FeeSource::ModelEstimate);
    }

    /// 本批（P7-T31）零行为变更：转债缺省仍收 5 元。**P7-T32 翻表时本断言同批改**，
    /// 留在这里就是「什么时候允许变」的钉子。
    #[test]
    fn cb_default_still_floors_at_five_in_p7_t31() {
        let f = fee(inp(Kind::Cb, Side::Buy, 10.0, 100.0));
        assert_eq!(f.commission, 5.0);
        assert_eq!(f.stamp_tax, 0.0);
        assert_eq!(f.transfer_fee, 0.0);
    }
}

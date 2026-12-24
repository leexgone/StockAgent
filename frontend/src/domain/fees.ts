/**
 * 费用估算（03 §3 / §3.1）：三分项 = 佣金 + 印花税 + 过户费。
 * P7-T31（ADR-0035）起费率从常量升级为**入参**：`profile`（品种×市场档）与
 * `fees`（券商实收整包覆盖，给出即不计算）。口径仍是纯函数——配置是输入不是全局状态。
 * 输出保留原始精度不做分位舍入（03 附录约定 5）；免责句按 `source` 分支（03 §3.1）。
 * 镜像 `backend/crates/zimu-domain/src/fees.rs`，运算顺序照抄保证浮点逐位一致。
 */

import type { FeeRule, FeeSource, Kind, Side } from "./common";

// ============================================================================
// 内置缺省（03 §3 表）
// ============================================================================

/** 百万分率分母：`rate(bp) = bp / RATE_DENOM`。**必须是除法**（03 §3）——除法结果与
 *  十进制字面量同为最接近 f64，写成 `bp * 1e-6` 会先舍入系数、可能差 1 ulp。
 *  换算唯一出处 = {@link rateFromBp}。 */
export const RATE_DENOM = 1_000_000;

/** 内置缺省佣金费率：万 2.5（百万分率） */
export const COMMISSION_BP = 250;
/** 内置缺省印花税率：0.05%（仅卖出侧） */
export const STAMP_BP = 500;
/** 内置缺省过户费率：0.001%（双向） */
export const TRANSFER_BP = 10;
/** 内置缺省单笔最低佣金（元） */
export const MIN_COMMISSION = 5;

/** 兼容别名：03 §3 正文以浮点叙述内置 stock 档。新代码走 {@link rateFromBp}。 */
export const COMMISSION_RATE = 0.00025;
export const STAMP_TAX_RATE = 0.0005;
export const TRANSFER_FEE_RATE = 0.00001;

/** 百万分率 → 费率（换算唯一出处，逐位等价性见 {@link RATE_DENOM}） */
export function rateFromBp(bp: number): number {
  return bp / RATE_DENOM;
}

/** 品种 × 市场费率档（费率字段为整数百万分率，浮点只在本文件一处产生） */
export type FeeProfile = {
  commission_bp: number;
  /** 单笔佣金最低值（元）：0 = 无最低 */
  commission_min: number;
  stamp_bp: number;
  transfer_bp: number;
  /** 档位出处标注：builtin → "default"，配置行 → "profile" */
  rule: FeeRule;
};

/** 内置缺省档（03 §3 表）。市场维度不在内置表内，由配置行覆盖（P7-T32）。 */
export function builtinFeeProfile(kind: Kind): FeeProfile {
  const base =
    kind === "stock"
      ? { commission_bp: COMMISSION_BP, stamp_bp: STAMP_BP, transfer_bp: TRANSFER_BP }
      : // ETF 与转债免印花税、免过户费（03 §3）；cb 免佣随 P7-T32 翻表
        { commission_bp: COMMISSION_BP, stamp_bp: 0, transfer_bp: 0 };
  return { ...base, commission_min: MIN_COMMISSION, rule: "default" };
}

/** 券商实收整包覆盖（03 §3.1 第 1 条）：三项 + 来源必须给全，不给部分覆盖的入口 */
export type FeesOverride = {
  commission: number;
  stamp_tax: number;
  transfer_fee: number;
  source: FeeSource;
};

export type FeeInput = {
  kind: Kind;
  side: Side;
  qty: number;
  price: number;
  /** 缺省 = builtinFeeProfile(kind) */
  profile?: FeeProfile | null;
  /** 缺省 = 走计算；给出 = 三项原样入账（amount 仍现算） */
  fees?: FeesOverride | null;
};

export type FeeBreakdown = {
  amount: number;
  commission: number;
  stamp_tax: number;
  transfer_fee: number;
  total: number;
  /** 缺省表 / 配置档 / 外部覆盖（只回显，不落库） */
  rule: FeeRule;
  /** 数字来源（落库 trades.fee_source） */
  source: FeeSource;
};

/**
 * 费用估算（03 §3）。取源优先级：`fees` 覆盖 > `profile` 配置档 > 内置缺省表。
 * 转债「转股」的费用税务不同，范围外（03 §3 ⚠️ 留扩展位）。
 */
export function fee(input: FeeInput): FeeBreakdown {
  // amount 恒现算：覆盖只替费用，不替成交额（03 §3.1 第 1 条）
  const amount = input.qty * input.price;
  let commission: number;
  let stampTax: number;
  let transferFee: number;
  let rule: FeeRule;
  let source: FeeSource;

  if (input.fees) {
    commission = input.fees.commission;
    stampTax = input.fees.stamp_tax;
    transferFee = input.fees.transfer_fee;
    rule = "override";
    source = input.fees.source;
  } else {
    const p = input.profile ?? builtinFeeProfile(input.kind);
    commission = Math.max(p.commission_min, amount * rateFromBp(p.commission_bp));
    stampTax = input.side === "sell" ? amount * rateFromBp(p.stamp_bp) : 0;
    transferFee = amount * rateFromBp(p.transfer_bp);
    rule = p.rule;
    source = "model_estimate";
  }
  // 累加顺序与原型/Rust 一致：((佣金 + 印花) + 过户)（03 附录约定 7）。
  // 覆盖态同样只替三分项、total 现算——不接受调用方传第四个「合计」入口。
  const total = commission + stampTax + transferFee;
  return {
    amount,
    commission,
    stamp_tax: stampTax,
    transfer_fee: transferFee,
    total,
    rule,
    source,
  };
}

/**
 * 千分位镜像钉（03 §11）：与 Rust 侧 `zimu-domain::fmt` 同一批断言——
 * 只做排版、不猜数、小值逐字节不变。
 */

import { describe, expect, it } from "vitest";
import { groupDigits, grouped, groupedSigned } from "./fmt";
import { evalAlerts } from "./alert";

describe("groupDigits 只动整数部分", () => {
  it("分组形状与 Rust 一致", () => {
    expect(groupDigits("290362.30")).toBe("290,362.30");
    expect(groupDigits("1234")).toBe("1,234");
    expect(groupDigits("1234567")).toBe("1,234,567");
    expect(groupDigits("1000.0")).toBe("1,000.0");
    expect(groupDigits("-5678.90")).toBe("-5,678.90");
    expect(groupDigits("+1234.56")).toBe("+1,234.56");
  });

  it("≤3 位整数部分逐字节不变", () => {
    expect(groupDigits("105.00")).toBe("105.00");
    expect(groupDigits("999")).toBe("999");
    expect(groupDigits("+999.9")).toBe("+999.9");
  });

  it("形状不符宁可不分隔", () => {
    for (const raw of ["", ".5", "1234.", "1e21", "NaN", "abc", "2026-11-17", "-"]) {
      expect(groupDigits(raw)).toBe(raw);
    }
  });

  it("已分组的串再过一次不变（幂等，逗号不属认可形状）", () => {
    expect(groupDigits("1,234.56")).toBe("1,234.56");
    expect(groupDigits("290,362.30")).toBe("290,362.30");
  });
});

describe("grouped / groupedSigned 只加分隔符", () => {
  it("剥掉逗号即得 toFixed 原输出", () => {
    for (const [v, d] of [
      [290362.3, 2],
      [-5678.9, 2],
      [1234.56, 0],
      [999.0, 2],
      [0.0, 2],
      [1437.0, 2],
      [128136.0, 1],
    ] as const) {
      expect(grouped(v, d).replace(/,/g, "")).toBe(v.toFixed(d));
      expect(groupedSigned(v, d).replace(/,/g, "")).toBe(
        `${v >= 0 ? "+" : ""}${v.toFixed(d)}`,
      );
    }
  });

  it("小值与旧签名逐字节相等", () => {
    expect(grouped(0.25, 2)).toBe("0.25");
    expect(grouped(68.9, 1)).toBe("68.9");
    expect(groupedSigned(-1.92, 2)).toBe("-1.92");
    expect(groupedSigned(1234.56, 2)).toBe("+1,234.56");
    expect(grouped(290362.3, 2)).toBe("290,362.30");
  });

  it("负零不做防御（与 Rust {:+.2} 同形，刻意有别于 src/lib/format.ts）", () => {
    expect(groupedSigned(-0.001, 2)).toBe("-0.00");
  });
});

describe("预警文案进千分位", () => {
  const base = {
    kind: "stock" as const,
    price: 10,
    prev: 10,
    limit_up: null,
    limit_down: null,
    cost: null,
    stop: null,
    target_hi: null,
    volume_today: null,
    vol_hist: [] as (number | null)[],
    redeem_status: null,
    last_trade_date: null,
    maturity_date: null,
  };

  it("量能分组，倍数不参与", () => {
    const out = evalAlerts({
      today: "2026-10-29",
      item: { ...base, volume_today: 1234567, vol_hist: Array(20).fill(100000) },
    });
    expect(out.alerts).toHaveLength(1);
    expect(out.alerts[0].text).toBe(
      "当日累计量 1,234,567 为近 20 日均量 100,000 的 12.3 倍，涨跌幅 +0.00%",
    );
  });

  it("价格四位起分组", () => {
    const out = evalAlerts({
      today: "2026-10-29",
      item: { ...base, price: 1437, stop: 1500 },
    });
    expect(out.alerts).toHaveLength(1);
    expect(out.alerts[0].text).toBe("现价 1,437.00 已触及最近建议的止损线 1,500.00");
  });
});

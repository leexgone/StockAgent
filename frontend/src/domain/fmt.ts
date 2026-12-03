/**
 * 展示层数字格式化（03 §11 千分位）。
 * 镜像 `backend/crates/zimu-domain/src/fmt.rs`——只做排版，不动数值：
 * 小数位仍由 `toFixed` 决定，再在**整数部分**插 `,`。剥掉逗号即得分组前的
 * 同一串输出，因此本模块不参与任何口径。
 *
 * 值域边界：百分比、倍数、天数不走这里（天然 <1000，加了分隔符反而像金额）。
 * 为什么不用 `Intl.NumberFormat`：`src/lib/format.ts` 的界面格式化确实用它，
 * 但领域镜像要与 Rust 侧 `{:.prec$}` 逐字符同形（zh-CN 的 Intl 带的是 locale
 * 语义，如负零与舍入归属交由 ICU 版本决定），推送文案的真值在服务端 Rust，
 * 这里只是让 Web/镜像层不悄悄分叉。
 *
 * 与 `src/lib/format.ts` 的一处**有意**分叉：本层不做负零防御——Rust
 * `{:+.2}` 对 −0.001 出 `-0.00`，镜像跟着出 `-0.00`，别「顺手统一」成 `0.00`，
 * 否则两边同输入的推送文案会差一个字符。
 */

/**
 * 在已格式化的十进制串**整数部分**插千分位分隔符。
 * 认的形状 = `[±]? 整数位 [.小数位]`；不符合（空串、`NaN`、科学计数、尾随点）
 * 原样返回——宁可不分隔，也不猜一个数出来。整数位 ≤3 位时逐字节不变。
 */
export function groupDigits(raw: string): string {
  const m = /^([+-]?)(\d+)(\.\d+)?$/.exec(raw);
  if (!m) return raw;
  const sign = m[1] ?? "";
  const int = m[2] ?? "";
  const frac = m[3] ?? "";
  if (int.length <= 3) return raw;
  return `${sign}${int.replace(/\B(?=(\d{3})+(?!\d))/g, ",")}${frac}`;
}

/** 定小数位 + 千分位（金额、价格、数量、股数） */
export function grouped(v: number, decimals: number): string {
  return groupDigits(v.toFixed(decimals));
}

/** 带符号 + 千分位（Rust `{:+.prec$}` 同款形状；零为 `+0.00`） */
export function groupedSigned(v: number, decimals: number): string {
  return groupDigits(`${v >= 0 ? "+" : ""}${v.toFixed(decimals)}`);
}

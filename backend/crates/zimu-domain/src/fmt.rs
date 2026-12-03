//! 展示层数字格式化（03 §11 千分位；TS 镜像 `frontend/src/domain/fmt.ts`）。
//!
//! **只做排版，不动数值**：小数位由调用方给定，先按 Rust `{:.prec$}` 定形，
//! 再在**整数部分**插 `,`。符号位与小数部分原样保留——剥掉逗号即得改动前的
//! 同一串输出。因此本模块不参与任何口径：判定用的 f64 原值不因它改变。
//!
//! 值域边界（03 §11 的千分位挂在金额/数量上）：百分比、倍数、天数**不走这里**
//! ——它们天然 <1000，加了分隔符反而像金额。
//!
//! 消费面：预警文案（[`crate::alert`] 的 `text`，落 `alerts` 表 → Web 预警卡与
//! IM 推送同一串）、盘后数字摘要（宿主 `channel_push::summary_message`）。
//! 模型写的文案不经过这里（服务端不改写档案原文），由人格与技能模板同口径约束。
//!
//! 为什么手写而不是引包：**std 不做分组**——`std::fmt` 的规格里没有千分位
//! （`{:,}` 是 Python 的写法，Rust 只有源码字面量的 `1_000_000`），且 std 有意
//! 零 locale。生态件各差一步：`num-format` 的 API 面向整数与 CLDR locale（这里
//! 全是 f64 定形串）；`icu::number` 要新拖 `icu_number` + `fixed_decimal` + CLDR
//! 数据（现树里只有 idna 顺带进来的 icu_normalizer/properties）；`thousands` 的
//! `Separable` 走 `Display`（f64 出 `290362.3`，不是定 2 位的 `290,362.30`），
//! 用它仍得先 `{:.2}` 定形再分组——那正是本模块在做的两步。领域库的既定纪律是
//! 零依赖（见 `alert.rs` 里「不引 chrono：领域库保持零依赖」同条注释）。
//! 将来若做多 locale 发布，再走 ADR 换 ICU，不在这里预留抽象。

/// 在已格式化的十进制串**整数部分**插千分位分隔符。
///
/// 认的形状 = `[±]? 整数位 [.小数位]`；不符合（空、`NaN`、`inf`、科学计数、
/// 尾随点、任何非数字字符）一律原样返回——宁可不分隔，也不猜一个数出来。
/// 整数位 ≤3 位时原样返回（零成本快路径，小价格逐字节不变）。
pub fn group_digits(raw: &str) -> String {
    let cs: Vec<char> = raw.chars().collect();
    let sign_len = usize::from(matches!(cs.first(), Some('+') | Some('-')));
    let mut i = sign_len;
    while i < cs.len() && cs[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - sign_len;
    // 整数部分必须非空，且点号之后必须全是数字（没有点号则到此为止）
    let tail_ok = match cs.get(i) {
        None => true,
        Some('.') => i + 1 < cs.len() && cs[i + 1..].iter().all(|c| c.is_ascii_digit()),
        Some(_) => false,
    };
    if int_digits == 0 || !tail_ok {
        return raw.to_string();
    }
    if int_digits <= 3 {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.chars().count() + int_digits / 3);
    out.extend(cs[..sign_len].iter());
    for (k, c) in cs[sign_len..i].iter().enumerate() {
        if k > 0 && (int_digits - k) % 3 == 0 {
            out.push(',');
        }
        out.push(*c);
    }
    out.extend(cs[i..].iter());
    out
}

/// 定小数位 + 千分位（金额、价格、数量、股数）
pub fn grouped(v: f64, decimals: u32) -> String {
    group_digits(&format!("{v:.prec$}", prec = decimals as usize))
}

/// [`grouped`] 的带符号形（涨跌盈亏话术）：正数前缀 `+`、零为 `+0.00`——
/// 与 Rust 原生 `{:+.prec$}` 逐位同形，只多分隔符
pub fn grouped_signed(v: f64, decimals: u32) -> String {
    group_digits(&format!("{v:+.prec$}", prec = decimals as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_only_the_integer_part() {
        assert_eq!(group_digits("290362.30"), "290,362.30");
        assert_eq!(group_digits("1234"), "1,234");
        assert_eq!(group_digits("1234567"), "1,234,567");
        assert_eq!(group_digits("1000.0"), "1,000.0");
        // ≤3 位整数部分逐字节不变（小价格、小数量）
        assert_eq!(group_digits("105.00"), "105.00");
        assert_eq!(group_digits("999"), "999");
    }

    #[test]
    fn keeps_sign_and_decimals() {
        assert_eq!(group_digits("-5678.90"), "-5,678.90");
        assert_eq!(group_digits("+1234.56"), "+1,234.56");
        assert_eq!(group_digits("-1000"), "-1,000");
        assert_eq!(group_digits("+999.9"), "+999.9");
    }

    #[test]
    fn refuses_to_guess() {
        // 空串 / 无整数位 / 非十进制形状：原样返回，不产分隔符也不报错
        assert_eq!(group_digits(""), "");
        assert_eq!(group_digits(".5"), ".5");
        assert_eq!(group_digits("1234."), "1234.");
        assert_eq!(group_digits("1e21"), "1e21");
        assert_eq!(group_digits("NaN"), "NaN");
        assert_eq!(group_digits("inf"), "inf");
        assert_eq!(group_digits("abc"), "abc");
        assert_eq!(group_digits("2026-11-17"), "2026-11-17");
        // 已分组的串再过一次不变（幂等）：逗号不属认可形状，故不会叠出 "1,,234"
        assert_eq!(group_digits("1,234.56"), "1,234.56");
        assert_eq!(group_digits("290,362.30"), "290,362.30");
    }

    #[test]
    fn formatting_is_separators_only() {
        // 剥掉逗号 == 改动前的原生输出（数值与小数位一律不变）
        for (v, d) in [
            (290362.3_f64, 2u32),
            (-5678.9, 2),
            (1234.56, 0),
            (999.0, 2),
            (0.0, 2),
            (1437.0, 2),
            (4.1, 3),
            (128136.0, 1),
        ] {
            assert_eq!(
                grouped(v, d).replace(',', ""),
                format!("{v:.prec$}", prec = d as usize),
                "v={v} d={d}"
            );
            assert_eq!(
                grouped_signed(v, d).replace(',', ""),
                format!("{v:+.prec$}", prec = d as usize),
                "signed v={v} d={d}"
            );
        }
    }

    #[test]
    fn helpers_match_the_pre_change_shape_for_small_values() {
        // 摘要里的百分比/仓位/集中度一类小值：新函数与旧 `{:.2}`/`{:+.2}` 逐字节相等
        assert_eq!(grouped(0.25, 2), "0.25");
        assert_eq!(grouped(68.9, 1), "68.9");
        assert_eq!(grouped_signed(-1.92, 2), "-1.92");
        assert_eq!(grouped_signed(0.43, 2), "+0.43");
    }

    #[test]
    fn grouped_and_signed_examples() {
        assert_eq!(grouped(290362.3, 2), "290,362.30");
        assert_eq!(grouped(290362.3951, 2), "290,362.40"); // 舍入仍由 {:.2} 决定
        assert_eq!(grouped(9999999.0, 0), "9,999,999");
        assert_eq!(grouped_signed(1234.56, 2), "+1,234.56");
        assert_eq!(grouped_signed(-5678.9, 2), "-5,678.90");
        assert_eq!(grouped_signed(0.0, 2), "+0.00");
    }
}

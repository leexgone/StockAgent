//! symbol 拼装（B7，docs/04 附录 B）：前缀只能来自**显式 `mkt` 字段**，
//! 不做号段猜测——sidecar 对裸代码一律 400 `BAD_SYMBOL`，拼错前缀的责任在调用方，
//! 所以这里宁缺毋滥：拼不出合法前缀就返回 None，让上层拒绝而不是发出去挨 400。

/// `mkt`（SH/SZ，大小写不敏感）+ 6 位代码 → sidecar symbol（`sh600519`）。
/// **北交所（BJ）在此仍返回 None**（ADR-0026 第一步的边界）：本函数服务的是存储侧
/// 路径（刷新链回写、调度器判定、持仓/自选标的拼装），而 `holdings`/`watchlist` 的
/// `mkt` 取值域还是 `SH|SZ`——BJ 入自选/建仓是完整支持另案（07 C17）。
/// 北交所标的的**只读**行情与单标的建议不走这里：`get_quote` / `calc_advice` 直接
/// 接受 `bj920953` 这类显式前缀形态（`split_prefixed`），不猜号段（B7 照旧）。
pub fn symbol_of(mkt: &str, code: &str) -> Option<String> {
    let prefix = match mkt.trim().to_ascii_uppercase().as_str() {
        "SH" => "sh",
        "SZ" => "sz",
        _ => return None,
    };
    let c = code.trim();
    if c.len() != 6 || !c.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    Some(format!("{prefix}{c}"))
}

#[cfg(test)]
mod tests {
    use super::symbol_of;

    #[test]
    fn explicit_prefix_only() {
        assert_eq!(symbol_of("SH", "600519").as_deref(), Some("sh600519"));
        assert_eq!(symbol_of("SZ", "128136").as_deref(), Some("sz128136"));
        assert_eq!(symbol_of("sh", "510300").as_deref(), Some("sh510300")); // 大小写不敏感
        assert_eq!(symbol_of(" SH ", " 000001 ").as_deref(), Some("sh000001")); // 容忍空白
    }

    #[test]
    fn rejects_out_of_scope_and_malformed() {
        assert!(symbol_of("BJ", "920001").is_none()); // 存储侧未放开（ADR-0026 第一步）
        assert!(symbol_of("", "600519").is_none());
        assert!(symbol_of("SH", "60051").is_none()); // 5 位
        assert!(symbol_of("SH", "6005199").is_none()); // 7 位
        assert!(symbol_of("SH", "60051a").is_none()); // 非数字
    }
}

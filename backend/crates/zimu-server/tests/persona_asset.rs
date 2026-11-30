//! T8 人格资产守护（ADR-0011）：子木主人格提示词在库、可被 robit 命中、忽略面正确。
//!
//! robit 的提示词搜索是**文件层**（PromptBuilder::with_working_dir，robit-agent
//! agent.rs:159/217）：`{working_dir}/.robit/prompts/agent.md` → 全局 → 内置默认。
//! zimu-server / zimu-agent-cli 的 working_dir 都是启动 cwd（backend/），所以
//! 人格文件必须躺在 `backend/.robit/prompts/agent.md`——本测试锁死这个几何关系，
//! 挪目录/漏提交/误忽略都会在这里红。

use std::path::{Path, PathBuf};

/// 相对 crate manifest 定位（不依赖测试运行时的 cwd）。
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2) // crates/zimu-server → crates → backend
        .expect("backend workspace root")
        .to_path_buf()
}

#[test]
fn persona_prompt_present_and_opens_with_zimu_identity() {
    let md = repo_root().join(".robit/prompts/agent.md");
    let text = std::fs::read_to_string(&md).unwrap_or_else(|e| {
        panic!(
            "缺少子木主人格提示词 {md:?}——robit 会静默回落到内置「Robit 代码打工」人格（T8 拍板禁止）：{e}"
        )
    });
    assert!(
        text.trim_start().starts_with("你是子木"),
        "人格提示词必须以子木身份开头（当前开头：{:?}）",
        text.trim_start().chars().take(24).collect::<String>()
    );
    // 边界硬规则的最小断言：与 CLAUDE.md「安全与责任边界」同条纪律的关键句
    for must in [
        "永不代下单",
        "不是胜率",
        "失效条件",
        "只增不改",
        "record_trade",
        "整行覆盖",
        "remove_holding",
        // ADR-0014 文件与 shell 纪律（自动执行语境，软约束是唯一防线）；
        // ADR-0025 D5 起锚句去载体点名：「只走工具面」替「直写 zimu.db」
        "bash",
        ".env",
        "只走工具面",
        // ADR-0025 D2/D5：自选维护纪律在人格里（读回宣读 + 移除两步确认 + 先问不猜）
        "自选观察清单",
        // ADR-0022 计划任务纪律（仅 IM 生效 + 自主回合授权不扩张）
        "计划任务",
        "自主回合",
        // ADR-0024 组合结构事实中性陈述（纪律锚段已于同日补记整体删除，见下方反向断言）
        "组合结构事实",
    ] {
        assert!(text.contains(must), "人格提示词缺关键边界句：{must}");
    }
    // ADR-0024 补记（2026-11-28）：人格零仓位纪律词汇——连「不进判断链」式的
    // 禁止性锚段也属纪律话术载体（复述阈值=每回合向模型注入纪律框架），整体删除
    // 后以反向断言锁死，防纪律措辞回潮。
    for banned in ["仓位纪律", "超限", "参考线", "降仓", "25%", "35%", "12%"] {
        assert!(!text.contains(banned), "人格提示词不得出现仓位纪律词汇：{banned}");
    }
    // ADR-0025 D5（2026-11-30）：人格**零服务信息**——不给库文件名、端点、监听地址、
    // 端口、环境变量、运行时路径的任何指称。收口路线是「无从得知」而非「写了禁令」：
    // 一句「别去写那个库」恰好告诉模型存在一个可写的库、以及它叫什么。
    // 禁词清单单源在 zimu-agent（工具/技能守护同一套，见 tools::MODEL_SURFACE_BANNED）。
    for leak in zimu_agent::tools::MODEL_SURFACE_BANNED {
        assert!(
            !text.contains(leak),
            "人格提示词泄漏服务信息（ADR-0025 D5）：{leak}"
        );
    }
}

#[test]
fn gitignore_excludes_runtime_but_tracks_persona() {
    let ignore = std::fs::read_to_string(
        repo_root()
            .parent()
            .expect("repo root（StockAgent/）")
            .join(".gitignore"),
    )
    .expect("仓库根 .gitignore 必须存在");
    assert!(
        ignore.contains("**/.robit/*"),
        ".robit 运行时产物必须是内容级排除（目录级 `.robit/` 会挡住人格豁免）"
    );
    assert!(
        ignore.contains("!**/.robit/prompts/agent.md"),
        ".gitignore 必须保留人格提示词的入库例外"
    );
    assert!(
        !ignore.lines().any(|l| l.trim() == ".robit/"),
        "禁止回退为目录级 `.robit/` 排除"
    );
}

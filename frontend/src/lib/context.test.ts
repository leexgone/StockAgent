import { describe, expect, it } from "vitest";

import {
  CONTEXT_WARNING_TEXT,
  contextFootnote,
  contextHeadline,
  contextPct,
  contextRows,
  contextTone,
  contextTopMessages,
  parseContextMode,
  tokenK,
  type ContextReport,
} from "./context";

/** 一份典型报告（qwen 长会话中段：窗口占用 42%、阈值 65%、本回合 6/50 步） */
const base: ContextReport = {
  session_id: "web",
  generated_at: 1_764_000_000_000,
  model: "qwen3-max",
  context_window: 65536,
  window_source: "configured",
  usage: {
    prompt_tokens: 27500,
    estimated_raw_tokens: 26000,
    heuristic_upper_bound: 28600,
    context_window: 65536,
    window_pct: 0.42,
    available_tokens: 38036,
    available_pct: 0.58,
    truncation_threshold: 42598,
    threshold_pct: 0.65,
    headroom_to_threshold: 15098,
    output_reserve_tokens: 8192,
    model_max_output_tokens: null,
    est_rounds_remaining: 9,
  },
  conversation: {
    rounds: 14,
    messages: 61,
    user_messages: 14,
    assistant_messages: 20,
    tool_messages: 26,
    tool_calls: 26,
    live_images: 0,
    downgraded_images: 2,
    summary_segments: 1,
    has_discard_notice: false,
    steps_this_turn: 6,
    max_steps: 50,
    tool_calls_this_turn: 11,
  },
  breakdown: {
    system_prompt: 6200,
    user_text: 1400,
    assistant_text: 5100,
    tool_arguments: 900,
    tool_results: 11500,
    summary_segments: 700,
    discard_notice: 0,
    images: 0,
    structure_overhead: 200,
  },
  top_messages: [
    { index: 30, role: "tool", tokens: 9000, share: 0.35, preview: "持仓明细…", tool_name: "get_holdings", has_image: false },
    { index: 1, role: "system", tokens: 6200, share: 0.24, preview: "你是子木…", tool_name: null, has_image: false },
  ],
  compression: { enabled: true, max_summary_segments: 3, segments: [{}], compressions_this_session: 2, truncations_this_session: null },
  limits: { max_tool_calls_per_turn: 30, token_safety_margin: 1.1 },
  calibration: { kind: "heuristic", margin: 1.1 },
  warnings: ["approaching_truncation"],
};

describe("tokenK / 占比格式化", () => {
  it("千位缩写与整数", () => {
    expect(tokenK(999)).toBe("999");
    expect(tokenK(1000)).toBe("1k");
    expect(tokenK(27500)).toBe("27.5k");
    expect(tokenK(65536)).toBe("65.5k");
    expect(tokenK(undefined)).toBe("0");
    expect(tokenK(Number.NaN)).toBe("0");
  });

  it("占比一律带 ≈（估算不是账单）", () => {
    expect(contextPct(0.42)).toBe("≈42%");
    expect(contextPct(1)).toBe("≈100%");
    expect(contextPct(undefined)).toBe("≈0%");
  });

  it("标题行 = 占比 + 主数/窗口", () => {
    expect(contextHeadline(base)).toBe("≈42% · 27.5k / 65.5k tokens");
  });
});

describe("分级（好坏轴）", () => {
  it("阈值分档 0.6 / 0.85 / 1.0", () => {
    expect(contextTone(base).level).toBe("notice");
    expect(contextTone({ usage: { threshold_pct: 0.86 } }).level).toBe("warning");
    expect(contextTone({ usage: { threshold_pct: 1 } }).level).toBe("critical");
    expect(contextTone({ usage: { threshold_pct: 0.1 } }).level).toBe("normal");
  });

  it("缺数据不误报成危险", () => {
    expect(contextTone({})).toEqual({ level: "normal", tone: "ok" });
  });
});

describe("contextRows 主体行", () => {
  it("摘要六行，含本回合步数与工具数（与 max_steps 同源）", () => {
    const rows = contextRows(base, "summary");
    expect(rows).toHaveLength(6);
    // 阈值口径 0.65 → notice 档（好坏轴 warn），不是按窗口占比判
    expect(rows[0]).toMatchObject({ label: "窗口占用", value: "≈42%（27.5k / 65.5k）", tone: "warn" });
    expect(rows[1].value).toBe("42.6k tokens · 余 15.1k");
    expect(rows[3].value).toBe("6 / 50 步 · 工具 11 次");
    expect(rows[4].value).toBe("14 轮 · 61 条消息 · 工具调用 26 次");
    expect(rows[5].value).toBe("8.2k tokens · 每次响应先留");
  });

  it("详情追加分桶与压缩状态，条数变多且带条宽", () => {
    const rows = contextRows(base, "detail");
    expect(rows.length).toBeGreaterThan(6);
    const bucket = rows.find((r) => r.label === "工具结果");
    expect(bucket?.value).toBe("11.5k");
    expect(bucket?.share).toBeCloseTo(11500 / 26000, 6);
    expect(rows.find((r) => r.label === "压缩状态")?.value).toContain("压缩 2 次");
    // 截断次数为 null：如实写「未记」，不冒充 0
    expect(rows.find((r) => r.label === "压缩状态")?.value).toContain("截断 未记");
  });

  it("还能撑为 null 时写「样本不足」，不编 0 轮", () => {
    const r = { ...base, usage: { ...base.usage, est_rounds_remaining: null } };
    expect(contextRows(r, "summary")[2].value).toBe("样本不足");
  });
});

describe("Top-N 与脚注", () => {
  it("详情取最大占用消息，标注角色/工具名/占比", () => {
    const top = contextTopMessages(base, 2);
    expect(top[0].label).toBe("#30 tool（get_holdings）");
    expect(top[0].value).toBe("9k · 35%");
  });

  it("启发式态必写「不是账单」并带上安全系数", () => {
    const note = contextFootnote(base);
    expect(note[0]).toContain("启发式估算的安全上界");
    expect(note[0]).toContain("×1.1");
    expect(note[0]).toContain("不是账单");
  });

  it("已按 API 校准时换表述，仍不宣称精确", () => {
    const r = { ...base, calibration: { kind: "api_anchor" } };
    expect(contextFootnote(r)[0]).toContain("校准");
    expect(contextFootnote(r)[0]).not.toContain("安全上界");
  });

  it("窗口分母缺省值要显式警告", () => {
    const r = { ...base, window_source: "defaulted" as const };
    expect(contextFootnote(r).some((s) => s.includes("分母不可信"))).toBe(true);
  });

  it("告警逐条翻中文，未知键静默忽略", () => {
    const r = { ...base, warnings: ["approaching_truncation", "history_discarded", "brand_new_warning"] };
    const note = contextFootnote(r);
    expect(note).toHaveLength(3);
    expect(note[1]).toBe(CONTEXT_WARNING_TEXT.approaching_truncation);
    expect(note[2]).toBe(CONTEXT_WARNING_TEXT.history_discarded);
  });
});

describe("空报告与模式解析", () => {
  it("空报告不崩，行值退化为 0/样本不足", () => {
    expect(contextHeadline({})).toBe("≈0% · 0 / 0 tokens");
    const rows = contextRows({}, "summary");
    expect(rows[3].value).toBe("0 / 20 步 · 工具 0 次");
    expect(contextFootnote({})[0]).toContain("启发式");
  });

  it("未识别 mode 退回摘要", () => {
    expect(parseContextMode("detail")).toBe("detail");
    expect(parseContextMode("json")).toBe("json");
    expect(parseContextMode("compact")).toBe("summary");
    expect(parseContextMode("")).toBe("summary");
  });
});

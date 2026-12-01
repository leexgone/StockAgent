/**
 * `/context` 上下文自省报告的读取与展示口径（ADR-0030，2026-12-01，`07` C18 半边）。
 *
 * 数据来源是 robit-agent 的 `ContextReport`（SSE `context_info` 帧原样透传，
 * Rust 侧 `#[non_exhaustive]` + `Serialize` → 字段只会增加，这里只声明界面用到的部分）。
 * 本文件**只做投影与格式化**，不产生任何新数字：token 全部由框架估算，
 * 子木领域口径（docs/03）不含 token 账，界面也不参与任何业务判定。
 *
 * 两条如实红线：
 * ① **估算不是账单**——`calibration.kind === "heuristic"` 时这些数字是含安全系数的
 *    上界（框架故意放大 `margin` 倍），所以每一处占比与 token 数都带 `≈` 前缀，
 *    脚注必写「估算」。框架自己写了这条要求，界面不能把它洗成精确值。
 * ② **口径归框架**——「主数」（`usage.prompt_tokens`，下一次调用的实际 prompt 估算）
 *    与「分桶」（`breakdown` 九桶相加 = `estimated_raw_tokens`）允许不等，这是框架
 *    拍板的设计（两者用途不同：前者对齐截断逻辑，后者做构成分解）。界面不许自作主张
 *    把它们调平、也不许只显示其中一个还宣称「构成」。
 *
 * 分级阈值（0.6 / 0.85 / 1.0 走 `threshold_pct`）与中文告警文案对齐 robit-gui 的
 * 参考实现（`robit/crates/robit-gui/ui/src/lib/types.ts`），保持跨宿主同语义；
 * 好坏轴用 `.ok/.warn/.danger` 令牌类（03 §11 三套语义不混类），不用涨跌色。
 */

/** `robit_agent::ContextReport` 的界面投影（缺字段时全部按可选处理，报告不作契约） */
export interface ContextReport {
  session_id?: string;
  generated_at?: number;
  model?: string;
  context_window?: number;
  window_source?: "configured" | "defaulted";
  usage?: {
    prompt_tokens?: number;
    estimated_raw_tokens?: number;
    heuristic_upper_bound?: number;
    context_window?: number;
    window_pct?: number;
    available_tokens?: number;
    available_pct?: number;
    truncation_threshold?: number;
    threshold_pct?: number;
    headroom_to_threshold?: number;
    output_reserve_tokens?: number;
    model_max_output_tokens?: number | null;
    est_rounds_remaining?: number | null;
  };
  conversation?: {
    rounds?: number;
    messages?: number;
    system_messages?: number;
    user_messages?: number;
    assistant_messages?: number;
    tool_messages?: number;
    tool_calls?: number;
    live_images?: number;
    downgraded_images?: number;
    summary_segments?: number;
    has_discard_notice?: boolean;
    steps_this_turn?: number;
    max_steps?: number;
    tool_calls_this_turn?: number;
  };
  breakdown?: {
    system_prompt?: number;
    user_text?: number;
    assistant_text?: number;
    tool_arguments?: number;
    tool_results?: number;
    summary_segments?: number;
    discard_notice?: number;
    images?: number;
    structure_overhead?: number;
  };
  top_messages?: Array<{
    index?: number;
    role?: string;
    tokens?: number;
    share?: number;
    preview?: string;
    tool_name?: string | null;
    has_image?: boolean;
  }>;
  compression?: {
    enabled?: boolean;
    max_summary_segments?: number;
    segments?: unknown[];
    compressions_this_session?: number | null;
    truncations_this_session?: number | null;
  };
  limits?: { max_tool_calls_per_turn?: number; token_safety_margin?: number };
  calibration?: { kind?: string; margin?: number };
  warnings?: string[];
}

/** `/context` 的展示粒度（wire 上是字符串，未识别值按摘要处理） */
export type ContextMode = "summary" | "detail" | "json";

export function parseContextMode(raw: string): ContextMode {
  return raw === "detail" || raw === "json" ? raw : "summary";
}

/** 好坏轴分级（对齐框架 `ContextReport::level()` 判据；缺数据按 normal 不误报） */
export type ContextTone = "ok" | "warn" | "danger";

export function contextTone(r: ContextReport): { level: "normal" | "notice" | "warning" | "critical"; tone: ContextTone } {
  const p = r.usage?.threshold_pct ?? 0;
  if (p >= 1.0) return { level: "critical", tone: "danger" };
  if (p >= 0.85) return { level: "warning", tone: "danger" };
  if (p >= 0.6) return { level: "notice", tone: "warn" };
  return { level: "normal", tone: "ok" };
}

const n = (v: unknown, d = 0): number => (typeof v === "number" && Number.isFinite(v) ? v : d);

/** token 数缩写：≥1000 走 `k`（一位小数，剥 -0），否则原样 */
export function tokenK(v: number | undefined | null): string {
  const x = n(v);
  if (Math.abs(x) < 1000) return String(Math.round(x));
  const k = x / 1000;
  return `${k.toFixed(1).replace(/\.0$/, "")}k`;
}

/** 占比：窗口口径统一带 `≈`（估算红线①） */
export function contextPct(v: number | undefined | null): string {
  return `≈${Math.round(n(v) * 100)}%`;
}

/** 标题行：`≈42% · 27.4k / 65.5k tokens` */
export function contextHeadline(r: ContextReport): string {
  const u = r.usage ?? {};
  return `${contextPct(u.window_pct)} · ${tokenK(u.prompt_tokens)} / ${tokenK(r.context_window ?? u.context_window)} tokens`;
}

export interface ContextRow {
  label: string;
  value: string;
  /** 0..1，画 `.bar-line` 的条；无值时留空 */
  share?: number;
  tone?: ContextTone;
}

/**
 * 主体行。`summary` 给六行（占比、余量、还能撑几轮、本回合步数、本回合工具调用、
 * 对话规模）；`detail` 追加窗口构成与压缩状态。
 * 值全部现取现算自报告字段，格式化走本文件的 `tokenK` / `contextPct`。
 */
export function contextRows(r: ContextReport, mode: ContextMode): ContextRow[] {
  const u = r.usage ?? {};
  const c = r.conversation ?? {};
  const rows: ContextRow[] = [
    {
      label: "窗口占用",
      value: `${contextPct(u.window_pct)}（${tokenK(u.prompt_tokens)} / ${tokenK(r.context_window ?? u.context_window)}）`,
      share: clamp01(u.window_pct),
      tone: contextTone(r).tone,
    },
    {
      label: "截断阈值",
      value: `${tokenK(u.truncation_threshold)} tokens · 余 ${tokenK(u.headroom_to_threshold)}`,
      share: clamp01(u.threshold_pct),
      tone: toneByPct(u.threshold_pct),
    },
    {
      label: "还能撑",
      // null = 样本不足，框架刻意不给数——界面不许编一个「0 轮」或「∞」
      value: u.est_rounds_remaining == null ? "样本不足" : `约 ${u.est_rounds_remaining} 轮`,
    },
    {
      label: "本回合",
      value: `${n(c.steps_this_turn)} / ${n(c.max_steps, 20)} 步 · 工具 ${n(c.tool_calls_this_turn)} 次`,
    },
    {
      label: "对话规模",
      value: `${n(c.rounds)} 轮 · ${n(c.messages)} 条消息 · 工具调用 ${n(c.tool_calls)} 次`,
    },
    {
      label: "输出预留",
      // 分母里先扣掉的那块：解释「占比看着还低，却已经撑不了几轮」
      value: `${tokenK(u.output_reserve_tokens)} tokens · 每次响应先留`,
    },
  ];

  if (mode === "summary") return rows;

  const b = r.breakdown ?? {};
  const raw = n(u.estimated_raw_tokens);
  const comp = r.compression ?? {};
  rows.push(
    { label: "分桶合计", value: `${tokenK(raw)} tokens（九桶相加，含结构残差）` },
    { label: "系统提示词", value: tokenK(b.system_prompt), share: share(b.system_prompt, raw) },
    { label: "工具结果", value: tokenK(b.tool_results), share: share(b.tool_results, raw) },
    { label: "工具参数", value: tokenK(b.tool_arguments), share: share(b.tool_arguments, raw) },
    { label: "用户文本", value: tokenK(b.user_text), share: share(b.user_text, raw) },
    { label: "助手文本", value: tokenK(b.assistant_text), share: share(b.assistant_text, raw) },
    { label: "摘要段", value: tokenK(b.summary_segments), share: share(b.summary_segments, raw) },
    { label: "图片", value: tokenK(b.images), share: share(b.images, raw) },
    { label: "结构残差", value: tokenK(b.structure_overhead), share: share(b.structure_overhead, raw) },
    {
      label: "压缩状态",
      value: comp.enabled
        ? `已启用 · 本会话压缩 ${fmtOpt(comp.compressions_this_session)} 次 / 截断 ${fmtOpt(comp.truncations_this_session)} 次`
        : "未启用",
    },
    { label: "回合工具上限", value: String(n(r.limits?.max_tool_calls_per_turn, 30)) },
  );
  return rows;
}

/** 最大占用消息（detail 才有意义；summary 不给，避免聊天卡里塞长文本） */
export function contextTopMessages(r: ContextReport, limit = 5): Array<{ label: string; value: string; share: number }> {
  return (r.top_messages ?? []).slice(0, limit).map((m) => {
    const role = m.role ?? "message";
    const name = m.tool_name ? `（${m.tool_name}）` : "";
    const img = m.has_image ? " · 含图" : "";
    return {
      label: `#${n(m.index)} ${role}${name}${img}`,
      value: `${tokenK(m.tokens)} · ${Math.round(n(m.share) * 100)}%`,
      share: clamp01(m.share),
    };
  });
}

/**
 * 脚注（估算红线① + 分母可信度的如实交代）。返回多条时逐条渲染，永不为空。
 */
export function contextFootnote(r: ContextReport): string[] {
  const out: string[] = [];
  const heuristic = (r.calibration?.kind ?? "heuristic") !== "api_anchor";
  const margin = n(r.limits?.token_safety_margin, 1);
  out.push(
    heuristic
      ? `无 API 校准锚：以上 token 为启发式估算的安全上界${margin > 1 ? `（已含 ×${margin} 安全系数）` : ""}，是余量判断，不是账单`
      : `已按 API usage.prompt_tokens 校准；增量部分仍为估算`,
  );
  if (r.window_source === "defaulted") out.push("窗口大小未配置，按框架缺省估算——占比分母不可信，先看配置");
  for (const w of r.warnings ?? []) {
    const t = CONTEXT_WARNING_TEXT[w];
    if (t) out.push(t);
  }
  return out;
}

/** 中文告警文案（与框架 `ContextWarning::message()` 同源语义，跨宿主一致） */
export const CONTEXT_WARNING_TEXT: Record<string, string> = {
  truncation_armed: "已达截断阈值：下一步就会压缩或丢弃历史",
  approaching_truncation: "接近截断阈值：下一次工具结果可能触发压缩",
  calibration_stale: "校准已失效：数字为估算上界",
  summary_segments_full: "摘要段已达上限：继续增长将合并或丢弃最旧段",
  history_discarded: "更早的历史已被丢弃（不可恢复）",
  system_prompt_heavy: "系统提示词占比偏高（人格与技能注入是主要成本）",
  many_live_images: "仍有多张图片在上下文里：每次请求都会重复发送它们",
};

const clamp01 = (v: number | undefined) => Math.max(0, Math.min(1, n(v)));
const share = (part: number | undefined, total: number) => (total > 0 ? clamp01(n(part) / total) : undefined);
const fmtOpt = (v: number | null | undefined): string => (v == null ? "未记" : String(v));
const toneByPct = (v: number | undefined): ContextTone => {
  const p = n(v);
  return p >= 0.85 ? "danger" : p >= 0.6 ? "warn" : "ok";
};

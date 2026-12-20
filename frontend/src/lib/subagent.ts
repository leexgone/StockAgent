/**
 * 子智能体进展帧的展示投影（ADR-0034，robit 0.17.0 的 `subagent_update`）。
 *
 * 框架把 `SubAgentPhase` 渲染成**稳定的英文标签**下发（robit-web
 * `event.rs::subagent_phase_label`，它自己有钉该映射的用例），界面文案按
 * `CLAUDE.md` 中文约定在此翻一次。未知值原样透传：上游新增相位时这里不该
 * 猜中文，宁可露出英文原文——静默回落到某个已知标签才是说谎。
 */

/** robit 0.17.0 的六个相位（`SubAgentPhase` 全集）。 */
const PHASE_LABELS: Record<string, string> = {
  started: "已派发",
  activity: "进展",
  completed: "完成",
  failed: "失败",
  cancelled: "已终止",
  timeout: "超时",
};

/** 相位标签：已知取中文，未知（含空串）原样返回。 */
export function subagentPhaseLabel(raw: string): string {
  return PHASE_LABELS[raw] ?? raw;
}

/**
 * 一行通知文案 `[子智能体 a1b2 · 已派发] 已启动：核对行情口径`。
 * `label` / `summary` 框架侧已截断（≤60 / ≤200 字符），这里不再二次裁切；
 * 缺 id 或缺摘要时退化成更短的形状，不产出「[子智能体 · ]」这类残句。
 */
export function subagentNoticeText(input: {
  subagent_id?: string;
  label?: string;
  phase?: string;
  summary?: string;
}): string {
  const id = (input.subagent_id ?? "").trim();
  const phase = subagentPhaseLabel((input.phase ?? "").trim());
  // summary 缺省时退回 label（子的任务标题），两者皆空只留带相位的头部；
  // 相位为空（上游没给或新增未译的值被 trim 掉）时整段 `· 相位` 不出现，
  // 免得产出「[子智能体 · ]」这种残句。
  const detail = (input.summary ?? "").trim() || (input.label ?? "").trim();
  const who = id ? `子智能体 ${id}` : "子智能体";
  const head = phase ? `[${who} · ${phase}]` : `[${who}]`;
  return detail ? `${head} ${detail}` : head;
}

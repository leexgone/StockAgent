/**
 * 回合在途判定与取消回显（ADR-0031 / `07` C19，2026-12-01）。
 *
 * 纯函数，vitest 直测；不 import React、不碰 DOM。
 *
 * 为什么需要 `turnInFlight`：`busy` 只在**本标签页按下发送**时为 true，而 Web 通道的
 * 回合不只来自这里——15:05 盘后链会把 `/复盘` 注入同一个 Agent（`scheduler.rs` 的
 * ReviewTrigger），另一个标签页也能发起回合。那些情况下 SSE 的流式帧照样广播到本屏，
 * 但 `busy` 是 false，「取消」按钮就一直是禁用态：主人眼看着一段跑偏的回答往下滚，
 * 却按不动。所以按钮的可用性取自**线程里有没有在途条目**（未闭正文 / 未闭思考段 /
 * 没拿到结果的工具调用），那才是"这一轮还没完"的服务端事实在客户端的投影。
 *
 * `cancelNotice` 承担另一半：后端 202 与 409 说的是两件不同的事（真停了 / 根本没东西
 * 可停），旧实现无论哪种都回一句「已请求取消当前轮次」，属于拿承诺冒充动作。
 */
import type { ChatEntry } from "../components/ChatPanel";

/** robit-agent 取消回合时追加到流尾的固定标记（`agent.rs` 硬编码，与后端档案同源） */
export const CANCEL_MARKER = "[⏹ 已取消本回合，未继续调用工具]";

/**
 * 是否有在途回合。三条任一成立即算：
 * ① 本标签页刚发出去还没收口（`busy`）；
 * ② 有未定稿的助手正文段（含别的来源触发的回合——盘后 `/复盘`、第二个标签页）；
 * ③ 有未闭合的思考段，或未拿到结果的工具调用（工具正在跑，正是最想停的时刻）。
 *
 * 已知宽松面：异步工具（生图）的占位条目可能在整轮结束后仍没有结果，按钮于是继续
 * 可点——但误点的代价只是一句 409「当前没有进行中的回合」，是真话，不是假承诺。
 * 反过来把这种条目排除掉，就会在「工具批次正在跑」这个最该能停的窗口里禁着按钮。
 */
export function turnInFlight(entries: ChatEntry[], busy: boolean): boolean {
  if (busy) return true;
  return entries.some(
    (e) =>
      (e.kind === "assistant" && !e.done) ||
      (e.kind === "thinking" && !e.closed) ||
      (e.kind === "tool" && e.result === undefined),
  );
}

/** `/api/chat/cancel` 的回显：状态码 → 文案 + 是否算失败 */
export function cancelNotice(status: number): { text: string; error: boolean } {
  if (status === 202) {
    return {
      text: "已停止本回合：不再继续调用模型，尚未开跑的工具也不执行。正在执行的这批工具会跑完——程序没有进程级中断能力。",
      error: false,
    };
  }
  if (status === 409) return { text: "当前没有进行中的回合，没有需要停止的东西。", error: false };
  if (status === 503) return { text: "取消未生效：智能体已退出（重启服务后恢复）。", error: true };
  return { text: `取消请求失败：HTTP ${status}`, error: true };
}

/** 网络层失败（fetch 抛错/服务不可达）与状态码失败分开表达 */
export function cancelFetchFailure(cause: unknown): { text: string; error: true } {
  return { text: `取消请求没送出去：${String(cause)}`, error: true };
}

import { describe, expect, it } from "vitest";
import { HISTORY_PAGE, mergePrepend } from "./chatHistory";
import type { ChatMessageRow } from "../lib/chatHydrate";

function row(id: number): ChatMessageRow {
  return { id, session: "web", role: "assistant", text: `#${id}`, tool_json: null, ts: "2026-11-29 10:00" };
}

/**
 * 更早页前插合并（B18）：窗口升序、按档案行 id 去重、返回「本次真正加进来的行」
 * 供调用方水合前插——纯函数，不触网。
 */
describe("mergePrepend（会话档案翻页合并）", () => {
  it("更早页接到窗口顶部，顺序仍是升序", () => {
    const current = [row(11), row(12), row(13)];
    const { rows, added } = mergePrepend(current, [row(8), row(9), row(10)]);
    expect(rows.map((r) => r.id)).toEqual([8, 9, 10, 11, 12, 13]);
    expect(added.map((r) => r.id)).toEqual([8, 9, 10]);
  });

  it("重叠行丢弃（翻页期间并发 load()/新行落库也不重复渲染）", () => {
    const current = [row(11), row(12)];
    const { rows, added } = mergePrepend(current, [row(10), row(11), row(12)]);
    expect(rows.map((r) => r.id)).toEqual([10, 11, 12]);
    expect(added.map((r) => r.id)).toEqual([10]);
  });

  it("空页不改窗口、added 为空（到底时的空转保护）", () => {
    const current = [row(1), row(2)];
    const { rows, added } = mergePrepend(current, []);
    expect(added).toEqual([]);
    expect(rows).toEqual(current);
    expect(rows).not.toBe(current); // 新数组：调用方按不可变更新处理
  });

  it("空窗口直接落整页（首帧走 load()，这里只兜理论边界）", () => {
    const { rows, added } = mergePrepend([], [row(1), row(2)]);
    expect(rows.map((r) => r.id)).toEqual([1, 2]);
    expect(added.map((r) => r.id)).toEqual([1, 2]);
  });

  it("页长与后端 HistoryQuery 缺省一致", () => {
    expect(HISTORY_PAGE).toBe(100);
  });
});

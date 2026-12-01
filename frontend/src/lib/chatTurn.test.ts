import { describe, expect, it } from "vitest";

import type { ChatEntry } from "../components/ChatPanel";
import { CANCEL_MARKER, cancelFetchFailure, cancelNotice, turnInFlight } from "./chatTurn";

/** 造条目用的最小形态（类型齐全，避免在测试里写 as any） */
const assistant = (text: string, done: boolean): ChatEntry => ({ kind: "assistant", text, done });
const thinking = (closed: boolean): ChatEntry => ({ kind: "thinking", text: "想", closed });
const tool = (id: string, result?: { ok: boolean; content: string }): ChatEntry => ({
  kind: "tool",
  id,
  name: "calc_advice",
  args: "{}",
  ...(result ? { result } : {}),
});
const user = (text: string): ChatEntry => ({ kind: "user", text });
const notice = (text: string): ChatEntry => ({ kind: "notice", level: "info", text });
const receipt = (): ChatEntry => ({ kind: "context", report: {}, mode: "summary" });

describe("turnInFlight（取消按钮的可用性）", () => {
  it("空闲且线程收口 → 不可用", () => {
    const rows: ChatEntry[] = [user("看看茅台"), assistant("结论：持有", true), tool("t1", { ok: true, content: "{}" })];
    expect(turnInFlight(rows, false)).toBe(false);
  });

  it("本标签页在发送中（busy）→ 可用", () => {
    expect(turnInFlight([], true)).toBe(true);
  });

  it("未定稿正文段 → 可用（别的来源触发的回合也拦不住主人按停止）", () => {
    // 15:05 盘后链注入 /复盘、或第二个标签页发的回合：本屏 busy=false 但流在走
    expect(turnInFlight([assistant("归因写到一半", false)], false)).toBe(true);
  });

  it("未闭合思考段 → 可用", () => {
    expect(turnInFlight([thinking(false)], false)).toBe(true);
    expect(turnInFlight([thinking(true)], false)).toBe(false);
  });

  it("工具在跑（结果未到）→ 可用，这是最该能停的窗口", () => {
    expect(turnInFlight([user("跑一遍建议"), tool("t9")], false)).toBe(true);
    expect(turnInFlight([tool("t9", { ok: true, content: "{}" })], false)).toBe(false);
  });

  it("通知与 /context 回执不算在途回合", () => {
    expect(turnInFlight([notice("已归档"), receipt()], false)).toBe(false);
  });

  it("空线程不崩", () => {
    expect(turnInFlight([], false)).toBe(false);
  });
});

describe("cancelNotice（202 / 409 / 503 说的是三件事）", () => {
  it("202 明说「这批工具会跑完」，不许暗示立即中断", () => {
    const n = cancelNotice(202);
    expect(n.error).toBe(false);
    expect(n.text).toContain("已停止本回合");
    expect(n.text).toContain("会跑完");
  });

  it("409 如实说没东西可停，不当失败报", () => {
    const n = cancelNotice(409);
    expect(n.error).toBe(false);
    expect(n.text).toContain("没有进行中的回合");
  });

  it("503 与未知状态码算失败", () => {
    expect(cancelNotice(503).error).toBe(true);
    expect(cancelNotice(500).error).toBe(true);
    expect(cancelNotice(500).text).toContain("HTTP 500");
  });

  it("网络层失败单独表达", () => {
    const n = cancelFetchFailure(new Error("offline"));
    expect(n.error).toBe(true);
    expect(n.text).toContain("offline");
  });
});

describe("CANCEL_MARKER", () => {
  it("与框架 agent.rs 的流尾标记逐字一致（后端档案注释同一处）", () => {
    expect(CANCEL_MARKER).toBe("[⏹ 已取消本回合，未继续调用工具]");
  });
});

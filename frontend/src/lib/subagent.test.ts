import { describe, expect, it } from "vitest";

import { subagentNoticeText, subagentPhaseLabel } from "./subagent";

describe("subagentPhaseLabel", () => {
  it("翻译 robit 0.17.0 的六个相位", () => {
    // 上游把这份英文标签钉成稳定契约（robit-web event.rs 同有用例），
    // 这里逐位核对：漏一条 = 界面上冒出英文。
    expect(subagentPhaseLabel("started")).toBe("已派发");
    expect(subagentPhaseLabel("activity")).toBe("进展");
    expect(subagentPhaseLabel("completed")).toBe("完成");
    expect(subagentPhaseLabel("failed")).toBe("失败");
    expect(subagentPhaseLabel("cancelled")).toBe("已终止");
    expect(subagentPhaseLabel("timeout")).toBe("超时");
  });

  it("未知相位原样透传，不猜中文", () => {
    expect(subagentPhaseLabel("paused")).toBe("paused");
    expect(subagentPhaseLabel("")).toBe("");
  });
});

describe("subagentNoticeText", () => {
  it("里程碑行 = 带 id 与相位的头部 + 框架摘要", () => {
    expect(
      subagentNoticeText({
        subagent_id: "a1b2",
        label: "核对行情口径",
        phase: "started",
        summary: "已启动：核对行情口径",
      }),
    ).toBe("[子智能体 a1b2 · 已派发] 已启动：核对行情口径");
  });

  it("缺摘要时退回任务标题，两者皆空只留头部", () => {
    expect(subagentNoticeText({ subagent_id: "a1b2", label: "调研", phase: "completed" })).toBe(
      "[子智能体 a1b2 · 完成] 调研",
    );
    expect(subagentNoticeText({ subagent_id: "a1b2", phase: "activity" })).toBe(
      "[子智能体 a1b2 · 进展]",
    );
    expect(subagentNoticeText({ phase: "activity" })).toBe("[子智能体 · 进展]");
  });

  it("空串字段不产出残句（不带孤立分隔符）", () => {
    const text = subagentNoticeText({ subagent_id: "  ", label: "  ", summary: "  ", phase: "  " });
    expect(text).toBe("[子智能体]");
    expect(text).not.toContain("·");
  });
});

import { describe, expect, it } from "vitest";
import { maskChatId } from "./mask";

describe("maskChatId（会话绑定展示脱敏）", () => {
  it("微信 ilink id：留前 4 + ****，保留 @domain", () => {
    expect(maskChatId("private:abcd1234efgh5678@im.wechat")).toBe("private:abcd****@im.wechat");
  });

  it("QQ 群号：纯数字留前 2 后 2", () => {
    expect(maskChatId("group:123456789")).toBe("group:12****89");
  });

  it("QQ 私聊号同规则", () => {
    expect(maskChatId("private:123456789")).toBe("private:12****89");
  });

  it("短 id（≤4 字符）全掩", () => {
    expect(maskChatId("group:1234")).toBe("group:****");
    expect(maskChatId("private:ab12")).toBe("private:****");
  });

  it("飞书单聊 user:{open_id}：留通道前缀与 ou_ 标记，中段掩", () => {
    // 规则是「非纯数字留前 4」：`ou_1` 四字符含 ou_ 标记（单聊/群聊的可读信号）
    expect(maskChatId("user:ou_1a2b3c4d5e6f")).toBe("user:ou_1****");
  });

  it("飞书群聊 chat:{chat_id}：同规则（键存在，首发不放行绑定，ADR-0033 D6）", () => {
    expect(maskChatId("chat:oc_9f8e7d6c5b4a")).toBe("chat:oc_9****");
  });

  it("无前缀兜底同规则掩码", () => {
    expect(maskChatId("bare-id-long")).toBe("bare****");
  });

  it("空串原样返回", () => {
    expect(maskChatId("")).toBe("");
  });
});
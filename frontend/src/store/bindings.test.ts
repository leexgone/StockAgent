import { describe, expect, it } from "vitest";
import { bindingBlocked, kindForChatId, PRIVATE_ONLY_CHANNELS } from "./bindings";

describe("kindForChatId（待绑定一键绑定的类型推断，ADR-0017 D3 补记）", () => {
  it("group: 前缀 → 群聊（QQ）", () => {
    expect(kindForChatId("group:ABC123")).toBe("group");
  });

  it("private: 前缀 → 私聊", () => {
    expect(kindForChatId("private:ABC123")).toBe("private");
  });

  it("微信 ilink id（private:…@im.wechat）恒私聊", () => {
    expect(kindForChatId("private:wx_demo_user@im.wechat")).toBe("private");
  });

  it("飞书 user:{open_id} → 私聊，chat:{chat_id} → 群聊（ADR-0033 前缀即寻址协议）", () => {
    expect(kindForChatId("user:ou_1a2b3c4d5e6f")).toBe("private");
    expect(kindForChatId("chat:oc_9f8e7d6c5b4a")).toBe("group");
  });

  it("无前缀兜底私聊（不臆造群聊）", () => {
    expect(kindForChatId("bare-id")).toBe("private");
    expect(kindForChatId("")).toBe("private");
  });
});

describe("bindingBlocked（私聊限定通道的绑定闸门，ADR-0033 D6 / `07` C26）", () => {
  it("微信与飞书只放私聊", () => {
    expect([...PRIVATE_ONLY_CHANNELS].sort()).toEqual(["feishu", "wechat"]);
    expect(bindingBlocked("feishu", "chat:oc_9f8e7d6c5b4a")).toBe(true);
    expect(bindingBlocked("feishu", "user:ou_1a2b3c4d5e6f")).toBe(false);
    expect(bindingBlocked("wechat", "private:wx_demo_user@im.wechat")).toBe(false);
  });

  it("QQ 群聊照放；非 IM 通道词汇不误伤", () => {
    expect(bindingBlocked("qq", "group:ABC123")).toBe(false);
    expect(bindingBlocked("agent", "group:1")).toBe(false);
  });
});
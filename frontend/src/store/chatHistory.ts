/**
 * Web 会话档案 store（T4/ADR-0011）：服务端 chat_messages 是唯一真值。
 *
 * 语义（docs/02 chat 展示口径）：
 * - `rows=null` = **尚未取到**（首帧/失败）——ChatPanel 回落 localStorage 缓存
 *   （缓存只在服务端不可达时作只读展示，不再当会话真值）；
 * - `rows=[]` = 服务端确认档案为空（新会话/已重置）——照常水合为空线程，
 *   缓存被真值覆盖；
 * - `reset()`：POST /api/chat/reset——**服务端清档案 + 通知 agent 清内存历史**；
 *   失败返回 false，调用方不得先清本地缓存（本地不该比真值先消失）。
 *
 * 分页（B18，2026-11-29）：首屏只取最近 `HISTORY_PAGE` 行（工具行的 tool_json
 * 是大头，全量水合是慢性病），更早的按 `before_id` 游标向上翻页——`hasMore` 驱动
 * 顶部「查看更早消息」入口，`loadOlder()` 把上一页**前插**进 rows（窗口单调变长，
 * 新条目永不因翻页消失）。存储零改动：不动截断落库（ADR-0011 档案完整性语义）。
 */

import { create } from "zustand";
import { api, apiErrorMessage } from "../api/client";
import type { ChatMessageRow } from "../lib/chatHydrate";

/** 每页行数：与后端 `HistoryQuery.limit` 缺省同值（1–500），翻页沿用同页长 */
export const HISTORY_PAGE = 100;

/**
 * 前插合并（纯函数，vitest 直测）：把更早的一页按升序接到窗口顶部，按档案行 id 去重。
 * 翻页期间若有并发 `load()` 或新行落库，宁可少一行也不重复渲染同一条消息。
 */
export function mergePrepend(
  current: ChatMessageRow[],
  older: ChatMessageRow[],
): { rows: ChatMessageRow[]; added: ChatMessageRow[] } {
  const have = new Set(current.map((r) => r.id));
  const added = older.filter((r) => !have.has(r.id));
  return { rows: [...added, ...current], added };
}

interface ChatHistoryState {
  /** null = 未就绪/不可达（走缓存降级）；[] = 服务端确认空档案。升序窗口（旧→新） */
  rows: ChatMessageRow[] | null;
  /** 还有更早的档案行（配 before_id 翻页）——驱动「查看更早消息」入口 */
  hasMore: boolean;
  /** 正在向上翻页（按钮置灰用，不阻塞新消息流） */
  loadingOlder: boolean;
  loaded: boolean;
  error: string | null;
  load: () => Promise<void>;
  /**
   * 向更早翻一页（游标 = 当前窗口最旧一行 id）。返回**本次新前插的行**（升序），
   * 供调用方水合前插；无可翻内容/失败返回 null（失败同时写 error，不谎报）。
   */
  loadOlder: () => Promise<ChatMessageRow[] | null>;
  reset: () => Promise<boolean>;
}

export const useChatHistory = create<ChatHistoryState>((set) => ({
  rows: null,
  hasMore: false,
  loadingOlder: false,
  loaded: false,
  error: null,

  async load() {
    const prev = useChatHistory.getState().rows;
    const { data, error } = await api.GET("/api/chat/history", {
      params: { query: { limit: HISTORY_PAGE } },
    });
    if (data) {
      const fresh = data.messages;
      // 已向上翻过页时保留更早那段窗口（id 小于新页最旧行 = 纯更早，档案只增不改），
      // 否则「重进屏再 load()」会把翻页成果覆盖回最近一页，翻页游标也就会倒流重复取。
      const kept = prev && fresh.length ? prev.filter((r) => r.id < fresh[0].id) : [];
      set({
        rows: kept.length ? [...kept, ...fresh] : fresh,
        hasMore: data.has_more || kept.length > 0,
        loaded: true,
        error: null,
      });
    } else {
      // 取不到 = 维持 null：ChatPanel 用本地缓存只读展示，不假装档案是空的
      set({ loaded: true, error: apiErrorMessage(error, "读取会话档案失败（回退本机缓存展示）") });
    }
  },

  async loadOlder() {
    const { rows, loadingOlder } = useChatHistory.getState();
    if (loadingOlder || !rows || rows.length === 0) return null;
    set({ loadingOlder: true });
    const { data, error } = await api.GET("/api/chat/history", {
      params: { query: { limit: HISTORY_PAGE, before_id: rows[0].id } },
    });
    set({ loadingOlder: false });
    if (!data) {
      set({ error: apiErrorMessage(error, "读取更早会话档案失败") });
      return null;
    }
    const { rows: merged, added } = mergePrepend(rows, data.messages);
    set({ rows: merged, hasMore: data.has_more, error: null });
    return added;
  },

  async reset() {
    const { data, error } = await api.POST("/api/chat/reset", {});
    if (data) {
      // 档案已清：窗口与翻页状态一起归零（否则「查看更早」指向已删除的游标）
      set({ rows: [], hasMore: false, loadingOlder: false, error: null });
      return true;
    }
    set({ error: apiErrorMessage(error, "清空服务端档案失败") });
    return false;
  },
}));

/**
 * 日线 store（P5-T2 dashboard 屏起）：缓存 GET /api/market/kline/{symbol} 的
 * bar 序列，key = symbol + 窗口 + with_today（同参数命中缓存不重复打 sidecar；
 * sidecar 侧另有 300s TTL 缓存双保险）。消费方：dashboard 迷你走势线（spark）
 * 与沪深 300 基准序列，analysis 屏 K 线卡后续复用（ADR-0008 按域建 store）。
 *
 * 只缓存 payload，不做任何加工——归一/对齐/指标全部在消费侧或 domain 纯函数。
 *
 * fan-out 闸门（B17，2026-11-29）：一屏十几个 kline 齐发（`Promise.all` 式并发）
 * 会撞上侧车正在跑的 `refresh_quotes` 全量爬取（实测 37s），请求排队打满服务端
 * 10s 行情探针超时 → 整屏 503。故批量取数一律走 `loadMany` 的分批池（并发上限
 * 4），并把**基准排队列首位**——诊断屏的 bench_* 系数依赖它，先出数先可用。
 * 不做服务端信号量（只会把超时变排队）、不做侧车多 worker（限频/熔断是进程内
 * 状态，多 worker = 上游 QPS 成倍放大），拍板见 `07` B17。
 */

import { create } from "zustand";
import { api, apiErrorMessage } from "../api/client";
import type { components } from "../api/schema";

export type KlineBar = components["schemas"]["KlineBar"];

export interface KlineQuery {
  /** 起始 YYYY-MM-DD（缺省 = sidecar 默认窗口 400 天） */
  start?: string;
  end?: string;
  /** true = 盘中用实时行情合成当日 bar（04 附录 B，非定稿） */
  withToday?: boolean;
}

/** 缓存键：同 symbol 不同窗口/合成语义分开存 */
export function klineKey(symbol: string, q: KlineQuery = {}): string {
  return `${symbol}|${q.start ?? ""}|${q.end ?? ""}${q.withToday ? "|t" : ""}`;
}

/** 批量取数的一个目标（队列顺序 = 发起优先级：基准放首位） */
export interface KlineTarget {
  symbol: string;
  q?: KlineQuery;
}

/** fan-out 并发上限（B17）：侧车单进程限频器扛不住十几路齐发 */
export const KLINE_CONCURRENCY = 4;

/**
 * 固定 lane 的分批池（纯函数，vitest 直测）：至多 `concurrency` 条通道各取队列
 * 一项，完成一项再取下一项——队列顺序即发起顺序，慢请求只堵住自己那条 lane。
 * worker 抛错不中断其余项（错误由 worker 自行记录，这里是编排不是策略）。
 */
export async function runPool<T>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  const cap = Number.isFinite(concurrency) ? Math.floor(concurrency) : 1;
  const lanes = Math.max(1, Math.min(Math.max(1, cap), items.length));
  let cursor = 0;
  const lane = async () => {
    while (cursor < items.length) {
      const item = items[cursor++];
      try {
        await worker(item);
      } catch {
        /* 单项失败不影响其余（store 侧已把失败写进 errors 表） */
      }
    }
  };
  await Promise.all(Array.from({ length: lanes }, lane));
}

interface KlineState {
  /** key = klineKey(...)；缺键 = 未取到（加载中或失败，见 errors） */
  series: Record<string, KlineBar[]>;
  errors: Record<string, string>;
  /** 取一个 symbol（缓存命中即返回）；StrictMode 双挂载靠 in-flight 表去重 */
  load: (symbol: string, q?: KlineQuery) => Promise<void>;
  /** 顶栏手动刷新：跳过缓存重取 */
  reload: (symbol: string, q?: KlineQuery) => Promise<void>;
  /**
   * 批量取数（B17）：并发上限内按队列顺序分批，队列首位先发起（基准优先）。
   * `force` = 跳过缓存重取（顶栏手动刷新）；命中缓存/在途的项直接并入，不双发。
   */
  loadMany: (targets: readonly KlineTarget[], opts?: { force?: boolean; concurrency?: number }) => Promise<void>;
}

const inflight = new Map<string, Promise<void>>();

export const useKline = create<KlineState>((set) => {
  async function fetchInto(key: string, symbol: string, q: KlineQuery) {
    const { data, error } = await api.GET("/api/market/kline/{symbol}", {
      params: {
        path: { symbol },
        query: { start: q.start, end: q.end, with_today: q.withToday },
      },
    });
    inflight.delete(key);
    if (data) {
      set((s) => ({ series: { ...s.series, [key]: data.kline }, errors: { ...s.errors, [key]: "" } }));
    } else {
      // 失败如实记录；旧缓存保留（宁旧不假），消费侧对空序列已有防御
      set((s) => ({ errors: { ...s.errors, [key]: apiErrorMessage(error, "日线读取失败") } }));
    }
  }

  function start(key: string, symbol: string, q: KlineQuery): Promise<void> {
    const p = fetchInto(key, symbol, q);
    inflight.set(key, p);
    return p;
  }

  /** load/reload/loadMany 的同一实现：force=false 命中缓存即跳过，在途永不双发 */
  function ensure(symbol: string, q: KlineQuery, force: boolean): Promise<void> {
    const key = klineKey(symbol, q);
    const running = inflight.get(key);
    if (running) return running;
    if (!force && useKline.getState().series[key]) return Promise.resolve();
    return start(key, symbol, q);
  }

  return {
    series: {},
    errors: {},

    async load(symbol, q = {}) {
      await ensure(symbol, q, false);
    },

    async reload(symbol, q = {}) {
      await ensure(symbol, q, true);
    },

    async loadMany(targets, opts = {}) {
      const force = opts.force ?? false;
      const concurrency = opts.concurrency ?? KLINE_CONCURRENCY;
      // 非 force 时缓存命中的项就地摘掉，队列里只剩真正要发的请求（lane 不空转）
      const { series } = useKline.getState();
      const pending = force ? targets : targets.filter((t) => !series[klineKey(t.symbol, t.q ?? {})]);
      await runPool(pending, concurrency, (t) => ensure(t.symbol, t.q ?? {}, force));
    },
  };
});

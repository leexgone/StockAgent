import { beforeEach, describe, expect, it, vi } from "vitest";
import { klineKey, runPool, useKline, KLINE_CONCURRENCY } from "./kline";

// api client 打桩：store 侧 loadMany 用例只观测「在途并发与发起顺序」，不触网
vi.mock("../api/client", () => ({
  api: { GET: vi.fn() },
  apiErrorMessage: (err: unknown, fallback: string) =>
    err && typeof err === "object" && "message" in err ? String((err as { message: string }).message) : fallback,
}));

import { api } from "../api/client";

const GET = api.GET as unknown as ReturnType<typeof vi.fn>;

/** 一根够用的 bar（形状照 KlineBar；测试只数请求不校验行情） */
const BAR = { date: "2026-11-29", open: 1, high: 1, low: 1, close: 1, volume: 1, amount: 1 };

/**
 * 打桩实现：记录发起顺序与在途并发峰值，每个请求延迟 `ms` 模拟侧车排队。
 * 返回观测器（started/peak/calls）。
 */
function instrumented(ms = 2) {
  const obs = { started: [] as string[], peak: 0, inFlight: 0, calls: 0 };
  GET.mockImplementation(async (_path: string, opts?: { params?: { path?: { symbol?: string } } }) => {
    obs.calls += 1;
    obs.started.push(String(opts?.params?.path?.symbol ?? ""));
    obs.inFlight += 1;
    obs.peak = Math.max(obs.peak, obs.inFlight);
    await new Promise((r) => setTimeout(r, ms));
    obs.inFlight -= 1;
    return { data: { kline: [BAR] }, error: undefined };
  });
  return obs;
}

/**
 * fan-out 分批池（B17）：侧车单进程限频器扛不住十几个 kline 齐发——池的契约就三条
 * 「并发有上限、队列顺序即发起顺序、单项失败不连坐」，纯函数直测不触网。
 */
describe("runPool（kline fan-out 并发闸门，B17）", () => {
  it("在途并发不超过上限，且严格按队列顺序发起（首位 = 基准）", async () => {
    const items = Array.from({ length: 11 }, (_, i) => `s${i}`);
    const gates = items.map(() => {
      let resolve!: () => void;
      const promise = new Promise<void>((r) => (resolve = r));
      return { promise, resolve };
    });
    const started: number[] = [];
    let inFlight = 0;
    let peak = 0;

    const p = runPool(
      items.map((s, i) => ({ s, i })),
      4,
      async ({ i }) => {
        started.push(i);
        inFlight += 1;
        peak = Math.max(peak, inFlight);
        await gates[i].promise;
        inFlight -= 1;
      },
    );

    // 首波同步铺满 4 条 lane，且恰是队列前 4 项（基准优先发起靠的就是这条）
    expect(started).toEqual([0, 1, 2, 3]);
    expect(peak).toBe(4);

    for (const g of gates) g.resolve();
    await p;

    expect(peak).toBeLessThanOrEqual(4);
    expect(started).toEqual(items.map((_, i) => i)); // 严格 FIFO：发起序 == 队列序
  });

  it("单项 worker 抛错不连坐：其余项照常跑完", async () => {
    const done: number[] = [];
    await runPool([1, 2, 3, 4], 2, async (n) => {
      if (n === 2) throw new Error("sidecar 503");
      done.push(n);
    });
    expect(done.sort()).toEqual([1, 3, 4]);
  });

  it("空队列与非法并发都安全（不死锁、不 0 lane）", async () => {
    let calls = 0;
    await runPool([], 4, async () => {
      calls += 1;
    });
    expect(calls).toBe(0);

    for (const bad of [0, -1, Number.NaN]) {
      const seen: number[] = [];
      await runPool([1, 2, 3], bad, async (n) => {
        seen.push(n);
      });
      expect(seen).toEqual([1, 2, 3]); // 退化成串行也要跑完
    }
  });

  it("并发上限缺省 4（与 B17 拍板一致）", () => {
    expect(KLINE_CONCURRENCY).toBe(4);
  });
});

describe("useKline.loadMany（store 侧真并发闸门，B17）", () => {
  beforeEach(() => {
    useKline.setState({ series: {}, errors: {} });
    GET.mockReset();
  });

  it("13 路 kline：在途不超上限、基准首位先发起、全部落缓存", async () => {
    const obs = instrumented();
    const symbols = ["sh000300", ...Array.from({ length: 12 }, (_, i) => `sh6000${i}`)];
    await useKline.getState().loadMany(symbols.map((symbol) => ({ symbol, q: { withToday: true } })));

    expect(obs.calls).toBe(symbols.length);
    expect(obs.started[0]).toBe("sh000300"); // bench_* 系数依赖它，先出数先可用
    expect(obs.peak).toBeLessThanOrEqual(KLINE_CONCURRENCY);
    expect(obs.peak).toBeGreaterThan(1); // 确实在跑并发，没退化成串行
    expect(Object.keys(useKline.getState().series)).toHaveLength(symbols.length);
  });

  it("第二遍全命中缓存零请求；force（顶栏刷新）重取但仍限并发", async () => {
    GET.mockImplementation(async () => ({ data: { kline: [BAR] }, error: undefined }));
    const targets = [{ symbol: "sh000300" }, { symbol: "sh600519" }, { symbol: "sz000001" }];

    await useKline.getState().loadMany(targets);
    expect(GET).toHaveBeenCalledTimes(3);
    GET.mockClear();

    await useKline.getState().loadMany(targets); // 缓存命中不重复打 sidecar
    expect(GET).not.toHaveBeenCalled();

    const obs = instrumented();
    await useKline.getState().loadMany(targets, { force: true, concurrency: 2 });
    expect(obs.calls).toBe(3);
    expect(obs.peak).toBeLessThanOrEqual(2);
  });

  it("同一 symbol 在途时不双发（StrictMode 双挂载同形）", async () => {
    const obs = instrumented(5);
    const targets = [{ symbol: "sh600519", q: { withToday: true } }];
    const a = useKline.getState().loadMany(targets);
    const b = useKline.getState().loadMany(targets);
    await Promise.all([a, b]);
    expect(obs.calls).toBe(1);
  });

  it("失败如实记 errors、不写 series（宁旧不假），且不阻断其余项", async () => {
    GET.mockImplementation(async (_path: string, opts?: { params?: { path?: { symbol?: string } } }) => {
      const sym = String(opts?.params?.path?.symbol ?? "");
      if (sym === "sh600519") return { data: undefined, error: { message: "行情服务不可用" } };
      return { data: { kline: [BAR] }, error: undefined };
    });
    await useKline.getState().loadMany([{ symbol: "sh600519" }, { symbol: "sh600000" }]);

    expect(useKline.getState().errors[klineKey("sh600519", {})]).toBe("行情服务不可用");
    expect(useKline.getState().series[klineKey("sh600519", {})]).toBeUndefined();
    expect(useKline.getState().series[klineKey("sh600000", {})]).toEqual([BAR]); // 连坐没有发生
  });
});

describe("klineKey", () => {
  it("窗口与当日合成都进键，同 symbol 不同语义分开缓存", () => {
    expect(klineKey("sh000300")).toBe("sh000300||");
    expect(klineKey("sh000300", { start: "2026-01-01", withToday: true })).toBe("sh000300|2026-01-01||t");
    expect(klineKey("sh600519", { withToday: true })).toBe("sh600519|||t");
    expect(klineKey("sh600519")).not.toBe(klineKey("sh600519", { withToday: true }));
  });
});

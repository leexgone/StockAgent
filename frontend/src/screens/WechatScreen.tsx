import { useEffect, useRef, useState } from "react";
import { IconChat, IconChevronRight, IconFeishu, IconGrid, IconWechat } from "../components/Icons";
import { maskChatId } from "../lib/mask";
import { channelLabel, pushKindLabel } from "../lib/pushKind";
import {
  bindingBlocked,
  kindForChatId,
  PRIVATE_ONLY_CHANNELS,
  useBindings,
  type ChannelBindingRow,
  type PendingAttempt,
} from "../store/bindings";
import { useHealth } from "../store/health";
import { usePushLog } from "../store/push_log";
import { useUi } from "../store/ui";

/**
 * 助理接入（wechat 屏，P5-T2 收尾 / ADR-0017，C4 关闭；P7-T29 补飞书通道 / ADR-0033）
 * —— 对照基准 design/wechat.html（冻结原型，服务号语义作废，生产形态见 docs/02 wechat 段）。
 * 屏名「助理接入」，URL 仍 /wechat（是否更名见 `07` C27，未拍板）。
 *
 * 五卡生产形态（原 preview「推送长这样」样例卡 2026-11-28 移除——纯展示、
 * 无操作、不承担真值留档，推送真实形态以 log 卡 push_log 原样 detail 为准）：
 * - channel：微信 / 飞书 / QQ / Web 四行状态**只读**（启用开关在服务器配置文件，
 *   拍板⑤⑥；online 与 enabled 区分「离线」与「未启用」，ADR-0017 D6）；无 switch、无「测一下」。
 * - push：**固定规则**——如实列三条真实推送（预警 / 15:05 盘后数字摘要 / 手动问答转发）。
 *   订阅体系（6 类/时段/静音）2026-11-29 拍板**不做**（C15 关闭，功能已够）：无开关、
 *   无占位控件，减少推送的正路是调止损止盈或移除标的（03 §12 判定序 + 同日同类去重）。
 * - config：**逐通道小节**（ADR-0033 D3——三通道凭据形态根本不同，共用一张卡会说谎）：
 *   微信 = 扫码 state 文件 + 停服登录约定；飞书 = 配置文件 + env、无登录步骤、
 *   同 app_id 单实例纪律。两者都脱敏只读，界面不显示任何 token/secret 值。
 * - bind：**通道无关白名单管理**——待绑定会话自动列出（D3 补记：未绑定来消息入
 *   观察队列，一键绑定，不用抄日志）+ 绑定/解绑（两步确认弹窗）/手工表单兜底；
 *   chat_id 默认掩码脱敏、逐行「查看/收起」切换（lib/mask，展示层投影不动 API 真值）；
 *   **kind 与可绑通道走能力表**（store/bindings 的 PRIVATE_ONLY_CHANNELS：微信协议
 *   无群，飞书群聊首发不放行 ADR-0033 D6）；扫码不上 Web（登录 = 部署侧 CLI）。
 *   待绑定区可折叠（含下方手工表单与说明整块）：空则默认收缩成一行、有新会话自动展开（见 pendingOpen）。
 * - log：最近 6 条全通道 push_log（detail 原样，ok=1 只表示已受理，03 §12）。
 *
 * 纪律：B5 状态色（在线/已绑定 = --ok 绿，绝不用红）；--accent ≤2（仅绑定提交）；
 * 空账户五卡不报错；屏内 60s 轮询（卸载清理，不加全局负载）。
 */

/** 手工绑定表单可选通道（与 channel_bindings.channel 词汇同源） */
type BindChannel = "wechat" | "feishu" | "qq";

/**
 * 通道状态 pill（B5 纪律：在线一律 --ok 绿、绝不用红；「未启用」是 plain 不是异常）。
 * 与接入通道卡的三态判定同源，配置卡逐通道小节复用它（ADR-0033 D3）。
 */
function statusPill(enabled?: boolean, online?: boolean, loaded = false) {
  if (!loaded) return <span className="pill plain">…</span>;
  if (online) return <span className="pill ok">在线</span>;
  if (enabled) return <span className="pill warn">离线</span>;
  return <span className="pill plain">未启用</span>;
}

export default function WechatScreen() {
  const health = useHealth((s) => s.health);
  const rows = useBindings((s) => s.rows);
  const pending = useBindings((s) => s.pending);
  const bindingsLoaded = useBindings((s) => s.loaded);
  const bindingsError = useBindings((s) => s.error);
  const pushRows = usePushLog((s) => s.rows);

  const toast = (m: string) => useUi.getState().pushToast(m);

  // 绑定表单（私聊限定通道 wechat/feishu 的 kind 锁死 private——ADR-0033 D6）
  const [channel, setChannel] = useState<BindChannel>("wechat");
  const [chatId, setChatId] = useState("");
  const [kind, setKind] = useState<"private" | "group">("private");
  const [label, setLabel] = useState("");
  const [busy, setBusy] = useState(false);
  // 解绑两步确认弹窗（镜像原型 unbind-modal，Esc/scrim 可关）
  const [unbindTarget, setUnbindTarget] = useState<ChannelBindingRow | null>(null);
  // chat_id 展示脱敏：默认掩码，逐行「查看/收起」；组件态离屏即复位回掩码
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  // 待绑定会话折叠：无事项默认收缩；有新会话进来（计数增长，含首载 0→n）自动展开，
  // 用户手动收起后同批不再强开（60s 轮询重复触发不算「新」）
  const [pendingOpen, setPendingOpen] = useState(false);
  const prevPendingCount = useRef(0);
  useEffect(() => {
    if (pending.length > prevPendingCount.current) setPendingOpen(true);
    prevPendingCount.current = pending.length;
  }, [pending.length]);
  const idKey = (ch: string, id: string) => `${ch}:${id}`;
  const toggleReveal = (key: string) => setRevealed((s) => ({ ...s, [key]: !s[key] }));

  useEffect(() => {
    const loadAll = () => {
      void useBindings.getState().load();
      void useBindings.getState().loadPending();
      void useHealth.getState().load();
      void usePushLog.getState().load();
    };
    loadAll();
    const t = setInterval(loadAll, 60_000);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    if (!unbindTarget) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setUnbindTarget(null);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [unbindTarget]);

  // 私聊限定通道（store/bindings 的 PRIVATE_ONLY_CHANNELS 单一判定源）：
  // 微信 = 协议无群；飞书 = 群聊键存在但首发不放行（多成员共享无沙箱工具面，ADR-0033 D6）
  const privateOnly = PRIVATE_ONLY_CHANNELS.has(channel);
  const effKind = privateOnly ? "private" : kind;

  const doBind = async () => {
    const id = chatId.trim();
    if (!id) {
      toast("请填写 chat_id（先给 bot 发一条消息，从服务端日志抄录）");
      return;
    }
    setBusy(true);
    const ok = await useBindings.getState().bind({
      channel,
      chat_id: id,
      kind: effKind,
      ...(label.trim() ? { label: label.trim() } : {}),
    });
    setBusy(false);
    if (ok) {
      toast(`已绑定 ${channelLabel(channel)} 会话 ${maskChatId(id)}`);
      setChatId("");
      setLabel("");
    }
  };

  // 待绑定一键绑定（D3 补记：观察自动化、授权仍人工——点击是主人的明示动作；
  // kind 由 chat_id 前缀推断，微信恒 private）
  const bindPending = async (p: PendingAttempt) => {
    const ok = await useBindings.getState().bind({
      channel: p.channel,
      chat_id: p.chat_id,
      kind: kindForChatId(p.chat_id),
    });
    if (ok) toast(`已绑定 ${channelLabel(p.channel)} 会话 ${maskChatId(p.chat_id)}，现在发消息即可应答`);
  };

  const doUnbind = async () => {
    if (!unbindTarget) return;
    const t = unbindTarget;
    setUnbindTarget(null);
    const ok = await useBindings.getState().unbind(t.channel, t.chat_id);
    if (ok) toast(`已解绑 ${channelLabel(t.channel)} 会话 ${maskChatId(t.chat_id)}（留痕 active=0，可随时重新绑定）`);
  };

  /* ---------- 通道状态（只读）：IM 三通道是头徽章的分母，Web 工作台列在其后 ---------- */
  const channels = [
    {
      key: "wechat",
      name: "微信（iLink Bot）",
      desc: "1:1 私聊问答 + 预警/盘后摘要推送 · 出站长轮询无需公网回调",
      icon: <IconWechat />,
      enabled: health?.wechat_enabled ?? false,
      online: health?.wechat_online ?? false,
    },
    {
      key: "feishu",
      name: "飞书（长连接）",
      desc: "私聊问答 + 预警/盘后摘要推送 · 应用凭据即可用，无扫码无状态文件",
      icon: <IconFeishu />,
      enabled: health?.feishu_enabled ?? false,
      online: health?.feishu_online ?? false,
    },
    {
      key: "qq",
      name: "QQ",
      desc: "私聊/群聊问答 + 预警/盘后摘要推送 · 出站 WS 网关",
      icon: <IconChat />,
      enabled: health?.qq_enabled ?? false,
      online: health?.qq_online ?? false,
    },
    {
      key: "web",
      name: "Web 工作台",
      desc: "本页面 · 流式对话与全量功能（Agent 在线状态见问答屏）",
      icon: <IconGrid />,
      enabled: true,
      online: health !== null,
    },
  ];
  /**
   * 头徽章分母 = IM 三通道（`02` 本卡口径）。Web 工作台行照旧列在其后，但不计进来：
   * 只要服务在跑它就恒在线，算进分子会把「三条 IM 全离线」显示成「1 / 4 在线」——
   * 那是假装有事发生。
   */
  const IM_KEYS = ["wechat", "feishu", "qq"];
  const imOnline = channels.filter((c) => IM_KEYS.includes(c.key) && c.online).length;

  return (
    <main className="page" data-od-id="wechat-page">
      <div className="page-head">
        <div>
          <div className="eyebrow">助理接入</div>
          <h1 className="page-title">让预警和摘要送到手机上</h1>
          <p className="page-desc">
            微信、飞书与 QQ 共享同一个助理：私聊问答、预警与盘后数字摘要推送。
            接入只负责「推送 + 回答」，不读取券商账户、不接管下单；绑定关系在本页管理，连接参数只在服务器配置文件。
          </p>
        </div>
      </div>

      <div className="wx-layout">
        <div className="grid" style={{ gap: 16 }}>
          {/* ---------- 接入通道（只读状态） ---------- */}
          <section className="card" data-od-id="wx-channel-card">
            <div className="card-head">
              <div>
                <div className="card-title">接入通道</div>
                <div className="card-sub">启用开关在服务器配置文件 [zimu.channels]，界面只读（ADR-0011 拍板⑤⑥）</div>
              </div>
              <div className="head-actions">
                <span className={`pill ${health ? (imOnline >= 1 ? "ok" : "warn") : "plain"}`}>
                  {health ? `${imOnline} / ${IM_KEYS.length} IM 在线` : "连接中…"}
                </span>
              </div>
            </div>
            <div>
              {channels.map((c, i) => (
                <div className="chan" data-od-id={`channel-${i}`} key={c.key}>
                  <span className="ic">{c.icon}</span>
                  <div>
                    <div style={{ fontSize: 13, fontWeight: 550 }}>
                      {c.name}{" "}
                      {!health ? (
                        <span className="pill plain" style={{ marginLeft: 6 }}>…</span>
                      ) : !c.enabled ? (
                        <span className="pill plain" style={{ marginLeft: 6 }}>未启用</span>
                      ) : c.online ? (
                        <span className="pill ok" style={{ marginLeft: 6 }}>在线</span>
                      ) : (
                        <span className="pill warn" style={{ marginLeft: 6 }}>离线</span>
                      )}
                    </div>
                    <div style={{ fontSize: 11.5, color: "var(--muted)", marginTop: 3 }}>{c.desc}</div>
                  </div>
                </div>
              ))}
            </div>
          </section>

          {/* ---------- 推送（固定规则，2026-11-29 C15 拍板不做订阅体系） ---------- */}
          <section className="card" data-od-id="wx-push-card">
            <div className="card-head">
              <div>
                <div className="card-title">推送</div>
                <div className="card-sub">推什么、什么时候推</div>
              </div>
              <div className="head-actions"><span className="pill plain">固定规则 · 无订阅过滤</span></div>
            </div>
            <div className="card-body" style={{ paddingTop: 10 }}>
              <div className="hint" style={{ margin: "0 0 8px" }}>当前生效：</div>
              <div className="switch-row" style={{ padding: "10px 0" }}>
                <div style={{ flex: 1 }}>
                  <div className="t">预警推送</div>
                  <div className="d">03 §12 判定序触发（涨跌停、放量、强赎、止盈止损等），即推已绑定的 IM 会话（微信 / 飞书 / QQ），同日同类去重。</div>
                </div>
              </div>
              <div className="switch-row" style={{ padding: "10px 0" }}>
                <div style={{ flex: 1 }}>
                  <div className="t">盘后数字摘要</div>
                  <div className="d">15:05 equity_snapshots 落库原值推送绑定会话；复盘正文留在 Web 会话。</div>
                </div>
              </div>
              <div className="switch-row" style={{ padding: "10px 0", borderBottom: 0 }}>
                <div style={{ flex: 1 }}>
                  <div className="t">问答转发（手动）</div>
                  <div className="d">智能问答页「把最后一条推送给我」——取档案最后一条已归档回答转发到绑定会话（03 §12）。</div>
                </div>
              </div>
            </div>
            <div className="card-body" style={{ borderTop: "1px solid var(--border)" }}>
              <div className="hint" style={{ margin: 0 }}>
                不做逐类订阅：推送面就是上面这三条，没有开关、没有时段、没有静音标的——绑定即推，解绑即止。
                想少收某类预警，请在持仓侧调整止损/止盈或移除标的（判定按 03 §12，同日同类去重）。
              </div>
            </div>
          </section>

          {/* ---------- 接入配置（逐通道小节：三通道凭据形态根本不同，共用一卡会说谎） ---------- */}
          <section className="card" data-od-id="wx-config-card">
            <div className="card-head">
              <div>
                <div className="card-title">接入配置</div>
                <div className="card-sub">连接参数只在服务器配置文件，界面脱敏只读（ADR-0011 拍板⑤）</div>
              </div>
            </div>
            <div className="card-body wx-config" style={{ paddingTop: 8 }}>
              <div className="cfg-group" data-od-id="config-wechat">
                <div className="cfg-head">
                  <IconWechat /> 微信 · iLink Bot {statusPill(health?.wechat_enabled, health?.wechat_online, !!health)}
                </div>
                <div className="ctx-row"><span>渠道形态</span><span className="v">微信官方 iLink AI Bot · 个人助理（非服务号）</span></div>
                <div className="ctx-row"><span>凭据</span><span className="v">bot_token 存服务器 backend/.robit/wechat-state.json（永不入 git，界面不显示）</span></div>
                <div className="ctx-row"><span>登录</span><span className="v">部署侧停服运行 robit-wechat -w &lt;backend&gt; login（终端扫码）；token 失效后重扫，60s 内自动重建</span></div>
                <div className="ctx-row"><span>网络</span><span className="v">出站长轮询 · 无需公网回调 / 内网穿透</span></div>
                <div className="ctx-row"><span>推送窗口</span><span className="v">主动推送需该会话近期有过入站（协议限制），长时间未聊可能收不到</span></div>
                <div className="ctx-row"><span>回合反馈</span><span className="v">回合进行中显示「正在输入」，回复或取消即灭（独立端点，不占消息额度）</span></div>
                <div className="ctx-row"><span>启用开关</span><span className="v">[zimu.channels].wechat（服务器配置文件，缺省停用）</span></div>
              </div>
              <div className="cfg-group" data-od-id="config-feishu">
                <div className="cfg-head">
                  <IconFeishu /> 飞书 · 企业自建应用 {statusPill(health?.feishu_enabled, health?.feishu_online, !!health)}
                </div>
                <div className="ctx-row"><span>渠道形态</span><span className="v">飞书开放平台企业自建应用 + 机器人 · 卡片消息（长文与表格可读）</span></div>
                <div className="ctx-row"><span>凭据</span><span className="v">app_id + app_secret 存服务器配置文件与环境变量（永不入 git，界面不显示）</span></div>
                <div className="ctx-row"><span>登录</span><span className="v">无登录步骤 · 无扫码 · 无状态文件（应用令牌由服务自刷新）</span></div>
                <div className="ctx-row"><span>网络</span><span className="v">出站长连接 · 无需公网回调 / 内网穿透</span></div>
                <div className="ctx-row"><span>推送窗口</span><span className="v">主动推送不设新鲜度窗口，绑定即可达</span></div>
                <div className="ctx-row"><span>回合反馈</span><span className="v">回合进行中在你那条消息上贴一枚表情徽章，结束自动撤掉（无输入状态端点，不占出站额度）</span></div>
                <div className="ctx-row"><span>实例约束</span><span className="v">同一应用同一时刻只允许一个实例持有该凭据（多实例只有其一收到消息，不广播）</span></div>
                <div className="ctx-row"><span>启用开关</span><span className="v">[zimu.channels].feishu（服务器配置文件，缺省停用）</span></div>
              </div>
              <div className="cfg-group" data-od-id="config-qq">
                <div className="cfg-head">
                  <IconChat /> QQ · 官方 Bot {statusPill(health?.qq_enabled, health?.qq_online, !!health)}
                </div>
                <div className="ctx-row"><span>凭据与网络</span><span className="v">app_id + app_secret 存服务器配置文件与环境变量 · 出站 WS 网关，无需公网回调</span></div>
                <div className="ctx-row"><span>登录</span><span className="v">无登录步骤（缺省停用；开关 [zimu.channels].qq）</span></div>
                <div className="ctx-row"><span>回合反馈</span><span className="v">无输入状态指示（官方 Bot 无对应接口），进度提示作独立文本消息发出</span></div>
              </div>
            </div>
          </section>
        </div>

        {/* ---------- 右栏 ---------- */}
        <div className="grid" style={{ gap: 16 }}>
          {/* ---------- 会话绑定管理（通道无关白名单） ---------- */}
          <section className="card" data-od-id="wx-bind-card">
            <div className="card-head">
              <div>
                <div className="card-title">会话绑定管理</div>
                <div className="card-sub">入站白名单 · 微信 / 飞书 / QQ 共用（绑定即授权对话与推送）</div>
              </div>
              <div className="head-actions">
                <span className={`pill ${rows.length ? "ok" : "warn"}`}>
                  {bindingsLoaded ? (rows.length ? `已绑定 ${rows.length}` : "未绑定") : "…"}
                </span>
              </div>
            </div>
            <div className="list">
              {rows.length ? (
                rows.map((r, i) => {
                  const key = idKey(r.channel, r.chat_id);
                  const shown = revealed[key] ?? false;
                  return (
                    <div className="list-item" data-od-id={`binding-${i}`} key={key}>
                      <span className="li-main">
                        <span className="li-title">
                          <span className="pill plain" style={{ marginRight: 6 }}>{channelLabel(r.channel)}</span>
                          <span className="code num" style={{ fontSize: 12 }}>{shown ? r.chat_id : maskChatId(r.chat_id)}</span>
                        </span>
                        <span className="li-desc">
                          {[r.kind === "private" ? "私聊" : "群聊", r.label, `绑定于 ${r.bound_at}`].filter(Boolean).join(" · ")}
                        </span>
                      </span>
                      <span className="li-right">
                        <button className="btn btn-sm" aria-pressed={shown} title={shown ? "重新掩码" : "查看完整 chat_id"} onClick={() => toggleReveal(key)}>
                          {shown ? "收起" : "查看"}
                        </button>
                        <button className="btn btn-sm" style={{ color: "var(--danger)", borderColor: "var(--danger)" }} onClick={() => setUnbindTarget(r)}>
                          解绑
                        </button>
                      </span>
                    </div>
                  );
                })
              ) : (
                <div className="empty" style={{ padding: "18px 14px" }}>
                  {bindingsLoaded
                    ? "还没有活跃绑定 · 未绑定会话来消息被静默丢弃（服务端日志留 chat_id）；用下方表单绑定后开始对话与推送"
                    : "读取中…"}
                </div>
              )}
            </div>
            {/* 待绑定会话（D3 补记：未绑定来消息自动入列，一键绑定——不用抄日志） */}
            <div className="card-body" style={{ borderTop: "1px solid var(--border)", paddingBottom: 10 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 6 }}>
                <button
                  className="btn btn-sm"
                  aria-expanded={pendingOpen}
                  aria-controls="pending-list"
                  data-od-id="pending-toggle"
                  onClick={() => setPendingOpen((v) => !v)}
                  style={{ display: "inline-flex", alignItems: "center", gap: 5, fontWeight: 550 }}
                  title={pendingOpen ? "收起待绑定列表" : "展开待绑定列表"}
                >
                  <span style={{ display: "inline-flex", transform: pendingOpen ? "rotate(90deg)" : "none", transition: "transform .15s" }}>
                    <IconChevronRight />
                  </span>
                  待绑定会话
                </button>
                {pending.length > 0 && <span className="pill warn">{pending.length}</span>}
                <button
                  className="btn btn-sm"
                  style={{ marginLeft: "auto" }}
                  onClick={() => void useBindings.getState().loadPending()}
                >
                  刷新
                </button>
              </div>
              {pendingOpen ? (
                pending.length ? (
                  <div id="pending-list">
                    {pending.map((p, i) => {
                      const key = idKey(p.channel, p.chat_id);
                      const shown = revealed[key] ?? false;
                      // 群聊对私聊限定通道不放行（ADR-0033 D6）：仍然列出来（观察
                      // 自动化），但绑定动作置灰并说明为什么——不静默隐藏，那才是说谎
                      const blocked = bindingBlocked(p.channel, p.chat_id);
                      return (
                        <div className="list-item" data-od-id={`pending-${i}`} key={key} style={{ padding: "8px 0" }}>
                          <span className="li-main">
                            <span className="li-title">
                              <span className="pill plain" style={{ marginRight: 6 }}>{channelLabel(p.channel)}</span>
                              <span className="code num" style={{ fontSize: 12 }}>{shown ? p.chat_id : maskChatId(p.chat_id)}</span>
                              {blocked && <span className="pill plain" style={{ marginLeft: 6 }}>群聊未开放</span>}
                            </span>
                            <span className="li-desc">
                              {`来消息 ${p.hits} 次 · 最近 ${p.last_seen}${p.last_text ? ` · 「${p.last_text}」` : ""}`}
                            </span>
                          </span>
                          <span className="li-right">
                            <button className="btn btn-sm" aria-pressed={shown} title={shown ? "重新掩码" : "查看完整 chat_id"} onClick={() => toggleReveal(key)}>
                              {shown ? "收起" : "查看"}
                            </button>
                            <button
                              className="btn btn-sm"
                              disabled={blocked}
                              title={
                                blocked
                                  ? "该通道首发只放行私聊绑定：群内所有成员都能驱动助理，且账户预警会整批发进群（`07` C26 已拍板：私聊先行，放行群聊需改判）"
                                  : "绑定后该会话可对话并接收推送"
                              }
                              onClick={() => void bindPending(p)}
                            >绑定</button>
                          </span>
                        </div>
                      );
                    })}
                  </div>
                ) : (
                  <div className="hint" style={{ margin: 0 }}>
                    暂无待绑定会话 · 未绑定会话发来消息会自动出现在这里（点「刷新」或等 60s 轮询）
                  </div>
                )
              ) : (
                <div className="hint" style={{ margin: 0 }} data-od-id="pending-collapsed">
                  {pending.length
                    ? `${pending.length} 个未绑定会话待处理 · 展开查看并一键绑定`
                    : "暂无待绑定会话 · 有新会话来消息时自动展开"}
                </div>
              )}
            </div>
            {/* 手工表单与说明随待绑定区一起折叠（收缩态只留标题行，2026-11-28） */}
            {pendingOpen && (
            <div className="card-body" style={{ borderTop: "1px solid var(--border)" }}>
              <div className="field" style={{ margin: "0 0 10px" }}>
                <label htmlFor="bind-channel">通道</label>
                <select
                  className="select"
                  id="bind-channel"
                  value={channel}
                  onChange={(e) => {
                    const c = e.target.value as BindChannel;
                    setChannel(c);
                    // 私聊限定通道切进来即把 kind 收回 private（飞书群聊首发不放行，ADR-0033 D6）
                    if (PRIVATE_ONLY_CHANNELS.has(c)) setKind("private");
                  }}
                >
                  <option value="wechat">微信（仅 1:1 私聊）</option>
                  <option value="feishu">飞书（首发仅私聊）</option>
                  <option value="qq">QQ</option>
                </select>
              </div>
              <div className="field" style={{ margin: "0 0 10px" }}>
                <label htmlFor="bind-chatid">chat_id</label>
                <input
                  className="input num"
                  id="bind-chatid"
                  placeholder={
                    channel === "feishu"
                      ? "user:ou_…"
                      : channel === "wechat"
                        ? "private:…"
                        : "private:… / group:…"
                  }
                  value={chatId}
                  onChange={(e) => setChatId(e.target.value)}
                />
              </div>
              <div className="grid g-2" style={{ gap: "0 10px" }}>
                <div className="field" style={{ margin: "0 0 10px" }}>
                  <label htmlFor="bind-kind">会话类型</label>
                  <select
                    className="select"
                    id="bind-kind"
                    value={effKind}
                    disabled={privateOnly}
                    onChange={(e) => setKind(e.target.value as "private" | "group")}
                  >
                    <option value="private">私聊</option>
                    <option value="group">群聊</option>
                  </select>
                </div>
                <div className="field" style={{ margin: "0 0 10px" }}>
                  <label htmlFor="bind-label">备注（可选）</label>
                  <input className="input" id="bind-label" placeholder="如：本人微信" value={label} onChange={(e) => setLabel(e.target.value)} />
                </div>
              </div>
              {bindingsError && <div className="err" style={{ display: "block", marginBottom: 8 }}>{bindingsError}</div>}
              <button className="btn btn-primary" disabled={busy} onClick={() => void doBind()}>
                {busy ? "绑定中…" : "绑定"}
              </button>
              <div className="hint" style={{ marginTop: 10 }}>
                常规路径：给 bot 发一条消息 → 上方「待绑定会话」自动列出 → 点「绑定」。
                此处手工表单为兜底（服务端日志仍留 chat_id 案底）。
                微信登录（扫码）在部署侧 CLI 完成；飞书无登录步骤，填好应用凭据与开关重启即可——均见「接入配置」卡。
              </div>
            </div>
            )}
          </section>

          {/* ---------- 推送日志（全通道最近 6 条） ---------- */}
          <section className="card" data-od-id="wx-log-card">
            <div className="card-head">
              <div>
                <div className="card-title">推送日志</div>
                <div className="card-sub">最近 6 条 · 全通道（ok=1 只表示已受理）</div>
              </div>
            </div>
            <div className="list">
              {pushRows.length ? (
                pushRows.slice(0, 6).map((r, i) => (
                  <div className="list-item" data-od-id={`pushlog-${i}`} key={r.id}>
                    <span style={{ width: 8, height: 8, borderRadius: "50%", flex: "none", background: `var(--${r.ok ? "ok" : "warn"})` }} />
                    <span className="li-main">
                      <span className="li-title" style={{ fontWeight: 450 }}>
                        {channelLabel(r.channel)} · {pushKindLabel(r.kind)}
                      </span>
                      <span className="li-desc">{r.detail}</span>
                    </span>
                    <span className="li-right num" style={{ fontSize: 11, color: "var(--muted)" }}>{r.ts}</span>
                  </div>
                ))
              ) : (
                <div className="empty" style={{ padding: "22px 14px" }}>
                  还没有推送记录 · 绑定会话后，持仓触发首个条件或 15:05 盘后链开始留档
                </div>
              )}
            </div>
          </section>
        </div>
      </div>

      <div className="footnote" data-od-id="wx-disclaimer">
        <span style={{ color: "var(--muted)" }}>i</span>
        <span>
          接入仅做<b>消息推送与问答</b>，不读取券商账户、不代为提交委托；推送内容同样不构成投资建议。
          凭据（微信 bot_token、飞书 app_secret）只存服务器本地、永不入 git，界面不显示任何密钥值。
        </span>
      </div>

      {/* ---------- 解绑两步确认弹窗（镜像原型，danger；Esc/scrim 可关） ---------- */}
      <div className={`scrim ${unbindTarget ? "on" : ""}`} onClick={() => setUnbindTarget(null)} />
      <div className={`modal ${unbindTarget ? "on" : ""}`} role="dialog" aria-modal="true" aria-labelledby="wx-unbind-title">
        <div className="drawer-head">
          <div className="card-title" id="wx-unbind-title">
            解绑{unbindTarget ? channelLabel(unbindTarget.channel) : ""}会话？
          </div>
          <button className="icon-btn" aria-label="关闭" onClick={() => setUnbindTarget(null)}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor"><path d="M6 6l12 12M18 6L6 18" /></svg>
          </button>
        </div>
        <div className="card-body">
          <p style={{ fontSize: 13, lineHeight: 1.7, color: "var(--fg-2)" }}>
            解绑后不再向该会话推送预警与盘后摘要，来消息恢复静默丢弃；网页端功能与持仓数据不受影响。
          </p>
          <p className="hint" style={{ marginTop: 12 }}>
            随时可以重新绑定（绑定关系存服务器 zimu.db，解绑置 active=0 留痕不删行）。
          </p>
        </div>
        <div className="drawer-foot" style={{ justifyContent: "flex-end" }}>
          <button className="btn" onClick={() => setUnbindTarget(null)}>取消</button>
          <button className="btn btn-danger" onClick={() => void doUnbind()}>确认解绑</button>
        </div>
      </div>
    </main>
  );
}
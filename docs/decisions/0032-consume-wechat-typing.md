# 0032 · 消费微信 typing：`BoundOnly` 逐方法转发，升版与接线同批

- **状态**：接受
- **日期**：2026-12-03
- **决策者**：主人拍板（「升级并支持 typing 状态」），Claude 协作设计与实现
- **关联**：`07` R13⑦（本项全链收口）、`07` R19（本项新登记的框架侧诉求）、`07` C21（其「不做」理由已经把 typing 当作现状引用）、ADR-0011 / 0017（`BoundOnly` 装饰器与双通道）、ADR-0030 / 0031（同为「robit 到货后子木消费」的先例）、ADR-0022（对照：那一批选了「已发布不消费」）

## 背景

robit 0.10.0（2026-12-02 发版）把微信原生「正在输入」做完了：`robit-wechat` 新 `typing` 模块（per-chat 状态格、幂等迁移、10s 续亮、连续 3 次失败熔断、shutdown 级联、best-effort 不阻塞回合），协议层 weixin-agent 由 registry 依赖改为 **in-crate vendored**（上游 0.3.0 + client 级 typing delta），因此不再等上游发版排期；`PlatformCaps::wechat()` 置 `supports_typing = true`，`[channels.wechat_bot] typing` **缺省即开**（真机探针 P1–P4 定案：客户端会渲染、走独立 sendtyping 端点不占消息反刷配额）。同批 `ChatbotFrontend::notify_turn_aborted()` 修掉 drain 硬 abort 后灯常亮（实测 87s）的滞留。

对子木而言这不是一次普通升版，问题出在**自家那层装饰器**上：

- 子木交给 `ChatbotManager` 的一直是 `BoundOnly<T>`（入站白名单，ADR-0011 拍板⑤），不是原始 adapter；
- `robit-chatbot` 调用的是 `platform_sender.set_typing(...)`，`platform_sender` 就是这个装饰器；
- `PlatformAdapter::set_typing` 的 trait 默认实现是 **`Ok(())` 空转**，`typing_enabled` 的默认实现读 `capabilities().supports_typing`；而 `BoundOnly` 此前只转发了 `capabilities / platform_name / recv_event / send_message / edit_message / upload_file / send_media_message`。

结论：**升 0.10.0 之后，子木微信端依然一个 typing 请求都不会发**，且零日志、零编译错——`PlatformCaps::wechat()` 还宣称支持，唯独装饰器把它吃掉。同理，若只转发 `set_typing` 而不转发 `typing_enabled`，操作者在 `[channels.wechat_bot] typing = false` 的显式关闭也会被默认实现（读 caps）绕过——真实现读的是配置门，两者语义分家。

另有两条背景事实促使「升版 + 接线」同批做而不是分两案：
1. `07` C21（是否给 sidecar 加批量日线）在 2026-11-30 的「不做」侧理由里写的是「IM 侧有 typing 信号与中文提示收尾」——那是一条**对现状的错误假设**，接线之后才成立；
2. 本批上游 `robit-agent` / `robit-web` / `robit-qq` 源码零改动（纯版本跟随）：无新事件变体、无 SSE wire 变化、robit.db 无迁移、`docs/api/openapi.json` 零动。升级面本来就只有一个测试字面量的硬错（`WechatConfig` 不是 `non_exhaustive`，缺 `typing` / `typing_refresh`），没有理由把接线推到另一轮。

## 决定

1. **D1 · 全家升 0.10.0，并同批消费 typing**。不走 ADR-0022 那种「已发布不消费、另案拍板」的口径——差别在于 typing 的**能力已在库侧缺省开启且有真机验收**，子木缺的只是把已经买到的东西接到自己门上；且 C21 已把它当既成事实引用，悬着不接会让一条已决问题的依据继续是假的。
2. **D2 · 接线方式 = 装饰器转发，不在宿主复刻任何逻辑**。`channel_adapter.rs` 的 `BoundOnly` 补两方法：`set_typing` 原样转 inner、`typing_enabled` 原样转 inner。不自建 per-chat 状态格、不抄节律、不复刻熔断——那些是 robit 的单源。这条与 `capabilities()` 静态转发、`platform_name()` 转发（0.2.0/H2）完全同构：**装饰器不改变平台能力宣称，也就没资格暗中取消它**。
3. **D3 · 缺省随库（开 / 10s），`config.example.toml` 不新增生效的配置节**。「微信无配置节」的既有事实保持不变（token 走扫码 state 文件；本就没有 `[channels.wechat_bot]` 实际键位，避免新装部署被多出一节无关凭据的配置），但把开关以**注释**形态写进那一节原有注释块 + `docs/08` §6：卷内 `[channels.wechat_bot] typing = false` 重启生效。之所以不指望模板本身生效——播种永不覆盖卷内 config，模板加节对既有 NAS 卷毫无作用，真正要改的是 NAS 上那份卷内文件。
4. **D4 · 守卫测试用「矛盾对」，不改 `mock_platform!` 宏**。测试内专用 mock 同时给出 `capabilities() = PlatformCaps::wechat()`（宣称支持）与实例 `typing_enabled() = false`（模拟配置关闭），两侧分别断言：`adapter.typing_enabled()` 必须是 `false`（默认实现会按 caps 误报 `true`）、`set_typing` 的灯态必须抵达 inner 记录（默认 no-op 则记录恒空）。宏按 (名字, caps) 生成类型，容不下「实例级策略」这一维，为它加参数会波及四处既有 mock——专用 mock 三十行更便宜也更说明问题。
5. **D5 · 框架侧普适诉求登记 `07` R19，不在子木侧做通用转发基类**。「trait 新增默认方法对装饰器静默失效」是所有包装 `PlatformAdapter` 的宿主共同的坑，修法（官方 `Delegating` 基类 / 转发宏 / 默认实现首调用 warn / CHANGELOG 标注「装饰器需复查」）归 robit 拍板。子木本轮只补自家两条转发 + 测试留证据——这正是 CLAUDE.md「不要写绕过 robit trait 的补丁」的正解形态：补在自己的实现里，不改造、不另立契约。
6. **D6 · 镜像内登录 CLI 版本同步 0.8.0 → 0.10.0**（此前落后 lib 两版，属既有漂移；Dockerfile 注释自陈要同步）。判定依据：0.9.0→0.10.0 的 `login.rs` 只改了 import 路径与把 `_ => {}` 兜底臂换成穷举 match，`state.rs` **未动** → 卷内 `wechat-state.json` 格式兼容，**NAS 不必重新扫码**。

## 后果

- **正面**：微信端等待有反馈（长回合、批量建议、附件多步解析时尤其明显）；`07` C21 的既有依据变成事实；装饰器静默吃能力这类失效从此有离线回归面；依赖图变干净——`Cargo.lock` 净减五包（`weixin-agent` + `system-configuration(-sys)` + `core-foundation 0.9` + `windows-registry`，即 native-tls 平台胶水整体出图）、零新增包，仅 reqwest 多一个 `gzip` feature。
- **负面与边界（照框架如实记）**：
  - 每个活跃回合最多约 6 次/分钟 sendtyping 请求（NAS 出境），失败会出 `WARN` 行（连续 3 次即熔断降级，不再刷）。
  - 灯天然只对**已绑定会话**点亮——不是子木另加的闸门：未绑定消息在 adapter 层 `recv_event` 就被丢弃，根本进不到 Manager / Agent，`ChatbotFrontend` 也就无从点亮。
  - 直调推送链（`channel_push.rs`：预警 / 15:05 摘要 / 问答转发）**不产 typing**——那条路不经过 ChatbotFrontend，也不该经过（推送不是回合）。
  - 正在跑的那批工具不会因取消而中断（ADR-0031 既存边界），所以「取消后灯灭」指的是不再续亮与状态复位，不是子进程被 kill。
  - Web 会话与 CLI 与本版 typing 无关（`WebFrontend` 无平台输入状态概念）；wechat 屏「通道状态只读三行」也**不新增** typing 指示——那是微信客户端本地渲染的 ephemeral 状态，服务端没有可读回的真值，界面显示它等于造假（C15 同一条诚实原则）。
- **要改回来得动哪里**：临时关 = 卷内 config `typing = false` 重启（零代码）；彻底退回不消费 = 删 `channel_adapter.rs` 那两个覆写方法（回到 trait 默认，灯灭、零行为变化），robit 版本可留在 0.10.0（其余变更对子木无感）。

# 决策记录（ADR）

这里有且只放「为什么不那样做」。代码会自己解释怎么做，文档要解释为什么选这条路——半年后没人记得。

## 什么时候补一条

- 在两个可行方案里选了一个
- 明确决定**不做**某件事
- 推翻了之前的决定
- 引入了新的依赖、框架、服务、数据源

改一个界面不需要 ADR；给项目加一套构建工具需要。

## 格式

文件名 `NNNN-<kebab-slug>.md`，编号递增，不复用、不删除（被取代的改为 `已取代 by NNNN`）。

```markdown
# NNNN · 标题

- **状态**：提议 / 接受 / 已取代（by NNNN）
- **日期**：YYYY-MM-DD
- **决策者**：

## 背景
什么压力让我们必须选一个。

## 决定
选了什么，一句话说清。

## 选项与取舍
A …（选/不选，为什么）
B …

## 后果
正面、负面、以及「以后要改回来得动哪里」。
```

## 索引

| 编号 | 标题 | 状态 |
|---|---|---|
| [0001](./0001-docs-before-code-scaffold.md) | 先固化文档与口径，不建代码骨架 | 接受 |
| [0002](./0002-prototype-stays-buildless.md) | 原型保持零构建纯 HTML 形态 | 已取代（by 0005） |
| [0003](./0003-defer-stack-choice.md) | 暂缓后端与前端框架选型 | 已取代（by 0005） |
| [0004](./0004-demo-data-behind-contract.md) | 演示样本固定在 `ZM` 契约后面 | 接受 |
| [0005](./0005-tech-route-rust-robit-react-sidecar.md) | 技术路线：Rust + robit 基建、React 前端、Python 行情 sidecar | 接受 |
| [0006](./0006-first-position-entry-manual-first.md) | 首笔持仓录入：手工逐笔先行，CSV 导入作后续增强（C5） | 接受 |
| [0007](./0007-hybrid-scoring-rules-plus-model.md) | 分析结论生成：规则打分 + 模型写文案的混合方式（C8） | 接受 |
| [0008](./0008-frontend-conventions.md) | 前端工程约定：路由表单一来源 + 契约客户端 + zustand + 手写组件 | 接受 |
| [0009](./0009-direct-holding-maintenance.md) | 持仓直接维护：快照校正三入口，不动现金不写流水 | 接受 |
| [0010](./0010-chat-markdown-rendering.md) | 助手消息 Markdown 渲染：react-markdown + remark-gfm | 接受 |
| [0011](./0011-agent-channels-and-server-side-history.md) | 智能体接入模块：通道独立会话、服务端真值、QQ 验证通道与配置分界 | 接受 |
| [0012](./0012-agent-ledger-write-tools.md) | 智能体写账本工具面：自动落账 + 读回，流水只增不改 | 接受 |
| [0013](./0013-agent-holding-snapshot-tools.md) | 智能体持仓快照校正工具：初始化与定期校准 | 接受 |
| [0014](./0014-agent-standard-tools.md) | 智能体启用 robit 标准工具面：全套消费、确认关闭自动执行（推翻 R2） | 接受 |
| [0015](./0015-web-attachment-upload.md) | Web 对话框文件上传识别：multipart 随消息发送，robit 零改动 | 接受 |
| [0016](./0016-holdings-sector-sina-source.md) | 持仓行业数据源：新浪行业板，挂刷新链顺带补 sector | 接受 |
| [0017](./0017-wechat-channel-ilink-bot.md) | 微信通道接入：iLink Bot 双 manager + CLI 扫码绑定（C4 关闭） | 接受 |
| [0018](./0018-docker-ghcr-release.md) | 发布模式：Docker 双镜像 + GHCR + GitHub Actions tag 驱动流水线 | 接受 |
| [0019](./0019-alert-push-in-tick-batch.md) | 预警推送轮内合并：AlertPusher 边界批化，1 条原样、≥2 条合并 | 接受 |
| [0020](./0020-push-length-fully-robit.md) | 推送长度守卫全量归 robit：移除宿主自截层，三类推送统一透传 | 接受 |
| [0021](./0021-skill-dir-seed-and-user-extension.md) | 技能目录改回 .robit/skills：系统技能初始化播种 + 用户自增 | 接受 |
| [0022](./0022-enable-robit-scheduled-tasks-im.md) | 启用 robit 计划任务（仅 IM 通道）：config-only 消费 M1 官方接线，自主回合信任边界明示 | 接受 |
| [0023](./0023-discipline-advisory-in-advice-chain.md) | 仓位纪律在建议生成链降级为纯参考：不拦截不改写 action，目标锚保留，建议内嵌 discipline_refs | 已取代（by 0024） |
| [0024](./0024-discipline-out-of-agent.md) | 仓位纪律彻底退出智能体：仅 Web 端测算展示，打分链回归纯得分表，模型行为调整走技能 | 接受 |
| [0025](./0025-agent-watchlist-tools.md) | 自选进出智能体工具面：三件领域工具 + 模型可见面零服务信息 | 接受 |
| [0026](./0026-bj-market-quotes-and-advice.md) | 北交所进入行情与建议链（第一步）：±30% 入表，入账与预警另案 | 接受（存储侧边界由 0027 扩展） |
| [0027](./0027-bj-full-support.md) | 北交所完整支持：表重建迁移放宽 `mkt` 取值域，入账 / 自选 / 预警全打通 | 接受 |
| [0028](./0028-dashboard-band-layout.md) | 仪表盘布局收口：三段等高带 + 行预算封顶（冻结后首次与原型版面分叉） | 接受 |
| [0029](./0029-advice-batch-per-call.md) | 建议链批量化：`calc_advice` / `finalize_advice` 一次调用多标的，全持仓 2 轮（C20 关闭） | 接受 |
| [0030](./0030-consume-context-inspection.md) | 消费 `/context` 上下文自省：IM 白送走查 + Web 命令回执卡 + 命令不落档（C18 关闭） | 接受 |
| [0031](./0031-web-turn-cancellation.md) | Web 回合取消接 `TurnCancel`：假「取消」按钮改真停，两层停 + 202/409/503 分档（C19 关闭） | 接受 |
| [0032](./0032-consume-wechat-typing.md) | 消费微信 typing：robit 0.10.0 升版与 `BoundOnly` 逐方法转发同批（R13⑦ 收口，R19 登记） | 接受 |
| [0033](./0033-feishu-channel.md) | 飞书通道接入：robit 0.13.0 消费与主通道定向（R23 对账，C25 前置；只接线不定向 + `BoundOnly` 两条缺失转发同批补） | 接受（入站 + S8 主动推送真机通过，补记四；补记三 = 0.14.0 收口 R24） |
| [0034](./0034-consume-subagents.md) | 消费子智能体：robit 0.17.0 缺省开启、`[app.subagent]` 一键关，委派面在注册表层收窄为只读七件（R25 登记） | 接受 |
| [0035](./0035-fee-model-configurable.md) | 交易费用模型：费率从常量升级为**入参**（`fees` 券商实收整包覆盖 > `profile` 品种×市场档 > 内置缺省表），`fee_source` 落库、逐位一致靠整数百万分率 + 除法换算；`Kind` 不加 `bj`、历史零回填 | 接受（T1 已落地，T2–T4 已定向） |

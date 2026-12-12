//! 飞书通道接线（P7-T29 / ADR-0033）：`ChatbotManager<BoundOnly<FeishuPlatformAdapter>>`
//! 挂进 zimu-server 常驻进程，与 QQ/微信共享 `AgentCore` 三 Arc（能力面渠道无关，
//! ADR-0011 拍板⑦）、同 `working_dir` 共 robit.db 按 `(source, namespace, chat_id)`
//! 隔离（ADR-0017 D2 同形）、入站过同一绑定白名单（拍板⑤，channel = "feishu"）。
//!
//! **与微信的三处形态差**（这条通道值得接的理由，也是纪律不同的理由）：
//! 1. **无扫码登录、无 state 文件**——凭据只有 `[channels.feishu_bot]` 的
//!    `app_id`/`app_secret`，租户 token 由框架缓存并提前 300s 自刷新
//!    （`robit-feishu/src/token.rs`）。ADR-0017 D3 的**停服登录约定**与 D4 的
//!    **token 失效探测**在这条通道上都不存在，镜像里也不装它的 CLI；
//! 2. **主动出站无会话新鲜度窗口**（R22 的微信根因在此消失）——`im/v1/messages`
//!    随时可发，推送链的 `NotReady` 族由「会话过期 / 卡片写不进去」构成，处置
//!    与微信的「先让主人发一句话」完全不同（`channel_push` 文案按平台分写）；
//! 3. **入站是长连接事件模式**——3s ack 与 `event_id` 幂等去重在 adapter 内
//!    （同步 handler + 无界队列，刻意零背压：丢 = 已 ACK），宿主侧零代码。
//!
//! 生命周期两层（QQ 同款，**职责不同不要混**）：
//! - `FeishuPlatformAdapter` 自带 supervisor 重连（退避 2s→60s，服务端
//!   `ReconnectCount` 耗尽的 `Unreachable` 仍按可重试接手）：连接层自愈归它；
//! - 本文件的循环只兜**残余退出路径**：`manager.run` 返回即决策重建或收手
//!   （1s→30s 退避），并多一条终态腿——`supervisor_fatal()` 为真 = 长连接被
//!   **永久拒绝**（凭据/权限/应用停用），重建必然同样被拒 ⇒ 停止快速重建、
//!   error 指引人工处置（ADR-0033 D4，**不配**微信那型低频探测腿）。
//!   `connect()` 只做客户端装配、**不等首次握手**，故在线位语义是「链路已起」，
//!   握手失败会在秒级内经 fatal 腿翻回离线（见 run_once 内注释）。
//!
//! 单实例是**运维纪律不是代码闸门**（ADR-0033 D5）：飞书长连接是集群模式不广播，
//! 同 `app_id` 多实例只有其一随机收到事件；robit 的 `DirectoryLock` 只在它的 bin、
//! 库层 `connect()` 不持锁 ⇒ 本进程嵌入消费没有任何进程间互斥。adapter 启动会打
//! 一条 WARN，本模块另打一条带 `app_id` 与凭据指纹的 INFO，让「两个环境是不是
//! 同一份凭据」当场可辨（`07` C23⑤ 第二半的同件，飞书先落）。
//!
//! 两道 fail-closed 闸门（ADR-0011 拍板⑥）：`[zimu.channels].feishu` 未启用 →
//! 本模块根本不 spawn；启用但凭据未解析（`${…}` 残留）→ 每次 run_once 拒绝并退避。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use robit_chatbot::ChatbotManager;
use robit_feishu::{FeishuConfig, FeishuPlatformAdapter};
use tokio_util::sync::CancellationToken;

use crate::agent_bridge::AgentBridge;
use crate::channel::ChannelHandle;
// bin 模块引 lib 目标：走 zimu_server:: 路径（crate:: 是 bin 自己，见 agent_bridge 同款）
use zimu_server::channel_adapter::BoundOnly;
use zimu_server::holdings_api::SharedStore;

/// 在线连接槽（推送侧"只推在线的"）：泛型槽收口在 lib `channel_push`（ADR-0017 D5），
/// 通道词汇取 `FeishuPlatformAdapter::platform_name()` = "feishu"。
pub type ActiveAdapter = zimu_server::channel_push::ActiveAdapter<FeishuPlatformAdapter>;

/// 前提（main.rs 已判）：`[zimu.channels].feishu = true` 且 Web 通道在线（共享三件套）。
/// working_dir 与 QQ/微信同源——人格、技能、会话库、`media/` 全部同源（ADR-0017 D2）。
pub fn spawn(
    bridge: Arc<AgentBridge>,
    store: SharedStore,
    working_dir: PathBuf,
    online: Arc<AtomicBool>,
    active: ActiveAdapter,
    pending: zimu_server::pending_bindings::PendingBindings,
) -> ChannelHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = CancellationToken::new();
    let handle = tokio::spawn(run_supervisor(
        bridge,
        store,
        working_dir,
        online.clone(),
        stop.clone(),
        shutdown.clone(),
        active,
        pending,
    ));
    ChannelHandle::new(stop, shutdown, handle)
}

/// run_once 的退出语义（ADR-0033 D4）：`Stopped` = 关停路径正常收束；
/// `LinkFatal` = 长连接被永久拒（重建无用，等人工改配置后重启进程）。
enum RunOutcome {
    Stopped,
    LinkFatal,
}

/// 通道管线循环。参数 8 个与 `qq_channel` / `wechat_channel` 逐一同形（三通道刻意保持
/// 可 diff 的同构形状，那两处同样触发本告警）；参数束抽象是后续件，不在本批夹带。
#[allow(clippy::too_many_arguments)]
async fn run_supervisor(
    bridge: Arc<AgentBridge>,
    store: SharedStore,
    working_dir: PathBuf,
    online: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    shutdown: CancellationToken,
    active: ActiveAdapter,
    pending: zimu_server::pending_bindings::PendingBindings,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match run_once(&bridge, &store, &working_dir, &shutdown, &stop, &online, &active, &pending).await {
            Ok(RunOutcome::Stopped) => break,
            Ok(RunOutcome::LinkFatal) => {
                online.store(false, Ordering::SeqCst);
                active.clear();
                tracing::error!(
                    "飞书长连接被永久拒绝（supervisor 致命终态）：退避重建无用，本通道停止。 \
                     请核 `[channels.feishu_bot]` 的 app_id/app_secret 是否为**企业自建应用**凭据、 \
                     应用是否已加「机器人」能力并开通 `im:message`/`im:resource`、事件订阅方式是否为长连接； \
                     改好后重启服务（飞书无扫码登录，凭据即 config/env——见 docs/08 飞书段）"
                );
                break;
            }
            Err(e) => {
                tracing::warn!("飞书通道启动/运行失败：{e:#}：退避 {backoff:?} 后重试");
            }
        }
        online.store(false, Ordering::SeqCst);
        active.clear(); // 推送侧此刻起 send 返回 None（未连接如实失败）
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // 退避睡眠可被关停即时打断
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
    online.store(false, Ordering::SeqCst);
    tracing::info!("飞书通道 supervisor 已退出");
}

/// 闸门二（fail-closed）：占位符未解析就别连——错误在启动面暴露，不等换 token 401。
/// 飞书没有「扫码产物」这条第二来源（微信 state 文件），所以 `${VAR}` 未展开是
/// 唯一的坏值形态。**只报字段名、不回显取值**（`domain` 里可能夹着内网主机名）。
fn credential_gate(cfg: &FeishuConfig) -> Result<()> {
    if cfg.app_id.contains("${") || cfg.app_secret.contains("${") {
        let field = if cfg.app_id.contains("${") { "app_id" } else { "app_secret" };
        return Err(anyhow!(
            "飞书凭据未解析（{field} 仍是 ${{VAR}} 原文）：把 ZIMU_FEISHU_APP_ID / \
             ZIMU_FEISHU_APP_SECRET 补进 backend/.robit/.env（容器则进根 .env，卷内勿放 .robit/.env）"
        ));
    }
    if cfg.domain.contains("${") {
        return Err(anyhow!(
            "飞书 domain 未解析（[channels.feishu_bot] domain 仍是 ${{VAR}} 原文）：\
             补齐对应环境变量，或删掉 domain 键走缺省（该键只有 Lark 国际版或自建网关才需要写）"
        ));
    }
    Ok(())
}

/// 凭据短指纹（**非密码学**，只用于「两个环境是不是同一个应用」的肉眼比对）：
/// FNV-1a 64 取 6 位十六进制。app_id 本身可直接入运维日志（它是标识不是密钥），
/// app_secret 永不出现在日志/API/模型可见面——`07` C23⑤ 第二半在飞书侧的落地。
fn cred_fingerprint(value: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in value.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:06x}", h & 0xff_ffff)
}

/// 一次完整的「连 → 建 → 跑」：返回即需要 supervisor 决策。
#[allow(clippy::too_many_arguments)] // 同 run_supervisor：三通道同形，后续再议参数束
async fn run_once(
    bridge: &Arc<AgentBridge>,
    store: &SharedStore,
    working_dir: &Path,
    shutdown: &CancellationToken,
    stop: &Arc<AtomicBool>,
    online: &Arc<AtomicBool>,
    active: &ActiveAdapter,
    pending: &zimu_server::pending_bindings::PendingBindings,
) -> Result<RunOutcome> {
    // 第二份 RobitConfig：不可 Clone 且 ChatbotManager::new 按值吃（QQ/微信同款）
    let config = robit_ai::load_config(None).context("飞书通道重读 config.toml 失败")?;
    let fs_cfg = FeishuConfig::from_config(&config).map_err(|e| {
        anyhow!(
            "飞书配置缺失：{e}——填 [channels.feishu_bot] 的 app_id/app_secret \
             （企业自建应用 + 机器人能力 + im:message/im:resource 权限 + 长连接订阅，见 docs/08）"
        )
    })?;
    credential_gate(&fs_cfg)?;
    // 非凭据字段留副本供启动日志（fs_cfg 随后 move 进 connect）
    let app_id = fs_cfg.app_id.clone();
    let secret_fp = cred_fingerprint(&fs_cfg.app_secret);
    let domain = fs_cfg.domain.clone();
    let throttle = fs_cfg.throttle.clone();
    let edit_min_interval_ms = fs_cfg.edit_min_interval.as_millis();
    // 回执表情（robit 0.14.0 的 `07` R24）生效值：键面用配置里的原名，排查「怎么没有
    // 正在处理」时日志与 config.toml 一一对得上（生效门 = caps.supports_typing && typing，
    // 前者 0.14.0 起为 true，故这里等价于配置位；由下面的守卫测试钉住 caps）。
    let typing_on = fs_cfg.ack_enabled;
    let typing_emoji = fs_cfg.ack_emoji.clone();
    let typing_hold_secs = fs_cfg.ack_hold.as_secs();

    // 入站媒体的字节上限复用 robit 官方键（与 Web 上传同源，ADR-0015）；
    // 注意 **0 = 不限** 在这条路上不成立（adapter 取硬上限，`07` R23 遗留②）
    let max_media_bytes = config
        .app
        .as_ref()
        .and_then(|a| a.context.as_ref())
        .and_then(|ctx| ctx.max_media_bytes)
        .unwrap_or(robit_agent::context::DEFAULT_MAX_MEDIA_BYTES);

    // connect 只做客户端装配 + 起后台任务，**不等第一次握手**：凭据错的失败点在
    // 后台以 Disconnected + supervisor_fatal 现形（库层无退出码分族，那是它 bin 的事）
    let adapter = FeishuPlatformAdapter::connect(fs_cfg, working_dir.to_path_buf(), max_media_bytes, shutdown.clone())
        .await
        .context("装配飞书长连接失败（TLS/HTTP 客户端）")?;
    // 推送侧句柄 + 终态判据句柄（出站走原始 adapter，不过白名单——QQ/微信同款）
    let supervisor = Arc::clone(&adapter);
    active.set(adapter.clone());
    let bounded = Arc::new(BoundOnly::new(adapter, store.clone(), "feishu", pending.clone()));

    let manager = ChatbotManager::new(
        bounded,
        config,
        working_dir.to_path_buf(),
        bridge.client.clone(),
        bridge.registry.clone(),
        bridge.skills_registry.clone(),
    )
    .map_err(|e| anyhow!("ChatbotManager 构造失败：{e:?}"))?;

    // **在线位是"已起链路"不是"已握手"**：`connect()` 只做客户端装配 + spawn 后台任务，
    // 不等第一次长连接握手（凭据/权限被永久拒的失败点在后台）。所以这里置 true 之后若
    // 握手失败，会立刻走 `Disconnected` → `manager.run` 返回 → fatal 腿把在线位翻回
    // false 并停止重建（health 如实报离线，界面不装在线）。窗口只有秒级，无公开
    // "已连上"查询面可等（robit 未暴露 is_connected，需要的话进 `07` R 系列）。
    online.store(true, Ordering::SeqCst);
    tracing::info!(
        "飞书通道已启动（长连接事件模式，握手在后台完成）：会话按 chat_id 独立（拍板①，单聊 user:{{open_id}} / \
         群聊 chat:{{chat_id}}），入站过绑定白名单（拍板⑤），与 QQ/微信共 robit.db 按 source 隔离"
    );
    // 出站预算与单实例判据在启动面可见（微信 12-04 事故的教训形状：排查时第一个要
    // 排除的就是「当前生效的节流参数是哪组」「两边是不是同一份凭据」）。
    // **app_secret 只打指纹**，domain 与 app_id 非凭据可直出。
    tracing::info!(
        app_id = %app_id,
        app_secret_fp = %secret_fp,
        domain = %domain,
        throttle_enabled = throttle.enabled,
        min_interval_ms = throttle.min_interval.as_millis(),
        window_sends = throttle.window_sends,
        window_secs = throttle.window_len.as_secs(),
        cooldown_secs = throttle.cooldown.as_secs(),
        max_wait_ms = throttle.max_wait.as_millis(),
        edit_min_interval_ms,
        typing_on,
        typing_emoji = %typing_emoji,
        typing_hold_secs,
        "飞书通道出站预算与凭据指纹（[channels.feishu_bot] 生效值；同 app_id 多实例只有其一收到事件）"
    );

    // 与关停令牌赛跑；run 返回 Ok 有两种截然不同的含义，靠 supervisor_fatal 分叉
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => {
            stop.store(true, Ordering::SeqCst);
            Ok(RunOutcome::Stopped)
        }
        res = manager.run(shutdown.clone()) => match res {
            // Ok(()) 既可能是优雅关停也可能是链路收摊（manager 对 Disconnected 返回 Ok）
            Ok(()) if stop.load(Ordering::SeqCst) || shutdown.is_cancelled() => Ok(RunOutcome::Stopped),
            Ok(()) if supervisor.supervisor_fatal() => Ok(RunOutcome::LinkFatal),
            // 非致命退出（含 recv Err 透传后的收敛）按可重试：交给上层退避重建
            Ok(()) => Err(anyhow!("飞书事件循环退出（未报致命终态）")),
            Err(e) => Err(anyhow!("飞书事件循环错误：{e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 凭据闸门（照 wechat_channel 的 `credential_gate_*` 两例同形）：飞书没有
    /// state 文件这条第二来源，`${VAR}` 未展开是唯一坏值形态。
    /// 用真 `FeishuConfig` 构造（字段全 pub、无 Default、无需网络）。
    /// 回执表情三字段取 robit 0.14.0 的**发布缺省**（`typing` 开 / `Typing` / 600s）：
    /// 本文件的用例只过凭据闸门，不建 adapter，所以取值只是把缺省形状钉在这里。
    fn cfg(app_id: &str, app_secret: &str, domain: &str) -> FeishuConfig {
        FeishuConfig {
            app_id: app_id.into(),
            app_secret: app_secret.into(),
            domain: domain.into(),
            throttle: robit_chatbot::ThrottleConfig::default(),
            edit_min_interval: Duration::from_millis(250),
            ack_enabled: true,
            ack_emoji: "Typing".into(),
            ack_hold: Duration::from_secs(600),
        }
    }

    #[test]
    fn credential_gate_rejects_unresolved_placeholder() {
        let e = credential_gate(&cfg("cli_x", "${ZIMU_FEISHU_APP_SECRET}", "https://open.feishu.cn"))
            .expect_err("占位符未解析必须拒连");
        let msg = format!("{e:#}");
        assert!(msg.contains("app_secret"), "点名失效字段：{msg}");
        assert!(msg.contains("ZIMU_FEISHU_APP_ID"), "给出可执行的处置（补哪个环境变量）：{msg}");

        // app_id 未解析同样拒，且报错点的是 app_id 而非 secret（不误导）
        let e = credential_gate(&cfg("${ZIMU_FEISHU_APP_ID}", "sec", "https://open.feishu.cn"))
            .expect_err("app_id 占位符也拒");
        assert!(format!("{e:#}").contains("app_id"));

        // domain 单独一支：处置指引不同（该键只在 Lark / 自建网关才需要），
        // 且**不回显占位符原文**——里面可能夹着内网主机名（robit 评审 M-5 同款顾虑）
        let e = credential_gate(&cfg("cli_x", "sec", "${FS_DOMAIN}")).expect_err("domain 占位符也拒");
        let msg = format!("{e:#}");
        assert!(msg.contains("domain"), "点名失效字段：{msg}");
        assert!(!msg.contains("FS_DOMAIN"), "不回显占位符原文：{msg}");
    }

    #[test]
    fn credential_gate_passes_real_values() {
        assert!(credential_gate(&cfg("cli_abc", "sec-really", "https://open.feishu.cn")).is_ok());
    }

    /// 指纹：同值稳定、异值不同、定长 6 位——它是「两边是不是同一个应用」的
    /// 唯一可日志化判据（app_secret 本身永不入日志）。
    #[test]
    fn cred_fingerprint_is_stable_short_and_never_the_secret() {
        let a = cred_fingerprint("same-secret");
        let b = cred_fingerprint("same-secret");
        let c = cred_fingerprint("other-secret");
        assert_eq!(a, b, "同值必须同指纹（跨进程可比）");
        assert_eq!(a.len(), 6);
        assert_ne!(a, c);
        assert!(!a.contains("secret"), "指纹不得含原值片段");
    }

    /// **R24 到货钉子**：飞书端的输入状态指示（回执表情徽章）由 robit 0.14.0 的
    /// `set_typing` 实现渲染，本仓的接线是「caps 翻位即亮、零代码」——成立前提是
    /// ① 框架宣称支持 ② 装饰器不吃掉宣称 ③ 两条 typing 转发早已在位（ADR-0032 +
    /// `boundonly_forwards_typing`）。这里钉 ① 与 ②：若上游把位翻回 false（或哪天
    /// 本仓给 `BoundOnly` 加了能力裁剪），徽章会**静默消失**，症状离原因很远，
    /// 所以让它在这条断言上响。
    #[test]
    fn feishu_typing_capability_survives_the_decorator() {
        use robit_chatbot::PlatformAdapter;

        // ① 框架侧宣称：0.13.0 及以前是 false（`supports_typing: false`，理由是
        // 「飞书无 typing API」），0.14.0 起为 true——`set_typing` 在这一端渲染成
        // 触发消息上的表情回复徽章，不是 no-op。
        assert!(
            FeishuPlatformAdapter::capabilities().supports_typing,
            "robit 侧 supports_typing 若被翻回 false，飞书端「正在处理」徽章会静默消失（07 R24）"
        );
        // ② 装饰器不改宣称：BoundOnly 的 capabilities() 是原样转发，白名单只拦出站
        // 消息，不该吃掉能力位（R19 那条纪律的另一面）。
        assert!(
            <BoundOnly<FeishuPlatformAdapter> as PlatformAdapter>::capabilities().supports_typing,
            "BoundOnly 不得裁剪平台能力位"
        );
    }
}

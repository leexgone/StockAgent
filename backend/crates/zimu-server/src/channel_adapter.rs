//! IM 入站白名单装饰器（T5/ADR-0011 拍板⑤）：`PlatformAdapter` 的**纯组合**包装——
//! 不绕 trait、不改 robit，绑定判定表在 `zimu.db channel_bindings`。
//!
//! 语义（拍板：绑定关系界面管理、连接参数配置文件）：
//! - **入站闸门**：`recv_event` 里未绑定 chat 的消息**静默丢弃 + 日志留 chat_id
//!   + 记入待绑定队列**（不回「未绑定」提示——避免任何 QQ 用户发一条就收到回复
//!   的骚扰面；待绑定队列经 `GET /api/channel_bindings/pending` 在绑定卡自动
//!   列出，主人一键绑定——观察自动化、授权仍人工，ADR-0017 D3 补记）；
//! - **出站不拦**：`send_message` 等透传 inner——主动推送（T6）走宿主自持的 inner
//!   Arc 或这里的透传均可，白名单是「谁能对子木说话」，不是「子木能答谁」的
//!   第二道闸（绑定即授权，解绑后回复自然停：入站没了，出站由推送侧另行判定）；
//! - **判定失败按未绑定**（fail-closed）：store 出错时宁可不回应答，日志吼出来；
//! - `capabilities()` 是 trait 关联静态函数——generic impl 里 `T::capabilities()`
//!   静态转发即可，装饰器不改变平台能力宣称；
//! - **trait 的默认方法也必须逐条转发**（ADR-0032）：默认实现是 no-op / 读 caps，
//!   平台真实现另有更精确的判定——`set_typing` + `typing_enabled` 即此例（不转发
//!   则装饰器静默吞掉微信「正在输入」，且无视 `typing = false` 的显式关闭）；
//!   `send_message_best_effort` + `hint_policy` 同族第二面（ADR-0033 D7）：前者不转发
//!   即吃 trait 默认「转调 send_message」，飞书/微信的「预算满即跳过、零请求」语义
//!   消失，进度提示反过去占 per-chat 发送额度；后者不转发即按 caps 决策略过配置的
//!   instance 级覆盖。robit 每加一个默认方法，这里都要过一遍（守卫测试
//!   `boundonly_forwards_typing` / `boundonly_forwards_best_effort_and_hint_policy`）。

use std::sync::Arc;

use async_trait::async_trait;
use robit_agent::error::Result;
use robit_chatbot::{HintPolicy, PlatformAdapter, PlatformCaps, PlatformEvent, SendResult, UploadResult};

use crate::holdings_api::SharedStore;
use crate::pending_bindings::PendingBindings;

pub struct BoundOnly<T: PlatformAdapter> {
    inner: Arc<T>,
    store: SharedStore,
    /// 通道词汇表（'qq'/'wechat'）；与 channel_bindings.channel 列同源
    channel: &'static str,
    /// 待绑定观察队列（丢弃路径顺手记录；入列 ≠ 放行）
    pending: PendingBindings,
}

impl<T: PlatformAdapter> BoundOnly<T> {
    pub fn new(inner: Arc<T>, store: SharedStore, channel: &'static str, pending: PendingBindings) -> Self {
        Self { inner, store, channel, pending }
    }

    /// inner 句柄（T6 推送侧要自持原始 adapter 出站；decorator 也转发出站，
    /// 保留取用口让两条路都通）
    pub fn inner(&self) -> &Arc<T> {
        &self.inner
    }

    /// 单点判定：失败按未绑定处理（fail-closed）并如实 warn。
    fn is_bound(&self, chat_id: &str) -> bool {
        match zimu_agent::lock(&self.store).is_channel_bound(self.channel, chat_id) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("绑定表读取失败（按未绑定丢弃入站）：{e:#}");
                false
            }
        }
    }
}

#[async_trait]
impl<T: PlatformAdapter + 'static> PlatformAdapter for BoundOnly<T> {
    fn capabilities() -> PlatformCaps {
        // 静态转发：装饰不改变平台能力（robit 若把它改成 self 方法更灵活，R8 素材已减一条）
        T::capabilities()
    }

    fn platform_name() -> &'static str {
        // 静态转发（0.2.0/H2）：source 归真实平台，装饰器不改名——
        // ChatbotManager 用它落 sessions.source，白名单装饰不产生新平台身份
        T::platform_name()
    }

    async fn recv_event(&self) -> Result<PlatformEvent> {
        loop {
            let ev = self.inner.recv_event().await?;
            match &ev {
                PlatformEvent::Message(msg) => {
                    if self.is_bound(&msg.sender.chat_id) {
                        return Ok(ev);
                    }
                    // 静默丢弃 + 留案底：chat_id 进日志 + 待绑定队列（绑定卡自动列出）
                    tracing::info!(
                        "未绑定会话来消息，丢弃：channel={} chat_id={} text={:.40}",
                        self.channel,
                        msg.sender.chat_id,
                        msg.text,
                    );
                    self.pending.record(self.channel, &msg.sender.chat_id, &msg.text);
                }
                // Disconnected / Other 原样透传（宿主 supervisor 负责处理）
                _ => return Ok(ev),
            }
        }
    }

    async fn send_message(&self, chat_id: &str, text: &str) -> Result<SendResult> {
        self.inner.send_message(chat_id, text).await
    }

    async fn edit_message(&self, chat_id: &str, msg_id: &str, text: &str) -> Result<()> {
        self.inner.edit_message(chat_id, msg_id, text).await
    }

    async fn upload_file(&self, chat_id: &str, file_path: &str, media_type: &str) -> Result<UploadResult> {
        self.inner.upload_file(chat_id, file_path, media_type).await
    }

    async fn send_media_message(
        &self,
        chat_id: &str,
        file_url: &str,
        file_name: &str,
        media_type: &str,
    ) -> Result<SendResult> {
        self.inner.send_media_message(chat_id, file_url, file_name, media_type).await
    }

    /// 忙碌状态信号转发（robit 0.10.0 微信原生 typing，ADR-0032）：装饰器不改平台
    /// 能力宣称，也就不该吃掉能力——不覆写则吃 trait 默认 no-op，灯**永远不亮**且
    /// 一声不响（真机形态：微信端全程无「正在输入」）。typing 是出站 ephemeral
    /// 信号，不产消息、不经入站白名单判定，属本文件既有的「出站不拦」面。
    async fn set_typing(&self, chat_id: &str, active: bool) -> Result<()> {
        self.inner.set_typing(chat_id, active).await
    }

    /// 策略同样转发：微信的 `typing_enabled` 实现读 `[channels.wechat_bot] typing`
    /// 配置门（不看 caps），而 trait 默认实现读 `capabilities().supports_typing`——
    /// 不转发就等于**绕过操作者的显式关闭**。
    fn typing_enabled(&self) -> bool {
        self.inner.typing_enabled()
    }

    /// **尽力而为出站必须转发**（ADR-0033 D7，与 typing 同族第二面）：robit 基座的
    /// 进度提示投递走的就是这个方法（`manager.rs:95` `PlatformSenderBridge` →
    /// `send_message_best_effort`），而 trait 默认实现是「转调 `send_message` 并
    /// `map(Some)`」——不覆写就等于把飞书的 `WaitMode::Final`（必达、排队等预算、
    /// 失败硬 `Err`）塞给一条本可丢弃的提示：提示开始**占 per-chat 发送额度**，
    /// 正是框架刻意要避免的那件事（robit CHANGELOG 0.13.0 飞书段）。微信侧
    /// `platform.rs:1310` 有同款真实现（配额紧张跳过）。
    async fn send_message_best_effort(&self, chat_id: &str, text: &str) -> Result<Option<SendResult>> {
        self.inner.send_message_best_effort(chat_id, text).await
    }

    /// 提示策略同样转发（同族）：微信的 `hint_policy` 读 `[channels.wechat_bot]`
    /// 的 instance 级配置门（`platform.rs:1272`），trait 默认实现读
    /// `capabilities().progress_hints`——不转发就绕过操作者的显式配置。当前部署
    /// 未配 `progress_hint` 故行为逐位不变（由守卫测试钉住这一判定，不靠推断）。
    fn hint_policy(&self) -> HintPolicy {
        self.inner.hint_policy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{mock_platform, msg, tmp_store};
    use robit_chatbot::{MarkdownFeatures, PlatformCaps};

    // 事件队列 + 出站记录（共享装置 testutil，ADR-0017 B3；caps 保持原 100 上限）
    // progress_hints（robit 0.4.0 新字段）：mock 平台缺省 always——提示策略不在
    // 白名单测试面，任何值不影响断言。
    // robit 0.6.0 起 PlatformCaps #[non_exhaustive]：字面量构造迁移为
    // default() + 逐字段覆写（全仓库唯一迁移点），字段值逐位保持原样。
    mock_platform!(MockPlatform, "mock", {
        let mut caps = PlatformCaps::default();
        caps.supports_edit = false;
        caps.returns_msg_id = true;
        caps.supports_markdown = false;
        caps.markdown_features = MarkdownFeatures::default();
        caps.max_message_length = 100;
        caps.supports_images = false;
        caps.supports_files = false;
        caps.max_upload_size = 0;
        caps.progress_hints = robit_chatbot::HintPolicy::Always;
        caps
    });

    #[tokio::test]
    async fn unbound_chat_silently_dropped_until_bound() {
        let store = tmp_store("unbound");
        let pending = crate::pending_bindings::PendingBindings::default();
        let mock = MockPlatform::with(vec![msg("private:EVE", "骚扰"), msg("private:ME", "正主")]);
        let adapter = BoundOnly::new(mock.clone(), store.clone(), "qq", pending.clone());

        // 未绑定：EVE 被吞，循环取到下一条 ME——同样未绑定 → 队列耗尽 Err
        let ev = adapter.recv_event().await;
        assert!(ev.is_err(), "全部未绑定 → 透传 inner 耗尽错误，不造幽灵消息");
        // 丢弃路径记入待绑定队列（观察自动化、授权仍人工）
        let rows = pending.list();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.chat_id == "private:EVE" && r.last_text == "骚扰"));

        // 绑定 ME 后：EVE 照旧吞、ME 放行
        zimu_agent::lock(&store).bind_channel("qq", "private:ME", "private", "本人", "2026-11-07 09:00").unwrap();
        let mock = MockPlatform::with(vec![msg("private:EVE", "骚扰"), msg("private:ME", "正主")]);
        let adapter = BoundOnly::new(mock, store.clone(), "qq", pending.clone());
        let got = adapter.recv_event().await.expect("绑定会话应放行");
        match got {
            PlatformEvent::Message(m) => assert_eq!(m.sender.chat_id, "private:ME"),
            other => panic!("期望 Message，得到 {other:?}"),
        }
    }

    #[tokio::test]
    async fn outbound_and_nonmessage_events_pass_through() {
        let store = tmp_store("outbound");
        // Other/Disconnected 不经白名单
        let mock = MockPlatform::with(vec![PlatformEvent::Other(serde_json::json!({"raw": 1}))]);
        let adapter = BoundOnly::new(mock.clone(), store.clone(), "qq", Default::default());
        assert!(matches!(adapter.recv_event().await.unwrap(), PlatformEvent::Other(_)));

        // 出站透传（推送侧语义在 T6：出站不受入站闸门约束）
        adapter.send_message("private:ANY", "推送").await.unwrap();
        assert_eq!(mock.sent.lock().unwrap().as_slice(), [("private:ANY".to_string(), "推送".to_string())]);

        // 能力宣称静态转发
        assert_eq!(BoundOnly::<MockPlatform>::capabilities().max_message_length, 100);
    }

    /// 微信闸门（ADR-0017）：装饰器零改动换 channel 词汇——未绑定静默丢弃、
    /// 绑定放行、判定键是 wechat 自己的 chat_id 命名空间（private:{ilink_user_id}）
    #[tokio::test]
    async fn wechat_gate_same_decorator_new_channel() {
        let store = tmp_store("wechat-gate");
        // QQ 绑定不放行微信会话（通道词汇隔离）
        zimu_agent::lock(&store).bind_channel("qq", "private:WXME", "private", "跨通道同名", "2026-11-17 09:00").unwrap();
        let pending = crate::pending_bindings::PendingBindings::default();
        let mock = MockPlatform::with(vec![msg("private:WXME", "微信来消息")]);
        let adapter = BoundOnly::new(mock, store.clone(), "wechat", pending.clone());
        assert!(adapter.recv_event().await.is_err(), "qq 绑定不算 wechat 绑定 → 丢弃至耗尽");
        assert_eq!(pending.list()[0].channel, "wechat", "待绑定记录带本通道词汇");

        zimu_agent::lock(&store).bind_channel("wechat", "private:WXME", "private", "本人微信", "2026-11-17 09:01").unwrap();
        let mock = MockPlatform::with(vec![msg("private:EVE", "骚扰"), msg("private:WXME", "正主")]);
        let adapter = BoundOnly::new(mock, store.clone(), "wechat", pending);
        match adapter.recv_event().await.expect("绑定会话应放行") {
            PlatformEvent::Message(m) => assert_eq!(m.sender.chat_id, "private:WXME"),
            other => panic!("期望 Message，得到 {other:?}"),
        }
    }

    /// typing 与 best-effort 专用装饰对象（守卫测试用，不复用 `mock_platform!`：宏按
    /// (名字, caps) 生成，容不下「实例级策略」这一维）。四处形状刻意与 caps 宣称互相
    /// 矛盾——`capabilities()` 报 wechat 真值（supports_typing=true、
    /// progress_hints=Off），实例面却 `typing_enabled=false`（模拟 `typing = false`
    /// 显式关闭）、`hint_policy=Always`（模拟配置覆盖）、`send_message_best_effort`
    /// 返回 `Ok(None)` 且**不进 sent**（模拟预算满即跳过）：
    /// 默认实现看 caps / 转调 send_message、真转发看实例，一眼分辨吃没吃。
    struct TypingMock {
        lights: std::sync::Mutex<Vec<(String, bool)>>,
        sent: std::sync::Mutex<Vec<(String, String)>>,
        enabled: bool,
        /// best-effort 调用记录（与 sent 分开：走了 send_message 就说明没转发）
        skipped: std::sync::Mutex<Vec<String>>,
        /// instance 级提示策略覆盖（微信 `progress_hint` 配置门的同形替身）
        hint: Option<HintPolicy>,
    }

    #[async_trait]
    impl PlatformAdapter for TypingMock {
        fn capabilities() -> PlatformCaps {
            PlatformCaps::wechat()
        }
        fn platform_name() -> &'static str {
            "wechat"
        }
        async fn recv_event(&self) -> Result<PlatformEvent> {
            Err(robit_agent::error::AgentError::InternalError("本测试不喂入站事件".into()))
        }
        async fn send_message(&self, chat_id: &str, text: &str) -> Result<SendResult> {
            self.sent.lock().unwrap().push((chat_id.into(), text.into()));
            Ok(SendResult { msg_id: "mock".into() })
        }
        async fn set_typing(&self, chat_id: &str, active: bool) -> Result<()> {
            self.lights.lock().unwrap().push((chat_id.into(), active));
            Ok(())
        }
        fn typing_enabled(&self) -> bool {
            self.enabled
        }
        async fn send_message_best_effort(&self, chat_id: &str, _text: &str) -> Result<Option<SendResult>> {
            self.skipped.lock().unwrap().push(chat_id.into());
            Ok(None)
        }
        fn hint_policy(&self) -> HintPolicy {
            self.hint.unwrap_or_else(|| Self::capabilities().progress_hints)
        }
    }

    /// 忙碌状态信号必须穿透装饰器（ADR-0032 / robit 0.10.0 typing，`docs/07` R13⑦ 收口）。
    /// 钉住两条独立失效面：
    /// ① `set_typing` 不转发 → 吃 trait 默认 no-op，微信「正在输入」从不点亮且零日志；
    /// ② `typing_enabled` 不转发 → 默认实现按 `capabilities()` 报 true，
    ///    把操作者 `typing = false` 的显式关闭绕过去。
    /// 真机形态（升级前）：微信端全程无输入状态——本测试是它唯一的离线回归面。
    #[tokio::test]
    async fn boundonly_forwards_typing() {
        let store = tmp_store("typing");
        let inner = Arc::new(TypingMock {
            lights: std::sync::Mutex::new(Vec::new()),
            sent: std::sync::Mutex::new(Vec::new()),
            enabled: false,
            skipped: std::sync::Mutex::new(Vec::new()),
            hint: None,
        });
        let adapter = BoundOnly::new(inner.clone(), store, "wechat", Default::default());

        assert!(
            !adapter.typing_enabled(),
            "typing_enabled 须转发出站策略：默认实现读 caps 会误报 true，绕过配置显式关闭"
        );

        // 灯态原样抵达 inner（未转发则记录恒空）；且不经入站白名单——
        // typing 是出站 ephemeral 信号，与「谁能对子木说话」无关
        adapter.set_typing("private:UNBOUND", true).await.unwrap();
        adapter.set_typing("private:UNBOUND", false).await.unwrap();
        assert_eq!(
            inner.lights.lock().unwrap().as_slice(),
            [
                ("private:UNBOUND".to_string(), true),
                ("private:UNBOUND".to_string(), false)
            ],
            "set_typing 未转发则 trait 默认 no-op 把灯吃掉"
        );

        // hint_policy 未配置时回落 caps（wechat = Off）：这是「本批转发不改变微信
        // 现有行为」的钉子——部署未配 `progress_hint`，装饰前后取值必须同为 Off
        assert_eq!(
            adapter.hint_policy(),
            PlatformCaps::wechat().progress_hints,
            "未配置覆盖时 hint_policy 应回落 caps（现网缺省形态，转发前后逐位一致）"
        );
    }

    /// 尽力而为出站与提示策略必须穿透装饰器（ADR-0033 D7，`07` R23 消费前置）。
    /// 钉住两条失效面：
    /// ① `send_message_best_effort` 不转发 → trait 默认实现转调 `send_message`，
    ///    本可丢弃的进度提示改走「必达」模式：占 per-chat 发送额度、失败硬 Err，
    ///    且 inner 的 `Ok(None)`（跳过信号）被替换成 `Some(..)`——基座据此认为已投递；
    /// ② `hint_policy` 不转发 → 按 caps 决策，绕过操作者的 instance 级配置覆盖
    ///    （与 `typing_enabled` 同族，`wechat` caps 是 Off、配置门可翻 Always）。
    /// 飞书到货前本仓不可见（微信缺省 Off 且无群），到券后就是提示烧发送额度的实伤。
    #[tokio::test]
    async fn boundonly_forwards_best_effort_and_hint_policy() {
        let store = tmp_store("best-effort");
        let inner = Arc::new(TypingMock {
            lights: std::sync::Mutex::new(Vec::new()),
            sent: std::sync::Mutex::new(Vec::new()),
            enabled: true,
            skipped: std::sync::Mutex::new(Vec::new()),
            hint: Some(HintPolicy::Always),
        });
        let adapter = BoundOnly::new(inner.clone(), store, "wechat", Default::default());

        // ① 跳过语义必须原样抵达调用方
        let got = adapter.send_message_best_effort("user:OU", "正在看行情…").await.unwrap();
        assert!(got.is_none(), "inner 报「预算满即跳过」返回 None，未转发则默认实现把它变成 Some");
        assert_eq!(inner.skipped.lock().unwrap().as_slice(), ["user:OU".to_string()]);
        assert!(inner.sent.lock().unwrap().is_empty(), "best_effort 未转发 ⇒ 掉进 send_message ⇒ 提示真占发送额度");

        // ② 配置覆盖必须穿透（caps 宣称 Off，实例配 Always）
        assert_eq!(
            adapter.hint_policy(),
            HintPolicy::Always,
            "hint_policy 未转发则读 wechat caps 得 Off，操作者的显式配置被静默吞掉"
        );
        // 出站不拦纪律不变：best_effort 不查绑定表（未绑定会话同样透传给 inner）
    }
}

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
//!   则装饰器静默吞掉微信「正在输入」，且无视 `typing = false` 的显式关闭）。
//!   robit 每加一个默认方法，这里都要过一遍（守卫测试 `boundonly_forwards_typing`）。

use std::sync::Arc;

use async_trait::async_trait;
use robit_agent::error::Result;
use robit_chatbot::{PlatformAdapter, PlatformCaps, PlatformEvent, SendResult, UploadResult};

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

    /// typing 专用装饰对象（守卫测试用，不复用 `mock_platform!`：宏按 (名字, caps)
    /// 生成，容不下「实例级策略」这一维）。两侧形状刻意互相矛盾——
    /// `capabilities()` 宣称支持 typing（wechat 真值），实例 `typing_enabled` 报 false
    /// （模拟操作者在 `[channels.wechat_bot] typing = false` 显式关闭）：
    /// 默认实现看 caps、真转发看实例，一眼分辨装饰器有没有把方法交下去。
    struct TypingMock {
        lights: std::sync::Mutex<Vec<(String, bool)>>,
        enabled: bool,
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
        async fn send_message(&self, _chat_id: &str, _text: &str) -> Result<SendResult> {
            Ok(SendResult { msg_id: "mock".into() })
        }
        async fn set_typing(&self, chat_id: &str, active: bool) -> Result<()> {
            self.lights.lock().unwrap().push((chat_id.into(), active));
            Ok(())
        }
        fn typing_enabled(&self) -> bool {
            self.enabled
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
        let inner = Arc::new(TypingMock { lights: std::sync::Mutex::new(Vec::new()), enabled: false });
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
    }
}

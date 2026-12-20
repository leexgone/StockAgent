//! 子木 · Web 通道接线（P2-T3 起；P2-T5 桥体下沉 robit-web；P4-T6 工具面成形；
//! T1/ADR-0011 装配段抽入 `zimu_agent::assembly::AgentCore`；T3 会话真值上服务端）。
//!
//! 本文件只剩通道私有物：`WebBridge` 构造、Agent 任务 spawn、recorder 任务、
//! LlmClient / ToolRegistry / SkillRegistry 的装配在 zimu-agent::assembly（Web 桥、
//! IM 通道、调试 REPL 共用同一条线）；`Frontend` 差异是 CliFrontend 换成 robit-web 的
//! `WebFrontend`：
//!
//! * 事件下行：AgentEvent → `WebEvent`（官方 JSON schema）→ broadcast 扇出，
//!   多浏览器连接可同时观看；SSE 编码在宿主 `main.rs`；**同流分一支进 recorder**
//!   落 `chat_messages`（T3：档案状态机在 `chat_record`，thinking/通知不入库）；
//! * 输入上行：`POST /api/chat`（multipart，ADR-0015）→ `chat_upload` 落盘 media/ →
//!   `AgentBridge::submit_user_input`（**先落库再注入**，档案存标注版 text）→
//!   `WebBridge::send_message(UserInput{text, attachments})` → `Agent::run`；
//!   调度器复盘走 `submit_user_text` 薄包装（attachments 恒空），同源留痕；
//! * 工具确认：`confirm_request` 事件推给前端，`POST /api/chat/confirm` 经
//!   `WebBridge::resolve_confirm` 回填；responder 被 drop 一律按拒绝处理。
//!   ADR-0014 起确认关闭（config auto_approve=true），本回路保留为将来重开预留
//!   （重开须先补 docs/07 C13 两洞）。
//! * 回合取消：`POST /api/chat/cancel` → `AgentBridge::cancel_turn()`（ADR-0031）——
//!   `Agent::turn_cancel()` 共享句柄**不经消息队列**即停当前回合，另发一条 `Cancel`
//!   停异步长跑任务。句柄要求「Agent 构造后立即取走」，故本文件的 Agent 构造
//!   **在 spawn 之外**（这是那段代码不在闭包里的唯一原因）。
//!
//! 复活（T3）：启动时从档案取 user/assistant 文本对喂 `Agent::with_history`
//! （robit 内部 sanitize+truncate，喂全量即可）；空档案退化为 `Agent::new`
//! 原语义。工具轨迹不回灌（陈旧数字不进上下文，03「派生数字现算」）。
//!
//! 工具面（领域 16 件含写账本五件 ADR-0012/0013 + 诊断 calc_diagnosis P7-T10 + 自选三件 ADR-0025 + robit 标准面 ADR-0014，注册 27–33 随配置，含计划任务四件 ADR-0022；纪律 ADR-0024 出链）
//! 与 Skill 模板（系统技能播种进 `<wd>/.robit/skills`，ADR-0021）都在 `zimu-agent` crate；
//! 工具与 HTTP API 共用同一 store/market 句柄——`refresh_quotes` 工具与
//! `POST /api/market/refresh` 是同一条链（`zimu_agent::service`）。
//!
//! 边界：Web 通道单会话（单 Agent、单确认槽位）；IM 通道（per-chat_id，T5）与
//! 档案端点（`chat_api`）在同一 AgentCore 上继续演进（ADR-0011）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, Context};
use robit_agent::event::new_session_id;
use robit_agent::storage::{message_to_chat_message, MessageData};
use robit_agent::{Agent, MediaAttachment, TurnCancel};
use robit_ai::{ChatCompletionRequestMessage, RobitConfig};
use robit_web::{WebBridge, WebEvent};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use zimu_agent::assembly::AgentCore;
use zimu_agent::SharedStore;
use zimu_market::MarketApi;

// bin 模块引用 lib 目标（zimu-server 双目标布局：crate:: 是 bin 自己）；
// 锁助手走 zimu-agent::lock（公共面，中毒不毒化与 holdings_api 私有 lock 同语义）
use zimu_agent::lock;
use zimu_server::chat_record::{ts_now, RecorderCore, RowSpec, WEB_SESSION};

// ============================================================================
// AgentBridge —— main 持有的接线端子（通用桥体在 robit_web::WebBridge）
// ============================================================================

pub struct AgentBridge {
    /// 事件订阅 / 消息注入 / 确认回填都在 WebBridge 上
    pub web: WebBridge,
    /// 会话档案写入口（与 HTTP API 同一份 store；submit_user_input 先落库后注入）
    pub store: SharedStore,
    /// 工作目录（ADR-0015：附件标注 `describe_with_local` 的 base，相对路径显示）
    pub working_dir: PathBuf,
    /// 装配三件套的公共句柄（T5：QQ 通道 ChatbotManager 与 Web 共用同一
    /// LlmClient/ToolRegistry/SkillRegistry——共享 Arc 多 Agent 是框架自家姿势）
    pub client: Arc<robit_ai::LlmClient>,
    pub registry: Arc<robit_agent::ToolRegistry>,
    pub skills_registry: Arc<robit_agent::SkillRegistry>,
    /// 宿主元数据：SSE 首帧 connected 用
    pub profile: String,
    pub model: String,
    pub tools: Vec<String>,
    /// 已加载的 Skill 名（启动日志/诊断）
    pub skills: Vec<String>,
    /// 回合取消句柄（robit 0.9.0 `TurnCancel`，ADR-0031）：Agent 每个回合开始时
    /// 装填 token 并在 step 边界 / 流式 chunk 两处轮询，宿主随时 `cancel()` 即停——
    /// **不经 `message_rx`、不排队**，这是 Web「取消」按钮从空操作变成真取消的那条线。
    pub turn_cancel: TurnCancel,
    _agent: JoinHandle<()>,
    _recorder: JoinHandle<()>,
}

impl AgentBridge {
    /// 注入一条纯文本用户消息（调度器复盘 / reset 走这里）： attachments 恒空。
    pub async fn submit_user_text(&self, text: String) -> anyhow::Result<()> {
        self.submit_user_input(text, Vec::new()).await
    }

    /// **停止当前回合**（ADR-0031 / `07` C19）。做两件事，各管一层，缺一不可：
    /// 1. `turn_cancel.cancel()` —— 停回合：不再发起下一次 LLM 调用、不再执行尚未
    ///    开跑的工具批次、已流出的正文保留（robit 在两处检查点上收口）。
    /// 2. 发 `FrontendMessage::Cancel` —— 停后台异步任务（生图那类 `is_pending` 的
    ///    长跑工具）。这一层 `TurnCancel` 管不到（它只管回合循环），而 `Cancel` 又
    ///    **只能**停这一层——robit 文档明写它在 `run_turn` 期间根本不被读取，
    ///    所以单独发它就是 0.9.0 之前那个假按钮。两条一起发 = 按钮语义完整。
    ///
    /// 返回 `true` = 确有进行中的回合被停；`false` = 当前空闲，什么都没发生。
    /// 空闲误按不会把会话打死（robit `cancel()` 顺手装填新 token），但**回显必须
    /// 区分这两件事**——旧实现无脑回 202「已请求取消」，是拿假承诺冒充动作完成。
    ///
    /// 如实边界（写进 `02` 与前端回显，不藏）：正在执行的**那一批工具会跑完**才在
    /// step 边界停下——robit 没有给 bash 接进程级 kill，工具轮询也不读 cancel_token。
    pub async fn cancel_turn(&self) -> bool {
        let stopped = self.turn_cancel.cancel();
        // 异步任务那一路尽力送达即止：Agent 循环已退出时 send 报错，
        // 此时回合也不可能存在，不影响返回值。
        if let Err(e) = self
            .web
            .send_message(robit_agent::FrontendMessage::Cancel)
            .await
        {
            tracing::debug!("取消消息未送达（Agent 循环可能已退出）：{e:?}");
        }
        if stopped {
            tracing::info!("Web：已请求取消当前回合（在跑的工具批次会先完成）");
        }
        stopped
    }

    /// 注入用户消息 + 附件（ADR-0015）：**先落档案再进通道**。
    /// - 档案存「原文 + 每附件标注行」（QQ `annotated_text` 同款，零 schema 改动）；
    ///   模型收**原文 + attachments**——Agent `build_user_message` 恰好标注一次，
    ///   不双重（图像走本地优先 vision，非图像追加路径标注由标准工具读）。
    /// - 档案写失败 → 不注入（拒绝"模型记得、档案没有"的分叉）；
    /// - 档案成功、通道失败（agent 刚退出）→ 行留在档案里，重启复活时经
    ///   `with_history` 回灌（标注随 r.text 留存）——档案即队列，语义诚实。
    pub async fn submit_user_input(
        &self,
        text: String,
        attachments: Vec<MediaAttachment>,
    ) -> anyhow::Result<()> {
        // `/context` 是 Agent 自己吞掉的只读自省命令（robit agent.rs 拦截分支：不入
        // history、不触达 LLM、只回一帧 ContextInfo）。它既不会产出任何 assistant 行，
        // 报告帧按 ADR-0011 也不入库——照旧「先落库再注入」就会留下一条永久孤行，
        // 并在下次复活时被当成主人说过的话回灌进模型。故此处跳过档案（ADR-0030 D2，
        // 与 robit-chatbot Manager 的 /context 不落库同语义）。
        // 带附件时不跳过：附件已经真的落盘了，档案里没记录比孤行更糟。
        let archive = attachments.is_empty() && !swallowed_by_agent(&text);
        if archive {
            let archive_text = annotated_text(&text, &attachments, &self.working_dir);
            lock(&self.store)
                .append_chat_message(WEB_SESSION, "user", &archive_text, None, &ts_now())
                .context("会话档案写入失败，消息未注入")?;
        }
        self.web
            .send_message(robit_agent::FrontendMessage::UserInput { text, attachments })
            .await
            .map_err(|_| anyhow!("Agent 已退出，消息未注入"))
    }
}

/// **Agent 会吞掉、不转成模型回合**的斜杠命令判定。
///
/// 语义逐字照 robit-agent 0.9.0 `agent.rs` 的 `parse_context_command`（先 `trim()`，
/// 整串等于 `/context` 或以 `/context ` 开头——带空格分隔符，故 `/contextxyz`、
/// `/context-thing` 不算命令，会作为普通消息进模型）。大小写也照它：Agent 是**大小写
/// 敏感**的（`/CONTEXT` 会被当成普通消息发给模型），这里的过滤器必须与拦截集合**精确
/// 一致**——多筛会让模型答了而档案没记，少筛才会留孤行。
///
/// 只列 Agent 层吞掉的两类里需要档案过滤的那一个：`/clear` 不在名单内，因为它会走
/// TextDelta 回一行 `[Conversation history cleared]` → recorder 落 assistant 行，
/// 成对不孤（其「清了 Agent 内存但档案照旧」的分叉另记 `07` C22）。
/// `/stop` `/cancel` `/new` `/list` `/switch` `/help` `/schedule` 是 **robit-chatbot
/// Manager 层**命令，Web 桥没有 Manager，这些串会原样进模型——必须照普通消息落档。
fn swallowed_by_agent(text: &str) -> bool {
    let t = text.trim();
    t == "/context" || t.strip_prefix("/context ").is_some()
}

/// 档案标注版文本（照 robit-chatbot manager.rs:839-856 `annotated_text`）：
/// 原文 + 每附件一行 `describe_with_local(Some(working_dir))`（相对路径显示）。
/// 只供档案/复活回灌；模型侧标注由 Agent 追加一次，这里不重复进模型。
fn annotated_text(text: &str, attachments: &[MediaAttachment], working_dir: &Path) -> String {
    let mut out = text.to_string();
    for att in attachments {
        out.push('\n');
        out.push_str(&att.describe_with_local(Some(working_dir)));
    }
    out
}

/// 装配并启动 Web 通道 Agent（原料 = `AgentCore`，与 CLI/IM 通道同一装配线）。
/// `config` 被消耗进 core：`Agent::new` 需要 `config.app.context` 的引用，
/// core 持有一份（RobitConfig 不可 Clone，见 assembly 模块头）。
/// store/market 与 HTTP API 是同一份句柄（工具数字与端点数字同源）。
pub fn spawn_agent(
    working_dir: PathBuf,
    config: RobitConfig,
    store: SharedStore,
    market: Arc<dyn MarketApi>,
) -> anyhow::Result<AgentBridge> {
    // 复活历史（T3）：在 assemble 消耗 store 前取档案；空档案走 Agent::new 原路
    let history = load_history(&store)?;
    if !history.is_empty() {
        tracing::info!("会话复活：从档案回灌 {history} 条 user/assistant 消息", history = history.len());
    }

    let core = AgentCore::assemble(working_dir, config, store.clone(), market)?;

    // 诊断日志与 T1 拆分前逐字等价（冒烟对账锚点：模型行 + 工具/Skill 行）
    tracing::info!(
        "Agent 模型：{}/{}，api_key: {}",
        core.profile,
        core.model,
        core.api_key_masked()
    );
    tracing::info!(
        "领域工具 {} 个：{}；Skill {} 个：{}",
        core.tool_names.len(),
        core.tool_names.join(", "),
        core.skill_names.len(),
        if core.skill_names.is_empty() { "（无）".into() } else { core.skill_names.join(", ") }
    );

    let profile = core.profile.clone();
    let model = core.model.clone();
    let tools = core.tool_names.clone();
    let skills = core.skill_names.clone();

    // Agent::new 的参数在 move core 字段之前逐个取好（借用/部分移动互斥）
    let memory = core.memory()?;
    let context_config = core.context_config();
    let context_window = core.context_window();
    // 0.8.0：[app.retry] LLM 超时/重试策略——Web 桥自有 Agent 显式接线
    // （IM 通道由 ChatbotManager 内部同款接线，manager.rs）
    let retry = core.retry_settings();
    // 0.9.0：[app.max_steps] 单回合步数上限（R18）——Web 桥同需显式接线，
    // 否则 Web 会话仍是 robit 默认 20 轮而 IM 吃配置（三处不同源的畸形）。
    let max_steps = core.max_steps();
    let working_dir = core.working_dir.clone();
    // ADR-0015：bridge 留一份 working_dir 供附件标注 base（本体 move 进 Agent 构造）
    let working_dir_for_bridge = working_dir.clone();
    let auto_approve = core.auto_approve;
    // 三件套公共句柄（T5 QQ 通道消费；Arc clone 廉价）
    let client_arc = core.client.clone();
    let tools_arc = core.tools.clone();
    let skills_arc = core.skills.clone();

    let mut web = WebBridge::new(256, 16);
    let frontend = web.frontend();
    let subagent = core.subagent_context(frontend.clone(), &memory);
    let message_rx = web.take_message_rx();

    // recorder（T3）：订阅同一 broadcast 落档案。订阅发生在 Agent 启动前，
    // broadcast 语义「订阅前不补发」——从此刻起的事件全部进档案。
    let recorder_rx = web.subscribe();
    let recorder_store = store.clone();
    let recorder = tokio::spawn(async move {
        let mut recorder_rx = recorder_rx;
        let mut core = RecorderCore::new();
        loop {
            match recorder_rx.recv().await {
                Ok(ev) => {
                    let rows = core.on_event(&ev);
                    if !rows.is_empty() {
                        persist_rows(&recorder_store, rows, &ev);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("会话档案 recorder 落后 {n} 帧：当轮标注「档案不完整」");
                    core.on_lagged();
                }
                Err(broadcast::error::RecvError::Closed) => {
                    tracing::info!("WebBridge 已释放，档案 recorder 退出");
                    break;
                }
            }
        }
    });

    let agent = if history.is_empty() {
        Agent::new(
            core.client,
            core.tools,
            core.skills,
            frontend,
            context_config.as_ref(),
            context_window,
            working_dir,
            auto_approve,
            HashMap::new(),
            memory,
            None, // custom_prompt（0.2.0/H6）：Web 桥维持 agent.md 查找路径，人格注入另案拍板
        )
        .with_retry_settings(retry)
        .with_max_steps(max_steps)
    } else {
        Agent::with_history(
            core.client,
            core.tools,
            core.skills,
            frontend,
            context_config.as_ref(),
            context_window,
            working_dir,
            auto_approve,
            HashMap::new(),
            new_session_id(),
            history,
            memory,
            None, // custom_prompt（0.2.0/H6）：同上
        )
        .with_retry_settings(retry)
        .with_max_steps(max_steps)
    };

    let agent = match subagent {
        Some(ctx) => agent.with_subagent(ctx),
        None => agent,
    };

    // 回合取消句柄（ADR-0031 / `07` C19）：**必须在 `agent.run()` 被 move 进任务之前取走**。
    // 这是本文件把 Agent 构造从 spawn 闭包里挪出来的唯一原因——句柄是 `Arc` 对，
    // clone 廉价，`/api/chat/cancel` 由此能真的掐断进行中的回合，而不是往
    // `message_rx` 队尾塞一条永远读不到的 `Cancel`（0.9.0 之前 Web 的「取消」是空操作）。
    let turn_cancel = agent.turn_cancel();

    let running = tokio::spawn(async move {
        agent.run(message_rx).await;
        tracing::warn!("Agent 运行循环已退出（/api/chat 将返回 503）");
    });

    Ok(AgentBridge {
        web,
        store,
        working_dir: working_dir_for_bridge,
        client: client_arc,
        registry: tools_arc,
        skills_registry: skills_arc,
        turn_cancel,
        profile,
        model,
        tools,
        skills,
        _agent: running,
        _recorder: recorder,
    })
}

/// 档案行落库（一行一事务——档案量小，串行锁与全站同纪律）。
fn persist_rows(store: &SharedStore, rows: Vec<RowSpec>, last_ev: &WebEvent) {
    let st = lock(store);
    for row in rows {
        let (role, text, tool_json) = match row {
            RowSpec::Tool { tool_json } => ("tool", String::new(), Some(tool_json)),
            RowSpec::Assistant { text } => ("assistant", text, None),
        };
        if let Err(e) = st.append_chat_message(WEB_SESSION, role, &text, tool_json.as_deref(), &ts_now()) {
            // 落档失败不吞：喊出来（后续 SSE 照常——展示与档案两条腿各走各的）
            tracing::warn!("会话档案写入失败（role={role}，末帧={last_ev:?}）：{e:#}");
        }
    }
}

/// 复活链路（T3）：chat_messages 全量 → user/assistant 文本对 →
/// robit `message_to_chat_message` → `Agent::with_history` 输入。
/// tool 行只供 GET 展示，不进这里（陈旧数字不回灌，03「派生数字现算」）。
fn load_history(store: &SharedStore) -> anyhow::Result<Vec<ChatCompletionRequestMessage>> {
    let rows = {
        let st = lock(store);
        // i64::MAX = 全量（store 内部饱和加探页；档案体量受个人使用上限约束）
        st.chat_messages(WEB_SESSION, i64::MAX, None)?.0
    };
    let mut history: Vec<ChatCompletionRequestMessage> = Vec::with_capacity(rows.len());
    for r in rows.iter().rev() {
        if r.role != "user" && r.role != "assistant" {
            continue;
        }
        let data = MessageData {
            id: r.id,
            role: r.role.clone(),
            content: r.text.clone(),
            tool_name: None,
            tool_call_id: None,
            tool_info: None,
            source: None, // Web 档案行无 IM 来源标记（0.2.0 schema v6 新列）
            created_at: r.ts.clone(),
        };
        match message_to_chat_message(&data) {
            Ok(m) => history.push(m),
            Err(e) => tracing::warn!("档案行 #{} 转换失败（跳过该条）：{e}", r.id),
        }
    }
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::swallowed_by_agent;

    /// 与 robit-agent `parse_context_command` 逐例对齐（0.9.0 agent.rs:1968 + 其
    /// `parse_context_command_boundaries` 用例）：过滤器宽一格就吞掉真消息（模型答了
    /// 而档案没记），窄一格就留孤行——两边都必须钉住。
    #[test]
    fn context_filter_matches_agent_parse_semantics() {
        // 吞掉
        assert!(swallowed_by_agent("/context"));
        assert!(swallowed_by_agent("  /context  "));
        assert!(swallowed_by_agent("/context detail"));
        assert!(swallowed_by_agent(" /context  json "));
        // 不吞（Agent 会当普通消息进模型 → 照旧落档）
        assert!(!swallowed_by_agent("/contextxyz"));
        assert!(!swallowed_by_agent("/context-thing detail"));
        assert!(!swallowed_by_agent("/CONTEXT"));
        assert!(!swallowed_by_agent("帮我看 /context 是干什么的"));
        // 其余斜杠命令是 chatbot Manager 层，Web 桥没有 Manager
        assert!(!swallowed_by_agent("/stop"));
        assert!(!swallowed_by_agent("/clear"));
        assert!(!swallowed_by_agent("/help"));
    }
}

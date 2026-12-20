//! 子木 · 唯一装配线（T1/ADR-0011）：`LlmClient` / `ToolRegistry` / `SkillRegistry`
//! 三个 Arc 与元数据一次装配，供多通道宿主共同消费——
//! zimu-server Web 桥（agent_bridge）、IM 通道（ChatbotManager 每会话一 Agent，T5）、
//! zimu-agent-cli（调试 REPL）。共享 Arc 多 Agent 是 robit 自家姿势
//! （robit-chatbot manager.rs 同款），不是子木发明。
//!
//! 边界（与 lib.rs 头部纪律一致）：
//! - core **不建 Frontend/桥**：一桥一会话、宿主用 key 管理是 robit-web 成文契约
//!   （bridge.rs "One bridge per session…key them in the host"），Frontend 属通道私有物；
//! - **工具面 = robit 标准面 + 领域 16 件（ADR-0014 推翻 R2；ADR-0024 纪律出链；
//!   ADR-0025 自选三件）**：标准面走公开内核
//!   `create_tools_from_config_with`（与 bootstrap 同实现：截断缺省/provider 解析/
//!   memory 模式判定内置），**不用 bootstrap_with**——它强引全局 skill 目录，违背
//!   子木 skill 单源政策（仓库 skills/ 为准）；内核路径 skill 加载主权留子木。
//!   read_image 按需补注册（内核因主模型支持图像强制跳过，独立 vision 描述非冗余）；
//!   确认关闭自动执行（config auto_approve=true，ADR-0014 拍板；信任边界扩张与
//!   防线收缩明示于 ADR-0014）；
//! - 数字口径只在 zimu-domain：本 crate 工具只取数→调领域函数→组装 JSON。
//!
//! `RobitConfig` 不可 Clone 且 `Agent::new` 需要 `app.context` 的引用——core 持一份
//! 供 Web 通道；需要按值再喂一口的宿主（ChatbotManager::new）自行 `load_config` 取
//! 第二份（配置加载可重复，robit-ai config.rs:388）。

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use robit_agent::storage::{init_db, resolve_db_path};
use robit_agent::tool::read_image::ReadImageTool;
use robit_agent::{
    create_tools_from_config_with, resolve_memory_settings, MemorySettings, RetrySettings,
    Frontend, SkillRegistry, SubAgentContext, Tool, ToolContext, ToolRegistry, ToolResult,
};
use robit_chatbot::tool::SendFileTool;
use robit_ai::{
    config::{
        resolve_subagent_dump, resolve_subagent_enabled, resolve_subagent_max_parallel,
        resolve_subagent_timeout_secs,
    },
    resolve_vision_model, ContextConfig, LlmClient, RobitConfig,
};
use zimu_market::MarketApi;

use crate::skills::load_zimu_skills;
use crate::tools::{register_domain_tools, DOMAIN_TOOL_NAMES};
use crate::{AgentDeps, SharedStore};

/// robit 标准面可能注册的工具名（tools_required 校验名单用，warn-only）。
/// 条件件（generate_image 随 key、read_image 随 vision 配置、schedule_* 随
/// `[app.schedule]` ADR-0022、subagent 系列随 `[app.subagent]`）缺席时仅 warn 不阻断；
/// 记忆四件不在此列——file 模式维持（ADR-0014），memory_mode="tools" 另案。
const STANDARD_TOOL_NAMES: [&str; 20] = [
    "read", "write", "edit", "ls", "find", "grep", "bash", "generate_image", "read_image",
    "load_skill", "search_history", "query_task",
    "schedule_create", "schedule_edit", "schedule_list", "schedule_view",
    "subagent", "subagent_status", "subagent_wait", "subagent_kill",
];

/// 装配产物：三 Arc + 通道无关元数据。日志/展示各宿主自便（server tracing、CLI println）。
pub struct AgentCore {
    /// Agent::new 的 working_dir（= 启动 cwd，canonicalize 后）；
    /// robit 的提示词/记忆搜索都以它为根（backend/ 同源是人格命中的结构前提，T8）
    pub working_dir: PathBuf,
    config: RobitConfig,
    pub client: Arc<LlmClient>,
    pub tools: Arc<ToolRegistry>,
    pub skills: Arc<SkillRegistry>,
    pub profile: String,
    pub model: String,
    /// 已排序：SSE connected 首帧的 tools 列表顺序稳定（HashMap 遍历序不定）
    pub tool_names: Vec<String>,
    pub skill_names: Vec<String>,
    pub auto_approve: bool,
}

/// 子的工具面（ADR-0034 D2）：**只放无副作用的领域查询件**。
///
/// 三条理由，缺一条这个名单就不成立：
/// ① ADR-0012 的记账纪律要「数字来自用户明示 + 先试算复述 + 落账宣读收据」，而子
///    看不到这段对话也不能问用户（robit `subagent.md` 明写 "the user will not answer
///    you"）——把 `record_trade` 交给子等于开一条不需要明示就能改账的旁路；
/// ② 子拿不到子木人格——robit `build_child` 用框架内置人格走 `custom_prompt`，
///    **有意绕过 `AGENTS.md`**（框架 D5），所以 ADR-0014 那套「禁读凭据 / 不碰程序自身
///    数据 / 破坏性操作须主人明示」在子那一端一条都不在；
/// ③ 写类领域件（`calc_advice` / `finalize_advice` 留档、`refresh_quotes` 回写、
///    自选两件、快照校正两件）都会改库，同理不下放。
///
/// `load_skill` 同样不在名单内：技能正文是给「持有写工具的那张工具表」用的（/建议
/// 要调 `finalize_advice`），交给只有查询件的子只会指挥它去做必然失败的事。
/// 名单是唯一真值——`scope_delegation` 据此裁剪，工具描述里那句只读口径据此生成。
const CHILD_TOOLS: &[&str] = &[
    "market_status", "get_quote", "get_holdings", "simulate_trade", "get_trades",
    "calc_diagnosis", "get_watchlist",
];

/// 同名顶替 robit 的 `subagent` 工具，只改一个输入：**子的镜像源**。
///
/// 派发生命周期（`SubAgentGroup`、每会话并发令牌、取消句柄、超时、完成回灌、
/// `SubagentUpdate` 里程碑）全部照框架原样走——自建 `SubAgentContext` 等于复刻
/// 一套运行时并多出第二条真相，不值当。这里只做两件事：把 `parent_tools` 换成
/// 只读镜像，以及把「本机的子是只读的」这句事实写进模型可见的工具描述（robit 自己
/// 的口径：生效值写死常量就是静默谎言，见 RFC §13-15）。
/// 与上游 `SUBAGENT_EXCLUDED_TOOLS` 是叠加关系：那六族先减，本名单再收一刀。
struct ReadOnlyDelegation {
    inner: Arc<dyn Tool>,
    tools: Arc<ToolRegistry>,
    description: String,
}

#[async_trait::async_trait]
impl Tool for ReadOnlyDelegation {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> serde_json::Value {
        self.inner.parameters_schema()
    }

    fn requires_confirmation(&self) -> bool {
        self.inner.requires_confirmation()
    }

    fn supports_async(&self) -> bool {
        self.inner.supports_async()
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &ToolContext,
    ) -> robit_agent::error::Result<ToolResult> {
        // 句柄缺席 = 上游没启用（或宿主没接线），原样转给内核，由它如实报错。
        let Some(mut child) = ctx.subagent.clone() else {
            return self.inner.execute(args, ctx).await;
        };
        child.parent_tools = self.tools.clone();
        // 逐字段复制：`ToolContext` 不是 non_exhaustive，也没有构造器，只能整份重建；
        // 除 `subagent` 外每一项都原样带过去（尤其 `turn_token`——子要能被 /stop 掐断）。
        let scoped = ToolContext {
            working_dir: ctx.working_dir.clone(),
            memory_dir: ctx.memory_dir.clone(),
            session_id: ctx.session_id.clone(),
            tool_call_id: ctx.tool_call_id.clone(),
            frontend: ctx.frontend.clone(),
            extensions: ctx.extensions.clone(),
            supports_images: ctx.supports_images,
            async_runner: ctx.async_runner.clone(),
            cancel_token: ctx.cancel_token.clone(),
            turn_token: ctx.turn_token.clone(),
            task_registry: ctx.task_registry.clone(),
            schedule: ctx.schedule.clone(),
            subagent: Some(child),
        };
        self.inner.execute(args, &scoped).await
    }
}

/// 把只读裁剪装进共享注册表（装配线末尾一次，Web / 三路 IM / CLI 因此同口径）。
fn scope_delegation(registry: &mut ToolRegistry) {
    // `[app.subagent] enabled = false` 时内核根本不注册该工具（robit bootstrap 门控），
    // 这里拿不到就直接退出——不造「工具在册却每次报 not enabled」那种形态。
    let Some(inner) = registry.get("subagent") else {
        return;
    };
    // 裁剪落在**注册表层**（robit RFC §5.3）：只扣运行期句柄的话，工具照样出现在
    // 发给模型的 schema 里，得到的是「看得见、必失败」——白烧 token 还会重试。
    let excluded: Vec<&str> = registry
        .tool_names()
        .into_iter()
        .filter(|name| !CHILD_TOOLS.contains(name))
        .collect();
    let tools = Arc::new(registry.mirror_excluding(&excluded));
    let description = format!(
        "{} In this host a delegated child is read-only: its only tools are {}.",
        inner.description(),
        CHILD_TOOLS.join(" / ")
    );
    registry.register(ReadOnlyDelegation { inner, tools, description });
}

impl AgentCore {
    /// 装配（ADR-0014 重排：skills 先行 → robit 标准面内核 → read_image 按需 →
    /// init_db → 领域 16 件叠加）。store/market 与 HTTP API 同一份句柄——
    /// 工具数字与端点数字同源（P4-T6 纪律）。
    pub fn assemble(
        working_dir: PathBuf,
        config: RobitConfig,
        store: SharedStore,
        market: Arc<dyn MarketApi>,
    ) -> anyhow::Result<Self> {
        let client = Arc::new(
            LlmClient::from_config(&config, None)
                .context("创建 LLM 客户端失败：检查 providers / default_model 配置")?,
        );
        let profile = client.profile().to_string();
        let model = client.model().to_string();

        let auto_approve = config
            .app
            .as_ref()
            .and_then(|a| a.auto_approve)
            .unwrap_or(false);
        if auto_approve {
            // 诊断而非警告：用户拍板（ADR-0014）。重开确认 = config 翻 false + 先补 C13。
            tracing::info!("工具确认已关闭，自动执行（ADR-0014 拍板；重开须先补 docs/07 C13）");
        }

        // Skill 模板先行（LoadSkillTool 构造需要 Arc<SkillRegistry>）：
        // ADR-0021——系统技能（播种源 skills_dir()，ZIMU_SKILLS_DIR 可覆盖）播种进
        // <wd>/.robit/skills（缺则播种永不覆盖），单源加载该目录（用户可自增技能）；
        // 坏文件逐条上报不致命。
        let (loaded, errors) = load_zimu_skills(&working_dir);
        for e in &errors {
            tracing::warn!("Skill 加载失败（跳过该文件）：{e}");
        }
        let skill_names: Vec<String> =
            loaded.iter().map(|s| s.frontmatter.name.clone()).collect();
        // tools_required 校验名单 = 领域 16 + 标准面可能名 + send_file（warn-only，容条件注册缺席）
        let mut available: Vec<&str> = DOMAIN_TOOL_NAMES.to_vec();
        available.extend(STANDARD_TOOL_NAMES);
        available.push("send_file");
        let skills = Arc::new(SkillRegistry::new(loaded, &available));

        // robit 标准工具面（ADR-0014）：与 bootstrap 同内核，skill 主权留子木。
        // standard_tools=None → 回退 app.enabled_tools（未设 = 全注，robit 官方语义）。
        let mut registry = create_tools_from_config_with(&config, skills.clone(), None);

        // read_image 按需补注册：内核因主模型 supports_images=true 强制跳过
        // （bootstrap.rs:361-371），独立 vision 描述与 read 图像注入互补而非冗余。
        let ctx_cfg = config.app.as_ref().and_then(|a| a.context.as_ref());
        let max_bytes = ctx_cfg.and_then(|c| c.max_output_bytes).unwrap_or(51200);
        let max_dim = ctx_cfg.and_then(|c| c.max_image_dimension).unwrap_or(1024);
        match resolve_vision_model(&config) {
            Ok(resolved) => {
                registry.register(ReadImageTool::new(
                    LlmClient::from_resolved(resolved),
                    max_dim,
                    max_bytes,
                ));
                tracing::info!("read_image 按需注册（default_vision_model 已解析）");
            }
            Err(e) => tracing::debug!("read_image 未注册（vision 模型未配置或解析失败）：{e}"),
        }

        // robit 自持会话库初始化（幂等，ADR-0014）：Web 通道从不自建库，不补则
        // search_history 报 no such table（QQ 由 ChatbotManager 自建）。库语义：
        // robit.db 存 IM 会话档案，Web 会话档案在 zimu.db（ADR-0011 通道独立）。
        let global_storage = config
            .app
            .as_ref()
            .and_then(|a| a.global_storage)
            .unwrap_or(false);
        match resolve_db_path(&working_dir, global_storage) {
            Ok(db_path) => {
                if let Some(parent) = db_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match rusqlite::Connection::open(&db_path) {
                    Ok(conn) => {
                        if let Err(e) = init_db(&conn) {
                            tracing::warn!("robit 会话库初始化失败（search_history 可能不可用）：{e}");
                        }
                    }
                    Err(e) => {
                        tracing::warn!("robit 会话库打开失败（search_history 可能不可用）：{e}");
                    }
                }
            }
            Err(e) => tracing::warn!("robit 会话库路径解析失败：{e}"),
        }

        // 领域 16 件叠加（写账本五件自动落账纪律见 tools/mod.rs 头与 ADR-0012/0013；
        // 自选三件 = ADR-0025）
        let deps = AgentDeps::new(store, market);
        register_domain_tools(&mut registry, deps);

        // send_file（ADR-0017 D9）：IM 通道发本地文件/图片给用户——robit 官方
        // QQ/微信 bin 同款注册。工具经 ToolContext.extensions 的 chatbot.platform_ext
        // 取平台句柄（ChatbotManager 每会话自动注入，manager.rs:799-808）：
        // QQ 走真实 CDN 上传、微信走 SDK send_media（upload_file 占位返回本地路径）。
        // **共享注册而非按通道重建**：工具自带平台扩展守卫，
        // Web/CLI 无扩展时调用如实报错「only available on chat platforms」，无副作用。
        registry.register(SendFileTool);
        scope_delegation(&mut registry);
        let mut tool_names: Vec<String> =
            registry.tool_names().iter().map(|s| s.to_string()).collect();
        tool_names.sort();
        let tools = Arc::new(registry);

        Ok(Self {
            working_dir,
            config,
            client,
            tools,
            skills,
            profile,
            model,
            tool_names,
            skill_names,
            auto_approve,
        })
    }

    /// 子智能体会话上下文（ADR-0034 D1）：`[app.subagent] enabled` 判假时返回 `None`，
    /// 宿主据此**不调** `with_subagent`（缺省方向 = 开，判定只走框架的
    /// `resolve_subagent_enabled`，手抄 `unwrap_or(true)` 迟早和上游漂移——同 0.9.0
    /// `max_steps` 那条「三处读同一节」纪律）。
    ///
    /// 每会话一份（因而一份 `SubAgentGroup`、一份并发配额）：Web 桥与 CLI 各在自有
    /// Agent 构造点调一次；三路 IM 由 `ChatbotManager::spawn_session_agent` 按它自己
    /// 那份 `load_config` 自动接线，本仓零代码——两侧读的是同一个 config.toml 同一节，
    /// 所以「一开全开、一关全关」。工具面裁剪不在此处，在 `scope_delegation`
    /// （共享 registry 单源，四端同口径）。
    pub fn subagent_context(
        &self,
        frontend: Arc<dyn Frontend>,
        memory: &MemorySettings,
    ) -> Option<SubAgentContext> {
        let cfg = &self.config;
        if !resolve_subagent_enabled(cfg) {
            return None;
        }
        Some(
            SubAgentContext::new(
                self.client.clone(),
                self.tools.clone(),
                self.skills.clone(),
                frontend,
                self.working_dir.clone(),
                memory.dir.clone(),
                self.context_config(),
                self.context_window(),
                // 框架 §7：子的确认姿态继承父，不另设旋钮（子木 auto_approve=true ⇒ 子
                // 的写操作同样自动执行——正是 D2 只读裁剪要挡住的那一步）。
                self.auto_approve,
                resolve_subagent_max_parallel(cfg),
                resolve_subagent_timeout_secs(cfg),
            )
            .with_dump_transcripts(resolve_subagent_dump(cfg)),
        )
    }

    /// 每个 Agent 实例各取一份记忆设置（会建目录，fallible——调用时机由宿主决定）。
    pub fn memory(&self) -> anyhow::Result<MemorySettings> {
        Ok(resolve_memory_settings(&self.config, &self.working_dir)?)
    }

    /// Agent::new 的 context_config 参数源（Clone 出来再 move core，避开借用/部分移动冲突）。
    pub fn context_config(&self) -> Option<ContextConfig> {
        self.config.app.as_ref().and_then(|a| a.context.as_ref()).cloned()
    }

    /// `[app.retry]` 解析结果（robit 0.8.0：LLM 超时/重试策略，缺节取文档默认）。
    /// 宿主在自有 Agent 构造上链 `.with_retry_settings(core.retry_settings())`——
    /// IM 通道由 ChatbotManager 内部同款接线（manager.rs），此处覆盖 Web 桥与 CLI。
    pub fn retry_settings(&self) -> RetrySettings {
        RetrySettings::from_config(self.config.app.as_ref().and_then(|a| a.retry.as_ref()))
    }

    /// `[app.max_steps]` 原值（robit 0.9.0 起真生效；缺节/缺键 = `None`）。
    /// 宿主在自有 Agent 构造上链 `.with_max_steps(core.max_steps())`——
    /// IM 通道由 ChatbotManager `spawn_session_agent` 内部同款接线（manager.rs），
    /// 此处覆盖 Web 桥与 CLI，三处读同一节。回落规则归 robit：`None` 与 `Some(0)`
    /// 都落 `DEFAULT_MAX_LOOP_ITERATIONS`（20）并对 `0` 留 warn，子木不再兜底。
    pub fn max_steps(&self) -> Option<usize> {
        self.config.app.as_ref().and_then(|a| a.max_steps)
    }

    pub fn context_window(&self) -> Option<u64> {
        self.client.resolved().context_window
    }

    /// 脱敏诊断（原 server/CLI 两处重复的 mask_secret 收到这里——日志纪律一处化）：
    /// 401 时区分「${ENV_VAR} 未替换」与「key 失效」，完整值永不进日志。
    pub fn api_key_masked(&self) -> String {
        let s = self.client.resolved().api_key.as_str();
        if s.chars().count() > 10 {
            let head: String = s.chars().take(3).collect();
            let tail: String = s.chars().skip(s.chars().count() - 4).collect();
            format!("{head}***{tail}（len {}）", s.chars().count())
        } else {
            "***（长度异常，疑似未解析）".to_string()
        }
    }
}

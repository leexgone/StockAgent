"""zimu-datafetch —— 子木行情 sidecar（P4-T3 正式化）。

FastAPI 应用工厂在 `app.py`，端点契约与降级/限频/缓存口径见 `README.md` 与
`docs/04-data-contract.md` 附录（正式契约 · P4-T3 小节）。

**版本字段（ADR-0018 D4 第四处）**：此值须与 `pyproject.toml` / `Cargo.toml`
workspace / `package.json` 同步随 tag 更新——`/healthz` 的 `version` 直接读它。
取 `importlib.metadata` 不可行：本项目无 `[build-system]`，uv 按 virtual 工程处理，
venv 里没有 dist-info（镜像内实测 `PackageNotFoundError`），故保留显式常量，
由 release.yml 的 version-guard 比对钉死漏改（`07` B21）。
"""

__version__ = "0.1.14"

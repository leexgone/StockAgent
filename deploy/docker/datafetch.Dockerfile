# syntax=docker/dockerfile:1
# 子木行情 sidecar 镜像（ADR-0018 D1）：无状态、零落盘（纯内存缓存）、无卷。
# 双架构通用（mini-racer 换名解除 arm64 wheel 阻塞，D10）；uv 钉版本与仓库开发环境一致。
#
# 两阶段构建（2026-12-03 瘦身：1.18GB → 约 450MB，功能与容器几何零变化）。
# 旧单阶段有两处纯浪费，都不是业务依赖：
#   ① uv sync 的解包缓存随层落镜像——/root/.cache/uv 实测 299MB，且 UV_LINK_MODE=copy
#      使 /app/.venv 成为该缓存的第二份拷贝（不同层删不掉，只会再加一层）；
#   ② 收尾 `chown -R 1000:1000 /app` 在 overlayfs 上逐文件 copy-up，把整个 venv
#      原样重写了一层（实测 +355MB，纯 metadata 操作的代价）。
# 现 builder 只产 /app/.venv（--no-cache 不落缓存），final 一次 COPY --chown 直接以
# 目标属主写盘，uv 二进制（54MB）也不再进运行时镜像。
# 非 root uid 1000 保留（server.Dockerfile D5 修订注：sidecar 无卷仍非 root）。

# ── 阶段 1：构建 venv（不进最终镜像）──
FROM python:3.13-slim-bookworm AS build
COPY --from=ghcr.io/astral-sh/uv:0.12.22 /uv /usr/local/bin/uv
# link-mode=copy：venv 与缓存不共享 inode（跨设备安全）；no-cache 后无第二份可共享。
# compile-bytecode：预编 .pyc（实测约 8MB）换 sidecar 冷启动免首调编译。
ENV UV_LINK_MODE=copy UV_COMPILE_BYTECODE=1
WORKDIR /app
COPY datafetch/pyproject.toml datafetch/uv.lock ./
# --no-cache 是体积主因；尾部 rm 兜住 uv 仍写入缓存目录的意外（同层，不留痕迹）
RUN uv sync --frozen --no-dev --no-cache && rm -rf /root/.cache/uv

# ── 阶段 2：运行时 ──
FROM python:3.13-slim-bookworm AS runtime
RUN useradd -u 1000 zimu && install -d -o 1000 -g 1000 /app
WORKDIR /app
# venv 与源码同路径继承 builder（uv venv 的 shebang/`pyvenv.cfg` 按绝对路径写死，
# 换路径即失效）；--chown 一次写对属主，不再产生 copy-up 重复层
COPY --from=build --chown=1000:1000 /app/.venv /app/.venv
COPY --chown=1000:1000 datafetch/zimu_datafetch/ ./zimu_datafetch/
USER zimu
EXPOSE 8300
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD python -c "import urllib.request as u; u.urlopen('http://127.0.0.1:8300/healthz', timeout=3)" || exit 1
CMD ["/app/.venv/bin/uvicorn", "zimu_datafetch.server:app", "--host", "0.0.0.0", "--port", "8300"]

# =============================================================================
# FlintTrade — Multi-stage Production Dockerfile
# =============================================================================
#
# Build:  docker build -t flinttrade:latest .
# Run:    docker run -d -p 5100:5100 flinttrade:latest
#         (add --env-file .env only if you keep a dev/server .env — none is required)
#
# This image is the backend API only. The React terminal is NOT built here:
# .dockerignore excludes packages/apps/terminal/dist, so port 5100 serves no
# UI from this image. In docker-compose the one-shot `terminal` service builds
# the UI into the terminal_dist volume and Nginx serves it — Nginx is the UI
# origin for Docker deployments.
#
# Uses uv (10x faster than pip) for dependency installation in the builder
# stage, then copies only the installed packages to a minimal runtime image.
#
# The two Rust extensions (tick_engine and flinttrade_native) are required
# parts of the backend. The native-builder stage compiles them into abi3
# wheels with the pinned Rust release; only the installed wheels reach the
# runtime image, never the Rust toolchain.
# =============================================================================

# ---------------------------------------------------------------------------
# Stage 0: Native builder — compile the Rust extensions into abi3 wheels
# ---------------------------------------------------------------------------
# The Rust release matches rust-toolchain.toml (tests/test_native_wheels.py).
# Both extensions build from the one Cargo workspace: tick_engine from
# crates/backtest-py and flinttrade_native from crates/py.
FROM rust:1.101.0-slim-trixie AS rust-toolchain

FROM ghcr.io/astral-sh/uv:python3.14-trixie-slim AS native-builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=rust-toolchain /usr/local/rustup /usr/local/rustup
COPY --from=rust-toolchain /usr/local/cargo /usr/local/cargo
# RUSTUP_TOOLCHAIN selects the copied release, so rustup never fetches
# another copy of the pinned release.
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH \
    RUSTUP_TOOLCHAIN=1.101.0

WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo/ .cargo/
COPY crates/ crates/
COPY xtask/ xtask/
COPY packages/core/native/ packages/core/native/
COPY packages/core/ticks/ packages/core/ticks/
RUN uv build --wheel --no-config --python 3.14 --out-dir /native-wheels packages/core/ticks \
    && uv build --wheel --no-config --python 3.14 --out-dir /native-wheels packages/core/native

# ---------------------------------------------------------------------------
# Stage 1: Builder — install Python dependencies with uv
# ---------------------------------------------------------------------------
FROM ghcr.io/astral-sh/uv:python3.14-trixie-slim AS builder

WORKDIR /app

# Install dependencies first (layer cache optimisation).
# SC-07: hash-verified install only — requirements.lock is the uv-exported,
# fully-hashed runtime lockfile; --require-hashes refuses any unpinned/tampered
# wheel. (requirements.txt is the loose dev input, never installed in prod.)
RUN apt-get update \
    && apt-get install -y --no-install-recommends git \
    && rm -rf /var/lib/apt/lists/*
COPY requirements.lock broker-sdk-build.lock broker-sdk-git-requirements.txt brokers.lock ./
COPY scripts/broker_sdk_environment.py scripts/broker_sdk_environment.py
RUN uv pip install --system --no-cache --require-hashes --no-deps --only-binary=growwapi -r requirements.lock
RUN python scripts/broker_sdk_environment.py repair
# The Rust extensions, built above from this checkout. --no-index keeps the
# install to exactly these two files.
COPY --from=native-builder /native-wheels /native-wheels
RUN uv pip install --system --no-cache --no-deps --no-index /native-wheels/*.whl

# ---------------------------------------------------------------------------
# Stage 2: Runtime — minimal image with only what we need
# ---------------------------------------------------------------------------
FROM python:3.14-slim-trixie AS runtime

# Install runtime dependencies: curl (health checks), tini (init system)
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl tini \
    && rm -rf /var/lib/apt/lists/*

# Create non-root user
RUN groupadd -r flinttrade && useradd -r -g flinttrade -m flinttrade

WORKDIR /app

# Copy installed Python packages from builder
COPY --from=builder /usr/local/lib/python3.14/site-packages /usr/local/lib/python3.14/site-packages
COPY --from=builder /usr/local/bin /usr/local/bin
# Fail the build, not the first backtest, if an extension is missing.
RUN python -c "import tick_engine, flinttrade_native"

# Copy application code
COPY packages/ packages/
COPY VERSION pyproject.toml pnpm-workspace.yaml brokers.lock ./
COPY .env.example .env.example

# Copy entrypoint script
COPY infra/docker/start.sh /app/start.sh
RUN chmod +x /app/start.sh

# Create data directories with correct ownership
RUN mkdir -p /data/flinttrade/audit \
             /data/flinttrade/logs \
             /data/flinttrade/strategies \
             /home/flinttrade/.flinttrade \
    && chown -R flinttrade:flinttrade /data/flinttrade \
    && chown -R flinttrade:flinttrade /home/flinttrade/.flinttrade \
    && chown -R flinttrade:flinttrade /app

# Environment
ENV PYTHONUNBUFFERED=1
ENV AUDIT_LOG_DIR=/data/flinttrade/audit
ENV FLINTTRADE_BACKEND_PORT=5100
ENV PYTHONPATH=/app/packages/core/core/src:/app/packages/core/data/src:/app/packages/core/historical/src:/app/packages/core/indicators/src:/app/packages/services/backtest/src:/app/packages/services/engine/src:/app/packages/services/screener/src:/app/packages/services/journal/src:/app/packages/services/ai/src:/app/packages/services/ditto/src:/app/packages/services/automation/src:/app/packages/integrations/gateway/src:/app/packages/integrations/webhooks/src

# Expose backend port
EXPOSE 5100

# Switch to non-root user
USER flinttrade

# Use tini as init system for proper signal handling (PID 1 reaping)
ENTRYPOINT ["tini", "--"]
CMD ["./start.sh"]

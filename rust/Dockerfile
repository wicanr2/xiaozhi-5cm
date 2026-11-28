# 小又 Rust 韌體的鎖版工具鏈：ESP-IDF v6.1 + 釘版 nightly（esp-rs/esp-idf CI 用的版本）
FROM espressif/idf:v6.1
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libudev-dev libclang-dev \
    && rm -rf /var/lib/apt/lists/*
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal \
      --default-toolchain nightly-2026-10-19 --component rust-src --component rustfmt \
    && cargo install --locked ldproxy@0.3.5 espflash@4.7.0 \
    && rm -rf /opt/cargo/registry /opt/cargo/git \
    && chmod -R a+rwX /opt/cargo /opt/rustup

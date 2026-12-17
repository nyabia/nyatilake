FROM ubuntu:26.04 AS toolchain

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        brotli build-essential ca-certificates curl git libpq-dev libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

ENV PATH="/root/.cargo/bin:${PATH}"
RUN curl -fsSL https://sh.rustup.rs -o /tmp/rustup.sh \
    && sh /tmp/rustup.sh -y --no-modify-path --profile minimal \
        --default-toolchain 1.99.1 --target wasm32-unknown-unknown \
    && rm /tmp/rustup.sh
ENV RUSTUP_TOOLCHAIN=1.99.1

RUN set -eu; \
    host="$(rustc -vV | sed -n 's/^host: //p')"; \
    case "$host" in \
        aarch64-unknown-linux-gnu) checksum=8f1a17d3218700ffbe15e6540d936a178b2556fc801121a31082e3ba4ab9ef55 ;; \
        x86_64-unknown-linux-gnu) checksum=4363e4ed2a3f1eb7f4d38d2d59aed59ce43271c44c16b425e92c89a64761fbe7 ;; \
        *) echo "Unsupported build target: $host" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/DioxusLabs/dioxus/releases/download/v0.7.10/dx-$host.tar.gz" -o /tmp/dx.tar.gz; \
    echo "$checksum  /tmp/dx.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/dx.tar.gz -C /usr/local/bin dx; \
    rm /tmp/dx.tar.gz

WORKDIR /src

FROM toolchain AS quiz
COPY plugins/signup-quiz/ ./
RUN dx build --release --platform web --base-path ./ --cargo-args=--locked && sh package.sh target/dx/signup-quiz/release/web/public /package

FROM toolchain AS build
COPY . .
RUN host="$(rustc -vV | sed -n 's/^host: //p')" \
    && dx build --release --platform web \
        @client --wasm-split --cargo-args=--locked \
        @server --server --target "$host" --no-default-features --features server --cargo-args=--locked

RUN find target/dx/nyatilake/release/web/public -type f \
    \( -name '*.wasm' -o -name '*.js' -o -name '*.css' \) \
    -exec brotli --quality=5 --keep --force {} +

FROM ubuntu:26.04 AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl libpq5 libssl3t64 \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY LICENSE PLUGIN-EXCEPTION.md ./
COPY plugins/iscat/README.md ./plugins/iscat/README.md
COPY plugins/nyatidraw/LICENSE-MIT plugins/nyatidraw/LICENSE-APACHE plugins/nyatidraw/README.md plugins/nyatidraw/manifest.json ./plugins/nyatidraw/
COPY plugins/node-load/ ./plugins/node-load/
COPY plugins/registration-capacity/ ./plugins/registration-capacity/
COPY plugins/recaptcha/ ./plugins/recaptcha/
COPY plugins/hcaptcha/ ./plugins/hcaptcha/
COPY plugins/pixiv-card/ ./plugins/pixiv-card/
COPY plugins/weather/ ./plugins/weather/
COPY plugins/avatar-decorations/ ./plugins/avatar-decorations/
COPY plugins/signup-quiz/manifest.json ./plugins/signup-quiz/manifest.json
COPY --from=quiz /package/ ./plugins/signup-quiz/admin/
COPY --from=build /src/target/dx/nyatilake/release/web/server ./server
COPY --from=build /src/target/dx/nyatilake/release/web/public/ ./public/

ENV IP=0.0.0.0 PORT=8080
EXPOSE 8080
USER 10001:10001
ENTRYPOINT ["/app/server"]

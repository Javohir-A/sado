# Sado server: docker build -t sado .   (models are downloaded on first start into /models;
# to bake them into the image instead: docker build --build-arg PRELOAD=uz,ru,en -t sado .)

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY server/ ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/sado /usr/local/bin/sado

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /models --shell /usr/sbin/nologin sado \
 && mkdir -p /models && chown sado:sado /models
COPY --from=build /usr/local/bin/sado /usr/local/bin/sado
ENV SADO_MODELS=/models \
    SADO_ADDR=0.0.0.0:7272 \
    SADO_LANGS=uz,ru,en
ARG PRELOAD=
RUN if [ -n "$PRELOAD" ]; then sado pull $PRELOAD && chown -R sado:sado /models; fi
USER sado
VOLUME /models
EXPOSE 7272
HEALTHCHECK --interval=30s --timeout=5s --start-period=10m --retries=3 CMD ["sado", "health"]
ENTRYPOINT ["sado"]
CMD ["serve"]

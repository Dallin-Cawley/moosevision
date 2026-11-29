# moosevision, CPU build. ONNX Runtime is linked statically into the binary at build time.
FROM rust:1.99-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && cp target/release/moosevision /moosevision

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends libstdc++6 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /moosevision /usr/local/bin/moosevision
ENV MOOSEVISION_MODELS=/models
ENTRYPOINT ["moosevision"]
CMD ["sort"]

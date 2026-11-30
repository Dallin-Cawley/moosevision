# moosevision. ENGINE picks how the models run:
#   cpu       ONNX Runtime linked into the binary at build time; the CPU only (Debian)
#   openvino  Intel GPUs (Arc, and the integrated Xe graphics of Core Ultra/Lunar Lake) through OpenVINO,
#             falling back to the CPU. ONNX Runtime 1.24 + OpenVINO 2025.4 come from the
#             onnxruntime-openvino wheel; Intel's GPU driver (compute runtime) from Ubuntu 26.04.
#             The container needs the GPU: see docker-compose.intel-gpu.yml.
#   docker build -t moosevision .                          # cpu
#   docker build -t moosevision --build-arg ENGINE=openvino .
ARG ENGINE=cpu

FROM rust:1.99-trixie AS build
ARG ENGINE
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN case "$ENGINE" in \
      cpu) FEATURES="" ;; \
      openvino) FEATURES="--no-default-features --features openvino" ;; \
      *) echo "ENGINE must be cpu or openvino, not $ENGINE" >&2; exit 1 ;; \
    esac \
    && cargo build --release --locked $FEATURES && cp target/release/moosevision /moosevision

# ONNX Runtime with the OpenVINO engine, and OpenVINO with its GPU, NPU and CPU plugins: the
# libraries of the onnxruntime-openvino wheel (the Python module itself is left out). Pinned by hash.
FROM debian:trixie-slim AS ort-openvino
ARG ORT_OPENVINO_URL=https://files.pythonhosted.org/packages/50/cf/17ba72de2df0fcba349937d2788f154397bbc2d1a2d67772a97e26f6bc5f/onnxruntime_openvino-1.24.1-cp312-cp312-manylinux_2_28_x86_64.whl
ARG ORT_OPENVINO_SHA256=d617fac2f59a6ab5ea59a788c3e1592240a129642519aaeaa774761dfe35150e
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL -o /tmp/ort.whl "$ORT_OPENVINO_URL" \
    && echo "$ORT_OPENVINO_SHA256  /tmp/ort.whl" | sha256sum -c - \
    && mkdir -p /tmp/whl /ort && cd /tmp/whl && unzip -q /tmp/ort.whl 'onnxruntime/capi/lib*.so*' \
    && cp -a onnxruntime/capi/lib*.so* /ort/ \
    && ln -s libonnxruntime.so.1.24.1 /ort/libonnxruntime.so

FROM debian:trixie-slim AS runtime-cpu
RUN apt-get update && apt-get install -y --no-install-recommends libstdc++6 \
    && rm -rf /var/lib/apt/lists/*

FROM ubuntu:26.04 AS runtime-openvino
# Intel's GPU driver for compute: OpenCL (what OpenVINO's GPU plugin uses) and Level Zero.
# The NPU's user-space driver isn't packaged here, so MOOSEVISION_GPU=npu falls back to the CPU.
RUN apt-get update && apt-get install -y --no-install-recommends libstdc++6 ocl-icd-libopencl1 \
        intel-opencl-icd libze1 libze-intel-gpu1 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=ort-openvino /ort /opt/onnxruntime
ENV ORT_DYLIB_PATH=/opt/onnxruntime/libonnxruntime.so \
    LD_LIBRARY_PATH=/opt/onnxruntime \
    MOOSEVISION_PROVIDERS=openvino,cpu

FROM runtime-${ENGINE}
COPY --from=build /moosevision /usr/local/bin/moosevision
ENV MOOSEVISION_MODELS=/models
ENTRYPOINT ["moosevision"]
CMD ["serve"]

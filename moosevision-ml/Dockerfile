# Makes the ONNX models moosevision runs (MegaDetector + BioCLIP) from their original weights, into
# a mounted /models folder that the moosevision backend reads. CPU-only PyTorch: no GPU needed.
#   docker build -t moosevision-models .
#   docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/models:/models" -v moosevision-cache:/cache moosevision-models
# Which models and species: configs/default.yaml. From the moosevision repository:
# scripts/install-models.sh, or `docker compose --profile setup run --rm models`.
FROM python:3.12-slim

# OpenCV (via MegaDetector's yolov5) needs these at import time
RUN apt-get update && apt-get install -y --no-install-recommends libgl1 libglib2.0-0 \
    && rm -rf /var/lib/apt/lists/*

ENV PIP_NO_CACHE_DIR=1 PIP_DISABLE_PIP_VERSION_CHECK=1 PYTHONUNBUFFERED=1
# CPU wheels first, so the export extra doesn't pull the CUDA build (several GB)
RUN pip install torch torchvision --index-url https://download.pytorch.org/whl/cpu

WORKDIR /app
COPY pyproject.toml README.md ./
COPY src ./src
COPY configs ./configs
# editable, so the package finds configs/ next to it (config.ML_ROOT)
RUN pip install -e ".[cpu,export]" \
    # as install.sh --export: yolov5's protobuf pin conflicts with onnx, and is never imported
    && pip install --no-deps ultralytics-yolov5 \
    && pip install megadetector \
    # megadetector pins protobuf 3.20, which onnx can't import (needs >= 5); the export never
    # uses megadetector's protobuf, so a current one serves both
    && pip install "protobuf>=5" \
    && python -c "import onnx, open_clip, megadetector.detection.run_detector"

COPY docker/export-models.sh /usr/local/bin/export-models
# Downloaded weights (MegaDetector, BioCLIP from Hugging Face) are kept in /cache, a volume, so a
# second export doesn't download them again. World-writable: the container runs as your user.
RUN mkdir -p /cache /models && chmod 1777 /cache /models
ENV HOME=/cache HF_HOME=/cache/huggingface MOOSEVISION_MD_CACHE=/cache/megadetector
VOLUME ["/cache"]
ENTRYPOINT ["export-models"]

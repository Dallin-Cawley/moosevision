"""Open-vocabulary detection with OWLv2: boxes come back labeled with your text prompts.

Useful as a zero-shot baseline that is directly driven by the request's animal
list, and as a cross-check on MegaDetector. Slower and noisier in dense brush.
"""

from __future__ import annotations

from .base import Detection


class Owlv2Detector:
    def __init__(self, model_id: str, device: str, conf_threshold: float):
        from transformers import Owlv2ForObjectDetection, Owlv2Processor

        self.processor = Owlv2Processor.from_pretrained(model_id)
        self.model = Owlv2ForObjectDetection.from_pretrained(model_id).to(device).eval()
        self.device = device
        self.conf_threshold = conf_threshold

    def detect(self, image, prompts=None) -> list[Detection]:
        import torch

        if not prompts:
            raise ValueError("OWLv2 needs text prompts (the candidate animal list)")
        queries = [f"a photo of a {p}" for p in prompts]
        inputs = self.processor(text=[queries], images=image, return_tensors="pt").to(self.device)
        with torch.inference_mode():
            outputs = self.model(**inputs)
        # OWLv2 pads to a square before resizing, so boxes are relative to the padded square.
        side = max(image.size)
        # transformers 5 renamed post_process_object_detection on the processor.
        post = getattr(self.processor, "post_process_grounded_object_detection", None) \
            or self.processor.post_process_object_detection
        res = post(outputs=outputs, threshold=self.conf_threshold, target_sizes=torch.tensor([[side, side]]))[0]
        w, h = image.size
        out = []
        for (x0, y0, x1, y1), score, idx in zip(res["boxes"].tolist(), res["scores"].tolist(), res["labels"].tolist()):
            box = (max(x0, 0) / w, max(y0, 0) / h, min(x1, w) / w, min(y1, h) / h)
            out.append(Detection(label=prompts[idx], confidence=score, box=box))
        return out

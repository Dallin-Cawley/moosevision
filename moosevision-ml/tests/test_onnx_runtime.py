"""Pure-numpy ONNX pre/post-processing (no model files needed)."""

import numpy as np
import pytest



from moosevision.onnx.runtime import clip_preprocess, letterbox, nms, postprocess  # noqa: E402


def test_letterbox_matches_megadetector_classic_shape():
    img = np.zeros((846, 1600, 3), np.uint8)          # a mirrored frame after stripping the info bar
    out, r, (dw, dh) = letterbox(img, 1280, 64)
    assert out.shape == (704, 1280, 3) and r == pytest.approx(0.8) and dw == 0 and dh == 13.5


def test_nms_keeps_best_of_overlapping_boxes():
    boxes = np.array([[0, 0, 10, 10], [1, 1, 10, 10], [20, 20, 30, 30]], float)
    assert sorted(nms(boxes, np.array([0.9, 0.8, 0.7]), 0.45)) == [0, 2]


def test_postprocess_maps_back_to_normalized_original():
    # one animal box centred in a 1280x704 letterbox of a 1600x846 image (gain 0.8, pad_y 13.6)
    pred = np.array([[640, 352, 160, 80, 0.9, 0.95, 0.01, 0.01],
                     [640, 352, 160, 80, 0.1, 0.95, 0.01, 0.01]], np.float32)  # second: low objectness
    dets = postprocess(pred, 0.2, 0.45, 0.8, (0.0, 13.6), 1600, 846, {"0": "animal", "1": "person", "2": "vehicle"})
    assert len(dets) == 1 and dets[0].label == "animal" and dets[0].confidence == pytest.approx(0.855)
    x0, y0, x1, y1 = dets[0].box
    assert (x0, x1) == pytest.approx((700 / 1600, 900 / 1600))
    assert (y0, y1) == pytest.approx((round((312 - 13.6) / 0.8) / 846, round((392 - 13.6) / 0.8) / 846))


def test_clip_preprocess_shape_and_normalization():
    from PIL import Image

    x = clip_preprocess(Image.new("RGB", (300, 200), (255, 255, 255)), 224, [0.5] * 3, [0.5] * 3)
    assert x.shape == (3, 224, 224) and np.allclose(x, 1.0)


def test_choose_adapter_auto_index_and_name():
    from moosevision.onnx.gpus import Adapter, choose_adapter

    ads = [Adapter(0, "AMD Radeon(TM) Graphics", "AMD", 485, False),
           Adapter(1, "NVIDIA GeForce RTX 4070", "NVIDIA", 12282, False),
           Adapter(2, "Microsoft Basic Render Driver", "Microsoft", 0, True)]
    assert choose_adapter("auto", ads).index == 1          # most dedicated memory, never the software renderer
    assert choose_adapter(0, ads).index == 0 and choose_adapter("0", ads).index == 0
    assert choose_adapter("rtx", ads).index == 1 and choose_adapter("4070", ads).index == 1
    assert choose_adapter("Arc", ads) is None and choose_adapter("auto", ads[2:]) is None


def test_plan_providers_same_logic_on_every_platform():
    from moosevision.onnx.gpus import Adapter, plan_providers

    wanted = ["CUDAExecutionProvider", "MIGraphXExecutionProvider", "ROCMExecutionProvider",
              "DmlExecutionProvider", "CPUExecutionProvider"]
    ads = [Adapter(0, "AMD Radeon RX 7900 XT", "AMD", 20464, False), Adapter(1, "AMD Radeon(TM) Graphics", "AMD", 485, False)]
    # Windows + onnxruntime-directml: the graphics card
    p = plan_providers(wanted, ["DmlExecutionProvider", "CPUExecutionProvider"], "auto", ads)
    assert p.providers[0] == ("DmlExecutionProvider", {"device_id": 0}) and "RX 7900 XT" in p.description
    # Linux + onnxruntime-gpu (NVIDIA)
    p = plan_providers(wanted, ["CUDAExecutionProvider", "CPUExecutionProvider"], "auto", [])
    assert p.providers[0] == ("CUDAExecutionProvider", {"device_id": 0})
    assert plan_providers(wanted, ["CUDAExecutionProvider", "CPUExecutionProvider"], 1, []).providers[0][1] == {"device_id": 1}
    # plain onnxruntime anywhere, or DirectML with no usable GPU: CPU
    assert plan_providers(wanted, ["CPUExecutionProvider"], "auto", []).providers == ["CPUExecutionProvider"]
    assert plan_providers(wanted, ["DmlExecutionProvider", "CPUExecutionProvider"], "auto", []).providers == ["CPUExecutionProvider"]
    # an explicit GPU that doesn't exist is an error, not a silent CPU run
    with pytest.raises(ValueError):
        plan_providers(wanted, ["DmlExecutionProvider", "CPUExecutionProvider"], "RTX", ads)

"""Pick the inference engine and GPU, the same way on Linux and Windows.

``plan_providers`` walks ``onnx.providers`` in order and uses the first one that is
installed: CUDA (NVIDIA, Linux/Windows), MIGraphX/ROCm (AMD, Linux), DirectML (any GPU,
Windows), else the CPU. Which GPU it uses comes from ``onnx.gpu``.

For DirectML, adapters are found by name so nobody has to know adapter numbers.

Adapters are listed through DXGI, the same enumeration DirectML's ``device_id``
indexes. ``onnx.gpu`` in the config chooses one:

- ``auto`` (default): the hardware adapter with the most dedicated video memory, i.e. the
  add-in card rather than the integrated GPU; Windows' software renderer is never chosen.
- a number: that adapter index (as listed by ``moosevision gpu-check``).
- text: the first adapter whose name contains it, case-insensitive (e.g. ``"7900"``, ``"RTX"``).

Pure ctypes; on other platforms ``list_adapters()`` returns ``[]``.
"""

from __future__ import annotations

import ctypes
import sys
from dataclasses import dataclass

DXGI_ADAPTER_FLAG_SOFTWARE = 2
DXGI_ERROR_NOT_FOUND = 0x887A0002
VENDORS = {0x1002: "AMD", 0x10DE: "NVIDIA", 0x8086: "Intel", 0x1414: "Microsoft", 0x5143: "Qualcomm"}


@dataclass(frozen=True)
class Adapter:
    index: int            # DirectML device_id
    name: str
    vendor: str
    dedicated_mb: int     # dedicated video memory
    software: bool

    def __str__(self) -> str:
        mem = f"{self.dedicated_mb / 1024:.0f} GB" if self.dedicated_mb >= 1024 else f"{self.dedicated_mb} MB"
        return f"{self.name} ({mem} dedicated)"


class _GUID(ctypes.Structure):
    _fields_ = [("Data1", ctypes.c_uint32), ("Data2", ctypes.c_uint16), ("Data3", ctypes.c_uint16),
                ("Data4", ctypes.c_ubyte * 8)]


class _LUID(ctypes.Structure):
    _fields_ = [("LowPart", ctypes.c_uint32), ("HighPart", ctypes.c_int32)]


class _DXGI_ADAPTER_DESC1(ctypes.Structure):
    _fields_ = [("Description", ctypes.c_wchar * 128), ("VendorId", ctypes.c_uint), ("DeviceId", ctypes.c_uint),
                ("SubSysId", ctypes.c_uint), ("Revision", ctypes.c_uint), ("DedicatedVideoMemory", ctypes.c_size_t),
                ("DedicatedSystemMemory", ctypes.c_size_t), ("SharedSystemMemory", ctypes.c_size_t),
                ("AdapterLuid", _LUID), ("Flags", ctypes.c_uint)]


# IID_IDXGIFactory1 {770aae78-f26f-4dba-a829-253c83d1b387}
_IID_IDXGIFactory1 = _GUID(0x770AAE78, 0xF26F, 0x4DBA, (ctypes.c_ubyte * 8)(0xA8, 0x29, 0x25, 0x3C, 0x83, 0xD1, 0xB3, 0x87))
# vtable slots: IUnknown(3) + IDXGIObject(4) + IDXGIFactory(5) → EnumAdapters1 = 12;
# IUnknown(3) + IDXGIObject(4) + IDXGIAdapter(3) → GetDesc1 = 10; Release = 2
_ENUM_ADAPTERS1, _GET_DESC1, _RELEASE = 12, 10, 2


def _method(obj: ctypes.c_void_p, slot: int, *argtypes):
    vtable = ctypes.cast(obj, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p)))[0]
    return ctypes.WINFUNCTYPE(ctypes.c_long, ctypes.c_void_p, *argtypes)(vtable[slot])


def list_adapters() -> list[Adapter]:
    if sys.platform != "win32":
        return []
    factory = ctypes.c_void_p()
    if ctypes.windll.dxgi.CreateDXGIFactory1(ctypes.byref(_IID_IDXGIFactory1), ctypes.byref(factory)) != 0:
        return []
    out = []
    try:
        enum = _method(factory, _ENUM_ADAPTERS1, ctypes.c_uint, ctypes.POINTER(ctypes.c_void_p))
        i = 0
        while True:
            adapter = ctypes.c_void_p()
            hr = enum(factory, i, ctypes.byref(adapter)) & 0xFFFFFFFF
            if hr == DXGI_ERROR_NOT_FOUND or hr != 0:
                break
            desc = _DXGI_ADAPTER_DESC1()
            _method(adapter, _GET_DESC1, ctypes.POINTER(_DXGI_ADAPTER_DESC1))(adapter, ctypes.byref(desc))
            _method(adapter, _RELEASE)(adapter)
            out.append(Adapter(i, desc.Description.strip(), VENDORS.get(desc.VendorId, hex(desc.VendorId)),
                               desc.DedicatedVideoMemory // (1024 * 1024), bool(desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)))
            i += 1
    finally:
        _method(factory, _RELEASE)(factory)
    return out


def choose_adapter(setting: str | int, adapters: list[Adapter]) -> Adapter | None:
    """Apply the ``onnx.gpu`` setting; None when no usable adapter matches."""
    hardware = [a for a in adapters if not a.software]
    text = str(setting).strip().lower()
    if text.isdigit():  # an index if such an adapter exists, else part of a name ("7900")
        match = next((a for a in adapters if a.index == int(text)), None)
        if match:
            return match
    if text in ("", "auto"):
        return max(hardware, key=lambda a: (a.dedicated_mb, -a.index), default=None)
    return next((a for a in hardware if text in a.name.lower()), None)


GPU_PROVIDERS = {
    "CUDAExecutionProvider": "CUDA",
    "MIGraphXExecutionProvider": "MIGraphX",
    "ROCMExecutionProvider": "ROCm",
    "DmlExecutionProvider": "DirectML",
}


@dataclass(frozen=True)
class Plan:
    providers: list          # what to pass to onnxruntime.InferenceSession
    description: str         # e.g. "GPU: AMD Radeon RX 7900 XT (20 GB dedicated) via DirectML"


def plan_providers(wanted: list[str], available: list[str], gpu_setting, adapters: list[Adapter]) -> Plan:
    """First usable provider from ``wanted``; CPU is always the fallback."""
    explicit = str(gpu_setting).strip().lower() not in ("", "auto")
    for p in (p for p in wanted if p in available):
        if p == "CPUExecutionProvider":
            break
        if p == "DmlExecutionProvider":
            a = choose_adapter(gpu_setting, adapters)
            if a is None:
                if explicit:
                    names = ", ".join(f"{x.index}: {x.name}" for x in adapters) or "none found"
                    raise ValueError(f"onnx.gpu = {gpu_setting!r} matches no GPU (available: {names}). "
                                     "Run `moosevision doctor`, or set onnx.gpu: auto.")
                continue  # no usable GPU: fall through to the CPU
            return Plan([("DmlExecutionProvider", {"device_id": a.index}), "CPUExecutionProvider"],
                        f"GPU: {a} via DirectML (device {a.index})")
        if p in GPU_PROVIDERS:
            dev = int(str(gpu_setting).strip()) if str(gpu_setting).strip().isdigit() else 0
            return Plan([(p, {"device_id": dev}), "CPUExecutionProvider"], f"GPU: device {dev} via {GPU_PROVIDERS[p]}")
    return Plan(["CPUExecutionProvider"], "CPU (no GPU engine installed)")

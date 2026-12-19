"""On-device speech loads from the bundled brain (build-msi.ps1, check-msi.ps1).

Run by the bundled python.exe with -I -B. It imports the local-stt extra
(onnxruntime, onnx_asr, numpy, and sherpa-onnx for the wake word), runs a
one-node ONNX model (Identity) on the CPU, and checks that the Microsoft C++
runtime ONNX Runtime loaded is the copy next to python.exe: a build machine or
a developer's PC usually has one in System32, a user's PC may not. Prints one
line and exits 0, or names what is wrong and exits 1. No model download, no
network.
"""

import ctypes
import os
import sys
from ctypes import wintypes


def varint(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def field(number: int, value) -> bytes:
    """One protobuf field: an int is a varint, bytes or str are length-delimited."""
    if isinstance(value, int):
        return varint(number << 3) + varint(value)
    if isinstance(value, str):
        value = value.encode()
    return varint(number << 3 | 2) + varint(len(value)) + value


def identity_model() -> bytes:
    """ModelProto: y = Identity(x), x and y float[3], opset 13."""

    def tensor_info(name: str) -> bytes:
        dim = field(1, field(1, 3))  # TensorShapeProto.dim { dim_value: 3 }
        tensor = field(1, 1) + field(2, dim)  # elem_type FLOAT, shape
        return field(1, name) + field(2, field(1, tensor))  # name, type.tensor_type

    node = field(1, "x") + field(2, "y") + field(4, "Identity")
    graph = field(1, node) + field(2, "check") + field(11, tensor_info("x")) + field(12, tensor_info("y"))
    return field(1, 8) + field(8, field(2, 13)) + field(7, graph)


def loaded_from(name: str) -> str | None:
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.GetModuleHandleW.restype = wintypes.HMODULE
    kernel32.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
    kernel32.GetModuleFileNameW.argtypes = [wintypes.HMODULE, wintypes.LPWSTR, wintypes.DWORD]
    handle = kernel32.GetModuleHandleW(name)
    if not handle:
        return None
    buf = ctypes.create_unicode_buffer(32768)
    kernel32.GetModuleFileNameW(handle, buf, len(buf))
    return buf.value


def main() -> int:
    import numpy
    import onnx_asr  # noqa: F401  (the model families' pre- and post-processing)
    import onnxruntime

    session = onnxruntime.InferenceSession(identity_model(), providers=["CPUExecutionProvider"])
    x = numpy.array([1.0, 2.0, 3.0], dtype=numpy.float32)
    (y,) = session.run(None, {"x": x})
    if not numpy.array_equal(x, y):
        print(f"speech check: the Identity model returned {y!r}")
        return 1
    try:
        import sherpa_onnx  # the wake word detector (its own onnxruntime.dll)
    except ImportError as exc:
        print(f"speech check: sherpa-onnx (wake word) does not load: {exc}")
        return 1
    if not hasattr(sherpa_onnx, "KeywordSpotter"):
        print("speech check: sherpa-onnx has no KeywordSpotter")
        return 1

    home = os.path.normcase(os.path.dirname(sys.executable))
    for dll in ("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll"):
        path = loaded_from(dll)
        if path is None:
            print(f"speech check: {dll} is not loaded; ONNX Runtime changed what it links")
            return 1
        if os.path.normcase(os.path.dirname(path)) != home:
            print(f"speech check: {dll} was loaded from {path}, not from the bundled Python's folder")
            return 1
    print(
        f"on-device speech loads: onnxruntime {onnxruntime.__version__}, numpy {numpy.__version__}, "
        f"sherpa-onnx {getattr(sherpa_onnx, '__version__', '?')}, C++ runtime next to python.exe"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

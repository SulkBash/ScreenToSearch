"""Rebuild the Windows x64 CPU detector partitions from PP-OCRv6 Small.

Run with Python 3 and NumPy, passing the ONNX Runtime 1.29.0 optimized
detector and an empty output directory. To produce the optimized graph,
load the bundled detector with the CPU provider on AVX2 (8-lane NCHWc),
set ORT_ENABLE_ALL and set optimized_model_filepath in the session options.
These transforms depend on the graph ordering and serialized weights.
This tool runs offline during model updates only. Normal builds embed the
checked-in results and keep the original model for other CPUs.
"""

import argparse
import hashlib
from pathlib import Path

import numpy as np


def read_varint(data, start):
    value = 0
    for shift in range(0, 70, 7):
        byte = data[start]
        start += 1
        value |= (byte & 127) << shift
        if byte < 128:
            return value, start
    raise ValueError("Invalid protobuf integer")


def varint(value):
    result = bytearray()
    while value >= 128:
        result.append(128 | (value & 127))
        value >>= 7
    result.append(value)
    return bytes(result)


def item(tag, value):
    if isinstance(value, int):
        return varint(tag * 8) + varint(value)
    return varint(tag * 8 + 2) + varint(len(value)) + value


def fields(data):
    # Retain original encodings for all untouched protobuf fields.
    offset = 0
    while offset < len(data):
        start = offset
        key, offset = read_varint(data, offset)
        wire = key & 7
        if wire == 0:
            value, offset = read_varint(data, offset)
        else:
            if wire == 2:
                size, offset = read_varint(data, offset)
            else:
                size = {1: 8, 5: 4}[wire]
            value = data[offset:offset + size]
            offset += size
        yield key >> 3, value, data[start:offset]


def values(data, tag):
    return [value for key, value, _ in fields(data) if key == tag]


def get(data, tag):
    return next(value for key, value, _ in fields(data) if key == tag)


def input_info(name, channels, height=b"h", batch=1):
    dims = [batch, channels, height, b"w" if height == b"h" else b"width"]
    shape = b"".join(item(1, item(1 if isinstance(d, int) else 2, d)) for d in dims)
    return item(1, name) + item(2, item(1, item(1, 1) + item(2, shape)))


def node(op, inputs, output):
    return (b"".join(item(1, v) for v in inputs) + item(2, output)
            + item(3, b"det_" + output) + item(4, op))


def assemble(model, nodes, source=None, target=None):
    graph = get(model, 7)
    used = {x for n in nodes for x in values(n, 1)}
    body = b"".join(item(1, n) for n in nodes)
    body += b"".join(raw for k, v, raw in fields(graph)
                     if k not in (1, 11, 12, 13) and (k != 5 or get(v, 8) in used))
    body += item(11, source or get(graph, 11)) + item(12, target or get(graph, 12))
    return b"".join(item(7, body) if k == 7 else raw for k, _, raw in fields(model))


def partitions(model):
    nodes = values(get(model, 7), 1)
    yield "sig.onnx", assemble(model, [nodes[208]], input_info(get(nodes[208], 1), 1, batch=b"batch"))
    # Keep residual additions in blocked layout. Bypass five redundant
    # reorder pairs and return the lower resolution input to the native tail.
    for i in (20, 43, 66, 85, 108):
        nodes[i] = node(b"Add", [get(nodes[i-5], 2), get(nodes[i-1], 1)], get(nodes[i+1], 2))
        nodes[i-1] = nodes[i+1] = None
    blocks = [n for n in nodes[:203] if n]
    output = input_info(get(nodes[202], 2), 24, batch=b"batch")

    def alias(name, seq):
        # Dynamic reshape avoids a fixed input shape in the serialized plan.
        prefix = [node(b"Shape", [name], b"det_shape"),
                  node(b"Reshape", [name, b"det_shape"], b"alias_x")]
        def rename(n):
            return b"".join(item(1, b"alias_x") if k == 1 and v == name else raw
                            for k, v, raw in fields(n))
        return prefix + [rename(n) for n in seq]

    name = get(blocks[5], 2)
    seq = alias(name, blocks[6:])

    def edge(i):
        return input_info(get(seq[i-1], 2), 48, f"height{i}".encode())

    yield "early.onnx", assemble(model, seq[:12], input_info(name, 24), edge(12))
    yield "up.onnx", assemble(model, seq[12:16], edge(12), edge(16))

    # The workers supply both vertical halo rows, including outer zeros.
    def padding(attr):
        if get(attr, 1) != b"pads":
            return attr
        return (b"".join(raw for k, _, raw in fields(attr) if k != 8)
                + b"".join(item(8, i) for i in (0, 1, 0, 1)))

    down = b"".join(item(5, padding(v)) if k == 5 else raw for k, v, raw in fields(seq[16]))
    yield "down.onnx", assemble(model, [down] + seq[17:20], edge(16), edge(20))
    yield "late.onnx", assemble(model, alias(get(seq[19], 2), seq[20:]), edge(20), output)


def native_weights(model):
    graph = get(model, 7)
    nodes = values(graph, 1)
    tensors = {get(t, 8): t for t in values(graph, 5)}

    def array(i):
        tensor = tensors[values(nodes[i], 1)[1]]
        return np.frombuffer(get(tensor, 9), dtype="<f4").reshape(values(tensor, 1))

    for i in (0, 4, 8, 19):
        weight = array(i)
        out, channels, h, w = weight.shape
        block = 1 if i == 0 else 8
        weight = np.pad(weight, [(0, -out % 8), (0, -channels % block), (0, 0), (0, 0)])
        bias = np.pad(array(i+1).ravel(), (0, -out % 8))
        out, channels = weight.shape[:2]
        packed = weight.reshape(out // 8, 8, channels // block, block, h, w)
        yield f"w{i}.bin", packed.transpose(2, 4, 5, 3, 0, 1).tobytes() + bias.tobytes()
    yield "tail.bin", b"".join(array(i).tobytes() for i in (453, 455, 459, 461))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("optimized", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    source = Path(__file__).resolve().parents[1] / "models/v6/PP-OCRv6_det_small.onnx"
    original = source.read_bytes()
    optimized = args.optimized.read_bytes()
    if hashlib.sha256(original).hexdigest() != "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f":
        raise ValueError("Unexpected PP-OCRv6 detector")
    if hashlib.sha256(optimized).hexdigest() != "8f9de33bbf2a833d4f3549c9ecf572169b85b4c276078af5c11f30cb826bc9a7":
        raise ValueError("Recheck the optimized graph layout before exporting this model")
    args.output.mkdir(exist_ok=True, parents=True)
    for filename, blob in [*native_weights(original), *partitions(optimized)]:
        with (args.output / filename).open("xb") as stream:
            stream.write(blob)

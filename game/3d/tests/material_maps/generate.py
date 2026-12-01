"""Write two triangles sharing one five-picture glTF material, with mirrored U on the second."""
import json
import struct
import zlib
from pathlib import Path

out = Path(__file__).parent
binary = bytearray()
views, accessors = [], []


def attribute(rows, fmt, kind, bounds=None):
    start = len(binary)
    for row in rows:
        binary.extend(struct.pack("<" + fmt, *row))
    views.append(dict(buffer=0, byteOffset=start, byteLength=len(binary) - start))
    accessor = dict(bufferView=len(views) - 1, componentType=5123 if fmt == "H" else 5126,
                    count=len(rows), type=kind)
    if bounds:
        accessor.update(min=bounds[0], max=bounds[1])
    accessors.append(accessor)
    return len(accessors) - 1


xy = [(0, 0), (1, 0), (0, 1), (1, 1), (0, 1), (1, 0)]
position = attribute([(2*x-1, 2*y-1, 0) for x, y in xy], "3f", "VEC3", ([-1,-1,0], [1,1,0]))
normal = attribute([(0,0,1)] * 6, "3f", "VEC3")
uv = attribute([(x if i < 3 else 1-x, y) for i, (x,y) in enumerate(xy)], "2f", "VEC2")
indices = attribute([(i,) for i in range(6)], "H", "SCALAR")
names = ["base", "normal", "metal-rough", "emission", "occlusion"]
material = dict(
    doubleSided=True,
    pbrMetallicRoughness=dict(baseColorFactor=[0.7,0.6,0.5,1], metallicFactor=0.8, roughnessFactor=0.9,
                              baseColorTexture=dict(index=0), metallicRoughnessTexture=dict(index=2)),
    normalTexture=dict(index=1, scale=0.65), emissiveTexture=dict(index=3),
    emissiveFactor=[0.2,0.1,0.3], occlusionTexture=dict(index=4, strength=0.7))
doc = dict(asset=dict(version="2.0"), buffers=[dict(byteLength=len(binary))],
           bufferViews=views, accessors=accessors, materials=[material],
           images=[dict(uri=n + ".png") for n in names], textures=[dict(source=i) for i in range(5)],
           meshes=[dict(primitives=[dict(attributes=dict(POSITION=position, NORMAL=normal, TEXCOORD_0=uv),
                                         indices=indices, material=0)])],
           nodes=[dict(mesh=0)], scenes=[dict(nodes=[0])], scene=0)


def write_model(name):
    header = json.dumps(doc, separators=(",", ":")).encode()
    header += b" " * (-len(header) % 4)
    chunks = struct.pack("<I4s", len(header), b"JSON") + header + struct.pack("<I4s", len(binary), b"BIN\0") + binary
    glb = (struct.pack("<4sII", b"glTF", 2, 12 + len(chunks)) + chunks).hex()
    (out / name).write_text("".join(glb[i:i+64] + "\n" for i in range(0, len(glb), 64)))


write_model("plane.glb.hex")

# The first triangle rises along U and has a smooth shading normal oblique to that edge.
struct.pack_into("<f", binary, 12 + 8, 0.5)
accessors[position]["max"][2] = 0.5
for vertex in range(3):
    struct.pack_into("<3f", binary, views[normal]["byteOffset"] + vertex * 12, 0.6, 0.0, 0.8)
write_model("tilted.glb.hex")


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def write_picture(name, side, texel):
    rows = b"".join(b"\0" + b"".join(bytes((*texel(x, y), 255)) for x in range(side))
                    for y in range(side))
    header = struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows))
    (out / (name + ".png")).write_bytes(png + chunk(b"IEND", b""))


def normal_texel(x, y):
    # Pixel (4, 12) covers columns 64..79 and rows 48..63. Half tilt the
    # other way, including both central columns a level-zero sample blends.
    if 68 <= x < 76 and 48 <= y < 64:
        return (61, 183, 223)
    return (195, 183, 223)


write_picture("normal", 256, normal_texel)
for name, cells in {
    "base": [(180, 140, 100)] * 4,
    "metal-rough": [(17, 90, 35), (17, 180, 220), (17, 130, 180), (17, 220, 65)],
    "emission": [(40, 100, 180), (20, 20, 20), (160, 60, 40), (50, 160, 80)],
    "occlusion": [(v, 230, 50) for v in (16, 90, 170, 240)],
}.items():
    write_picture(name, 16, lambda x, y: cells[(y // 8) * 2 + x // 8])

"""Mutate one recorded flight at a time, independently of the solver."""
import struct
import subprocess
from pathlib import Path


def pose(x, y=0):
    return (x, y, 0., 1., 0., 0., 0.)


def root(i, p):
    return "S " + str(i) + " " + " ".join(map(str, p)) + "\nG 0 .1 0 0 0 0 0 1 0 0 0\n"


def flight(tracks, held=(), start=0., end=1.):
    data = bytearray(struct.pack("<IIffI", 1, 1, start, end, 256))
    for body, samples in enumerate(tracks):
        data.extend(struct.pack("<II", body in held, len(samples)))
        for k, p in samples:
            data.extend(struct.pack("<I7f", k, *p))
    return data


def publish(poses):
    return struct.pack("<I", 2) + b"".join(struct.pack("<7f", *p) for p in poses)


def check(judge, directory):
    stem = Path(directory) / "control"

    def read(geo, data):
        stem.with_suffix(".geo").write_text(geo)
        stem.with_suffix(".bin").write_bytes(data)
        _, _, excess, _, _, _, holds, _, _ = subprocess.check_output([judge, stem], text=True).split()
        return float(excess), int(holds)

    a, b = pose(-1), pose(0)
    geo = root(0, a) + root(1, b)
    through = flight([[(0, a), (128, b), (256, pose(1))], [(0, b)]])
    assert read(geo, through + publish([pose(1), b]))[0] > .05, "interior flight crossing"
    retry = struct.pack("<I", 3)
    assert read(geo, through + retry + publish([a, b])) == (0, 0), "discarded solve"
    # A prescribed pair the step accepted uncertified answers to no depth.
    uncertified = struct.pack("<III", 7, 0, 1)
    assert read(geo, uncertified + through + publish([pose(1), b]))[0] == 0, "uncertified pair"
    other = struct.pack("<III", 7, 0, 2)
    assert read(geo, other + through + publish([pose(1), b]))[0] > .05, "another pair uncertified"
    # A body attached to one of an uncertified pair follows its path.
    owner, rider = pose(-1, 5), pose(-1)
    riding = root(0, owner) + root(1, b) + root(2, rider)
    crossing = flight([[(0, owner)], [(0, b)], [(0, rider), (128, b), (256, pose(1))]])
    carried = struct.pack("<IIIf", 6, 2, 0, .5) + crossing + publish([owner, b, pose(1)])
    assert read(riding, carried)[0] > .05, "rider of a certified owner"
    assert read(riding, struct.pack("<III", 7, 0, 1) + carried)[0] == 0, "rider of an uncertified owner"

    c = pose(.2)
    all_roots = geo + root(2, c)
    still = [[(0, a)], [(0, b)], [(0, c)]]
    assert read(all_roots, flight(still, [0]) + publish([a, b, c])) == (0, 1), "clear held root"
    assert read(all_roots, flight(still, [1]) + publish([a, b, c])) == (0, 0), "held at contact"

    # A projected root may move freely before and after a blocked interval.
    # The pose need not change when the contact releases.
    sampled = bytearray(struct.pack("<IIffI", 4, 1, 0., 1., 256))
    for states in [[(0, 0, a), (127, 1, a), (128, 0, a)], [(0, 0, b)]]:
        sampled.extend(struct.pack("<I", len(states)))
        for k, held, p in states:
            sampled.extend(struct.pack("<II7f", k, held, *p))
    assert read(geo, sampled + publish([a, b])) == (0, 1), "single clear held sample"

    terrain = "T -1 0 -1 -1 0 1 1 0 0\n"
    front, flush, back = pose(0, .11), pose(0, .098), pose(0, -.2)
    geo = root(0, front) + terrain
    entered = flight([[(0, front), (256, flush)]]) + publish([flush])
    assert read(geo, entered + flight([[(0, flush), (256, back)]]) + publish([back]))[0] > .2
    outside = pose(3, .098)
    left = flight([[(0, flush), (256, outside)]]) + publish([outside])
    rear = flight([[(0, outside), (128, pose(3, -.2)), (256, back)]]) + publish([back])
    assert read(geo, entered + left + rear) == (0, 0), "finite footprint released on exit"
    # The ground belongs to the root without parts. Its pair with a solid
    # that the step accepted uncertified answers to no depth.
    still = pose(5)
    owned = root(0, front) + "S 1 " + " ".join(map(str, still)) + "\n" + terrain
    entered = flight([[(0, front), (256, flush)], [(0, still)]]) + publish([flush, still])
    sank = flight([[(0, flush), (256, back)], [(0, still)]]) + publish([back, still])
    assert read(owned, entered + sank)[0] > .2, "ground pair"
    loose = struct.pack("<III", 7, 0, 1)
    assert read(owned, entered + loose + sank)[0] == 0, "uncertified ground pair"
    assert read(owned, loose + entered + sank)[0] > .2, "uncertified in another tick"

    # A refusal of a resting slide is an error. A wafer crossing between
    # adjacent flight samples must be found by refining the peak depth.
    def refused(start, target, half):
        base = pose(0)
        def plate(i, p):
            return root(i, p).split("G ")[0] + f"G 2 1 {half} 1 0 0 0 1 0 0 0\n"
        stem.with_suffix(".geo").write_text(plate(0, base) + plate(1, start))
        stem.with_suffix(".bin").write_bytes(b"")
        poses = [" ".join(map(str, p)) for p in (base, target)]
        stem.with_suffix(".path").write_text(f"0 1\n0 {poses[0]}\n1 {poses[1]}\n")
        return subprocess.check_output([judge, stem], text=True).split()[-1] == "refused"

    assert refused(pose(0, .001), pose(.3, .001), .001), "thin resting slide"
    assert not refused(pose(0, -.5004), pose(0, .4996), 2**-20), "crossing between samples"
    stem.with_suffix(".path").unlink()

    # A clear hold has a lattice witness only if the very next free
    # placement intersects material eroded by the contact allowance.
    a, b = pose(0), pose(.22)
    stem.with_suffix(".geo").write_text(root(0, a) + root(1, b))
    adjacent = struct.pack("<IIIIII", 5, 1, 0, 1, 0x3f000000, 0x3f000001)
    for next_pose, expected in [(pose(.17), True), (b, False)]:
        candidate = adjacent + struct.pack("<28f", *a, *b, *a, *next_pose)
        stem.with_suffix(".bin").write_bytes(candidate + flight([[(0, a)], [(0, b)]], [0], .5, 1.) + publish([a,b]))
        words = subprocess.check_output([judge, stem], text=True).split()
        assert ("@grid" in words[8]) == expected, "adjacent clock material"
    tracks = [[(0, a)], [(0, b)]]
    valid = adjacent + struct.pack("<28f", *a, *b, *a, *pose(.17))
    stale = valid + flight(tracks, (), .5, .75) + flight(tracks, [0], .75, 1.)
    stem.with_suffix(".bin").write_bytes(stale + publish([a, b]))
    words = subprocess.check_output([judge, stem], text=True).split()
    assert int(words[6]) == 1 and "@grid" not in words[8], "released grid witness"
    shift = pose(.25)
    move_peer = pose(.47)
    for owner, anchor, displaced, expected in [
        (1, .5, shift, True), (1, .5, pose(.25, .02), False),
        (1, .25, shift, False), (0, .5, shift, False),
    ]:
        rider = struct.pack("<IIIf", 6, 0, owner, anchor)
        carried = flight([[(0, a), (128, displaced)], [(0, b), (128, move_peer)]], [0], .5, 1.)
        stem.with_suffix(".bin").write_bytes(valid + rider + carried + publish([displaced, move_peer]))
        words = subprocess.check_output([judge, stem], text=True).split()
        assert ("@grid" in words[8]) == expected, "transported adjacent clock material"
    departed = flight([[(0, a)], [(0, b), (128, pose(.8))]], [0], .5, 1.)
    stem.with_suffix(".bin").write_bytes(valid + departed + publish([a, pose(.8)]))
    words = subprocess.check_output([judge, stem], text=True).split()
    assert int(words[6]) == 1 and "@grid" not in words[8], "separating grid blocker"
    c, carried_c = pose(2), pose(2.25)
    stem.with_suffix(".geo").write_text(root(0, a) + root(1, b) + root(2, c))
    group = flight([[(0, a), (128, shift)], [(0, b), (128, move_peer)],
                    [(0, c), (128, carried_c)]], [0], .5, 1.)
    for source, expected in [(2, True), (1, False)]:
        links = struct.pack("<IIIf", 6, 0, 2, .5) + struct.pack("<IIIf", 6, 1, source, 0.)
        stem.with_suffix(".bin").write_bytes(valid + links + group + publish([shift, move_peer, carried_c]))
        words = subprocess.check_output([judge, stem], text=True).split()
        assert ("@grid" in words[8]) == expected, "common moving support"
    # Each authored solid travels through the same upward cell. A missing
    # cap, cloud face or field must be visible even between clear endpoints.
    import math
    for kind, dimensions in [(0, ".25 0 0"), (3, ".375 .25 .375"), (4, ".375 .25 .375")]:
        above, below = pose(0, .5), pose(0, -.5)
        shape = f"S 0 {' '.join(map(str, above))}\nG {kind} {dimensions} 0 0 0 1 0 0 0\n"
        if kind == 4:
            for i in range(24):
                a = math.tau * i / 24
                shape += f"R {.375 * math.cos(a)} {.375 * math.sin(a)}\n"
        fall = flight([[(0, above), (128, below), (256, above)]]) + publish([above])
        assert read(shape + terrain, fall)[0] > .24, f"missing support for solid {kind}"

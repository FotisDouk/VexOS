"""Makes the sample models of the model viewer (run: python make.py [OUTPUT_DIR]).

Every model is generated here from simple maths; nothing is copied from elsewhere.

* cube.obj    8 vertices, 6 quads (12 triangles), no normals: drawn flat.
* sphere.obj  164 vertices, 324 triangles, `v//vn` corners with smooth normals.
* torus.obj   200 vertices, 400 triangles, `v/vt/vn` corners (texture coordinates are ignored).
* ship.obj    a low-poly space ship with vertex colours, faces written with negative (relative)
              indices, and 4-, 5- and 6-cornered polygons.

All are closed surfaces with their faces counter-clockwise seen from outside (the `.obj`
convention); the host tests in gfx/src/tests/obj.rs check that. Coordinates are y up.
"""
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def num(x):
    """A short decimal: 4 places, no trailing zeros, no -0."""
    s = "%.4f" % x
    s = s.rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def write(out_dir, name, lines):
    with open(os.path.join(out_dir, name), "w", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def newell(pts):
    """The (unnormalised) normal of a polygon, counter-clockwise = toward the viewer."""
    n = [0.0, 0.0, 0.0]
    for i, p in enumerate(pts):
        q = pts[(i + 1) % len(pts)]
        n[0] += (p[1] - q[1]) * (p[2] + q[2])
        n[1] += (p[2] - q[2]) * (p[0] + q[0])
        n[2] += (p[0] - q[0]) * (p[1] + q[1])
    return n


def outward(face, verts, centre):
    """The face's corners, reversed if needed so it faces away from `centre` (convex parts)."""
    pts = [verts[i] for i in face]
    n = newell(pts)
    c = [sum(p[k] for p in pts) / len(pts) for k in range(3)]
    d = sum(n[k] * (c[k] - centre[k]) for k in range(3))
    return face if d > 0 else list(reversed(face))


def cube():
    v = [(x, y, z) for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    faces = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]]
    out = ["# cube.obj: a cube 2 units wide, no normals (drawn flat)", "o cube"]
    out += ["v %s %s %s" % tuple(num(c) for c in p) for p in v]
    for f in faces:
        f = outward(f, v, (0, 0, 0))
        out.append("f " + " ".join(str(i + 1) for i in f))
    return out


def sphere(stacks=10, slices=18):
    v = [(0.0, 1.0, 0.0)]
    for i in range(1, stacks):
        t = math.pi * i / stacks
        for j in range(slices):
            p = 2 * math.pi * j / slices
            v.append((math.sin(t) * math.cos(p), math.cos(t), math.sin(t) * math.sin(p)))
    v.append((0.0, -1.0, 0.0))
    top, bottom = 0, len(v) - 1

    def ring(i, j):
        return 1 + (i - 1) * slices + j % slices

    faces = []
    for j in range(slices):
        faces.append([top, ring(1, j), ring(1, j + 1)])
        faces.append([bottom, ring(stacks - 1, j + 1), ring(stacks - 1, j)])
    for i in range(1, stacks - 1):
        for j in range(slices):
            faces.append([ring(i, j), ring(i + 1, j), ring(i + 1, j + 1), ring(i, j + 1)])
    out = ["# sphere.obj: a unit sphere, %d by %d, smooth normals" % (stacks, slices), "o sphere"]
    out += ["v %s %s %s" % tuple(num(c) for c in p) for p in v]
    out += ["vn %s %s %s" % tuple(num(c) for c in p) for p in v]
    out.append("s 1")
    for f in faces:
        f = outward(f, v, (0, 0, 0))
        out.append("f " + " ".join("%d//%d" % (i + 1, i + 1) for i in f))
    return out


def torus(rings=20, sides=10, major=1.0, minor=0.35):
    v, n = [], []
    for i in range(rings):
        a = 2 * math.pi * i / rings
        for j in range(sides):
            b = 2 * math.pi * j / sides
            r = major + minor * math.cos(b)
            v.append((r * math.cos(a), minor * math.sin(b), r * math.sin(a)))
            n.append((math.cos(b) * math.cos(a), math.sin(b), math.cos(b) * math.sin(a)))
    vt = [(i / rings, j / sides) for i in range(rings + 1) for j in range(sides + 1)]

    def vi(i, j):
        return (i % rings) * sides + j % sides

    def ti(i, j):
        return i * (sides + 1) + j

    out = ["# torus.obj: a torus, %d rings of %d sides, smooth normals" % (rings, sides), "o torus"]
    out += ["v %s %s %s" % tuple(num(c) for c in p) for p in v]
    out += ["vt %s %s" % tuple(num(c) for c in p) for p in vt]
    out += ["vn %s %s %s" % tuple(num(c) for c in p) for p in n]
    out.append("s 1")
    for i in range(rings):
        for j in range(sides):
            corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)]
            f = [vi(*c) for c in corners]
            # outward = away from the centre of the tube at this ring
            a = 2 * math.pi * (i + 0.5) / rings
            centre = (major * math.cos(a), 0.0, major * math.sin(a))
            if outward(f, v, centre) != f:
                corners.reverse()
            out.append("f " + " ".join("%d/%d/%d" % (vi(*c) + 1, ti(*c) + 1, vi(*c) + 1) for c in corners))
    return out


def ship():
    """A ship pointing to -z: body, cockpit canopy, two wings, a fin and two engines."""
    parts = []  # (name, rgb, vertices, faces) with faces as 0-based indices into the part

    def prism(base, dy, rgb, name):
        """A flat solid: polygon `base` (x, z pairs at y = 0) with thickness 2 * dy."""
        v = [(x, -dy, z) for x, z in base] + [(x, dy, z) for x, z in base]
        k = len(base)
        faces = [list(range(k)), list(range(k, 2 * k))]
        faces += [[i, (i + 1) % k, k + (i + 1) % k, k + i] for i in range(k)]
        parts.append((name, rgb, v, faces))

    # body: a nose, two flattened hexagons and a smaller tail hexagon (6-cornered cap)
    def hexagon(z, r, flat=0.55, y0=0.0):
        return [(r * math.cos(math.pi * k / 3), y0 + flat * r * math.sin(math.pi * k / 3), z) for k in range(6)]

    body = [(0.0, 0.0, -3.0)] + hexagon(-1.4, 0.6) + hexagon(1.4, 0.6) + hexagon(2.0, 0.42)
    bf = [[0, 1 + k, 1 + (k + 1) % 6] for k in range(6)]
    for ring in (1, 7):
        bf += [[ring + k, ring + 6 + k, ring + 6 + (k + 1) % 6, ring + (k + 1) % 6] for k in range(6)]
    bf.append([13 + k for k in range(6)])
    parts.append(("body", (0.55, 0.62, 0.72), body, bf))

    # cockpit: a pentagonal pyramid canopy (5-cornered base)
    canopy = [(0.28 * math.cos(2 * math.pi * k / 5 + math.pi / 2) , 0.2,
               -1.0 + 0.45 * math.sin(2 * math.pi * k / 5 + math.pi / 2)) for k in range(5)]
    canopy.append((0.0, 0.52, -0.85))
    cf = [list(range(5))] + [[k, (k + 1) % 5, 5] for k in range(5)]
    parts.append(("cockpit", (0.35, 0.85, 0.95), canopy, cf))

    # wings: swept triangles
    for side in (1, -1):
        prism([(side * 0.45, -0.6), (side * 0.45, 1.5), (side * 2.9, 1.7)], 0.06, (0.85, 0.2, 0.18),
              "wing")
    # tail fin: a vertical quad, as a prism in the yz plane
    fin = [(0.0, 0.25, 0.6), (0.0, 0.25, 1.9), (0.0, 1.15, 2.05), (0.0, 1.05, 1.5)]
    fv = [(-0.05, y, z) for _, y, z in fin] + [(0.05, y, z) for _, y, z in fin]
    ff = [[0, 1, 2, 3], [4, 5, 6, 7]] + [[i, (i + 1) % 4, 4 + (i + 1) % 4, 4 + i] for i in range(4)]
    parts.append(("fin", (0.85, 0.2, 0.18), fv, ff))

    # engines: boxes behind the body
    for side in (1, -1):
        x0, x1 = side * 0.18 - 0.14, side * 0.18 + 0.14
        v = [(x, y, z) for x in (x0, x1) for y in (-0.14, 0.14) for z in (1.9, 2.35)]
        faces = [[0, 1, 3, 2], [4, 6, 7, 5], [0, 4, 5, 1], [2, 3, 7, 6], [0, 2, 6, 4], [1, 5, 7, 3]]
        parts.append(("engine", (1.0, 0.62, 0.12), v, faces))

    out = ["# ship.obj: a low-poly space ship with vertex colours (v x y z r g b)",
           "# faces use negative indices: -1 is the last vertex written", "mtllib none.mtl"]
    for name, rgb, v, faces in parts:
        centre = [sum(p[k] for p in v) / len(v) for k in range(3)]
        out.append("g " + name)
        out.append("usemtl " + name)
        out += ["v %s %s %s %s %s %s" % tuple(num(c) for c in p + rgb) for p in v]
        for f in faces:
            f = outward(f, v, centre)
            out.append("f " + " ".join(str(i - len(v)) for i in f))
    return out


def main():
    out_dir = sys.argv[1] if len(sys.argv) > 1 else HERE
    write(out_dir, "cube.obj", cube())
    write(out_dir, "sphere.obj", sphere())
    write(out_dir, "torus.obj", torus())
    write(out_dir, "ship.obj", ship())


if __name__ == "__main__":
    main()

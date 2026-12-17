"""Turn a companion's art folder into the asset the app loads.

    python svg2companion.py ../art/paper-plane ../paper-plane.json
    python svg2companion.py --mark ../art/mark ../mark.json

An art folder holds `companion.json` (name, size, motion: see ../README.md)
and one SVG per state in `full/` (drawn at 64 px and larger: the picker,
contact sheets) and `small/` (the optical cursor-size drawing the overlay uses
below `small_below` pixels). Each SVG is a 352 x 256 canvas whose top-level
`<g id="...">` groups are the layers: `keyline` (drawn only where the app
asks for a light rim, on dark surroundings), `body`, `eyes`, `mouth`,
`prop-1`, `prop-2`, ... Inside a layer anything plain goes: path, rect,
circle, ellipse, line, polyline, polygon, nested groups, translate / rotate /
uniform scale / matrix transforms, fill / stroke / stroke-width / linecap /
linejoin / opacity, and clip paths made of one ellipse, circle or rect. No
text, images, gradients, filters, masks or CSS: flat paper only.

The output is plain JSON: every shape becomes one absolute path (M L C Q A Z)
in canvas units with its fill and stroke, so the Direct2D overlay, the
settings page and the icon rasteriser draw the same thing. Only the standard
library; the output is deterministic (sorted keys, two decimals).
"""
import json
import math
import os
import re
import sys
import xml.etree.ElementTree as ET

NS = "{http://www.w3.org/2000/svg}"
STATES = ["idle", "listening", "thinking", "acting", "asking", "done", "error", "stopped"]
OPTIONAL_STATES = ["idle_wake"]
LAYER_RE = re.compile(r"^(keyline|body|eyes|mouth|prop-[1-9])$")
CHANNELS = {"x", "y", "fwd", "rot", "scale", "sx", "sy", "opacity"}
FORMAT = 1


class ArtError(Exception):
    pass


# ---------------------------------------------------------------- matrices

def mul(a, b):
    """a then b; (a, b, c, d, e, f) like SVG matrix()."""
    return (a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3],
            a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4], a[4] * b[1] + a[5] * b[3] + b[5])


IDENT = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)


def apply(m, x, y):
    return (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])


def parse_transform(s):
    m = IDENT
    for name, args in re.findall(r"(\w+)\s*\(([^)]*)\)", s or ""):
        v = [float(x) for x in re.split(r"[\s,]+", args.strip()) if x]
        if name == "translate":
            t = (1, 0, 0, 1, v[0], v[1] if len(v) > 1 else 0.0)
        elif name == "scale":
            t = (v[0], 0, 0, v[1] if len(v) > 1 else v[0], 0, 0)
        elif name == "rotate":
            a = math.radians(v[0])
            c, s_ = math.cos(a), math.sin(a)
            t = (c, s_, -s_, c, 0, 0)
            if len(v) == 3:
                t = mul(mul((1, 0, 0, 1, -v[1], -v[2]), t), (1, 0, 0, 1, v[1], v[2]))
        elif name == "matrix":
            t = tuple(v)
        else:
            raise ArtError(f"transform {name}() is not supported")
        # SVG lists transforms outermost first: the last one applies first.
        m = mul(t, m)
    return m


def similarity(m):
    """(scale, rotation degrees, mirrored) of m, or None if it shears or
    scales unevenly."""
    sx = math.hypot(m[0], m[1])
    sy = math.hypot(m[2], m[3])
    det = m[0] * m[3] - m[1] * m[2]
    if sx == 0 or abs(sx - sy) > 1e-6 * max(sx, sy) or abs(m[0] * m[2] + m[1] * m[3]) > 1e-6 * sx * sy:
        return None
    return sx, math.degrees(math.atan2(m[1], m[0])), det < 0


# ---------------------------------------------------------------- path data

def tokens(d):
    for t in re.findall(r"[MmLlHhVvCcSsQqTtAaZz]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", d):
        yield t


def parse_path(d):
    """Absolute segments: ('M', x, y) ('L', x, y) ('C', x1, y1, x2, y2, x, y)
    ('Q', x1, y1, x, y) ('A', rx, ry, rot, large, sweep, x, y) ('Z',)."""
    toks = list(tokens(d))
    out = []
    i = 0
    cmd = None
    cx = cy = sx = sy = 0.0
    last_c = last_q = None

    def num():
        nonlocal i
        v = float(toks[i])
        i += 1
        return v

    while i < len(toks):
        if re.match(r"[A-Za-z]", toks[i]):
            cmd = toks[i]
            i += 1
            if cmd in "Zz":
                out.append(("Z",))
                cx, cy = sx, sy
                last_c = last_q = None
                continue
        elif cmd is None:
            raise ArtError("path data must start with a command")
        rel = cmd.islower()
        c = cmd.upper()
        ox, oy = (cx, cy) if rel else (0.0, 0.0)
        if c == "M":
            cx, cy = num() + ox, num() + oy
            sx, sy = cx, cy
            out.append(("M", cx, cy))
            cmd = "l" if rel else "L"
            last_c = last_q = None
        elif c == "L":
            cx, cy = num() + ox, num() + oy
            out.append(("L", cx, cy))
            last_c = last_q = None
        elif c == "H":
            cx = num() + (ox if rel else 0.0)
            out.append(("L", cx, cy))
            last_c = last_q = None
        elif c == "V":
            cy = num() + (oy if rel else 0.0)
            out.append(("L", cx, cy))
            last_c = last_q = None
        elif c == "C":
            x1, y1, x2, y2, x, y = num() + ox, num() + oy, num() + ox, num() + oy, num() + ox, num() + oy
            out.append(("C", x1, y1, x2, y2, x, y))
            last_c, last_q = (x2, y2), None
            cx, cy = x, y
        elif c == "S":
            x1, y1 = (2 * cx - last_c[0], 2 * cy - last_c[1]) if last_c else (cx, cy)
            x2, y2, x, y = num() + ox, num() + oy, num() + ox, num() + oy
            out.append(("C", x1, y1, x2, y2, x, y))
            last_c, last_q = (x2, y2), None
            cx, cy = x, y
        elif c == "Q":
            x1, y1, x, y = num() + ox, num() + oy, num() + ox, num() + oy
            out.append(("Q", x1, y1, x, y))
            last_q, last_c = (x1, y1), None
            cx, cy = x, y
        elif c == "T":
            x1, y1 = (2 * cx - last_q[0], 2 * cy - last_q[1]) if last_q else (cx, cy)
            x, y = num() + ox, num() + oy
            out.append(("Q", x1, y1, x, y))
            last_q, last_c = (x1, y1), None
            cx, cy = x, y
        elif c == "A":
            rx, ry, rot, large, sweep = abs(num()), abs(num()), num(), num(), num()
            x, y = num() + ox, num() + oy
            out.append(("A", rx, ry, rot, int(large != 0), int(sweep != 0), x, y))
            cx, cy = x, y
            last_c = last_q = None
        else:
            raise ArtError(f"path command {cmd} is not supported")
    return out


def transform_segs(segs, m):
    sim = similarity(m)
    out = []
    for s in segs:
        if s[0] in "ML":
            out.append((s[0],) + apply(m, s[1], s[2]))
        elif s[0] == "C":
            out.append(("C",) + apply(m, s[1], s[2]) + apply(m, s[3], s[4]) + apply(m, s[5], s[6]))
        elif s[0] == "Q":
            out.append(("Q",) + apply(m, s[1], s[2]) + apply(m, s[3], s[4]))
        elif s[0] == "A":
            if sim is None:
                raise ArtError("an arc under a shearing or uneven scale: draw it with curves instead")
            k, rot, mirrored = sim
            sweep = 1 - s[5] if mirrored else s[5]
            out.append(("A", s[1] * k, s[2] * k, (s[3] + rot) % 360.0, s[4], sweep) + apply(m, s[6], s[7]))
        else:
            out.append(s)
    return out


def fmt(v):
    r = round(v, 2)
    if r == 0:
        r = 0.0
    t = f"{r:.2f}".rstrip("0").rstrip(".")
    return t if t not in ("-0", "") else "0"


def path_d(segs):
    parts = []
    for s in segs:
        if s[0] == "A":
            parts.append("A" + " ".join([fmt(s[1]), fmt(s[2]), fmt(s[3]), str(s[4]), str(s[5]), fmt(s[6]), fmt(s[7])]))
        elif s[0] == "Z":
            parts.append("Z")
        else:
            parts.append(s[0] + " ".join(fmt(v) for v in s[1:]))
    return "".join(parts)


# ---------------------------------------------------------------- flattening (clips, bounds)

def arc_center(x1, y1, rx, ry, phi, fa, fs, x2, y2):
    """SVG arc endpoint -> centre parameterisation (F.6.5)."""
    if rx == 0 or ry == 0:
        return None
    c, s = math.cos(math.radians(phi)), math.sin(math.radians(phi))
    dx, dy = (x1 - x2) / 2, (y1 - y2) / 2
    x1p, y1p = c * dx + s * dy, -s * dx + c * dy
    lam = x1p ** 2 / rx ** 2 + y1p ** 2 / ry ** 2
    if lam > 1:
        rx, ry = rx * math.sqrt(lam), ry * math.sqrt(lam)
    num = rx ** 2 * ry ** 2 - rx ** 2 * y1p ** 2 - ry ** 2 * x1p ** 2
    den = rx ** 2 * y1p ** 2 + ry ** 2 * x1p ** 2
    k = math.sqrt(max(0.0, num / den)) if den else 0.0
    if fa == fs:
        k = -k
    cxp, cyp = k * rx * y1p / ry, -k * ry * x1p / rx
    cx = c * cxp - s * cyp + (x1 + x2) / 2
    cy = s * cxp + c * cyp + (y1 + y2) / 2

    def ang(ux, uy, vx, vy):
        a = math.atan2(ux * vy - uy * vx, ux * vx + uy * vy)
        return a

    t1 = ang(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry)
    dt = ang((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry)
    if not fs and dt > 0:
        dt -= 2 * math.pi
    elif fs and dt < 0:
        dt += 2 * math.pi
    return cx, cy, rx, ry, c, s, t1, dt


def flatten(segs, step=24):
    """Polylines (one per subpath) approximating the segments."""
    polys = []
    cur = []
    px = py = 0.0
    for sg in segs:
        if sg[0] == "M":
            if len(cur) > 1:
                polys.append(cur)
            cur = [(sg[1], sg[2])]
            px, py = sg[1], sg[2]
        elif sg[0] == "L":
            cur.append((sg[1], sg[2]))
            px, py = sg[1], sg[2]
        elif sg[0] == "C":
            for i in range(1, step + 1):
                t = i / step
                u = 1 - t
                cur.append((u ** 3 * px + 3 * u * u * t * sg[1] + 3 * u * t * t * sg[3] + t ** 3 * sg[5],
                            u ** 3 * py + 3 * u * u * t * sg[2] + 3 * u * t * t * sg[4] + t ** 3 * sg[6]))
            px, py = sg[5], sg[6]
        elif sg[0] == "Q":
            for i in range(1, step + 1):
                t = i / step
                u = 1 - t
                cur.append((u * u * px + 2 * u * t * sg[1] + t * t * sg[3], u * u * py + 2 * u * t * sg[2] + t * t * sg[4]))
            px, py = sg[3], sg[4]
        elif sg[0] == "A":
            p = arc_center(px, py, sg[1], sg[2], sg[3], sg[4], sg[5], sg[6], sg[7])
            if p is None:
                cur.append((sg[6], sg[7]))
            else:
                cx, cy, rx, ry, c, s, t1, dt = p
                n = max(4, int(abs(dt) / (2 * math.pi) * 64))
                for i in range(1, n + 1):
                    t = t1 + dt * i / n
                    x, y = rx * math.cos(t), ry * math.sin(t)
                    cur.append((cx + c * x - s * y, cy + s * x + c * y))
            px, py = sg[6], sg[7]
        elif sg[0] == "Z":
            if cur:
                cur.append(cur[0])
                px, py = cur[0]
    if len(cur) > 1:
        polys.append(cur)
    return polys


def clip_poly(subject, clip):
    """Sutherland-Hodgman: `subject` polygon clipped by convex `clip` (either winding)."""
    area = sum(clip[i][0] * clip[(i + 1) % len(clip)][1] - clip[(i + 1) % len(clip)][0] * clip[i][1] for i in range(len(clip)))
    sign = 1 if area > 0 else -1

    def inside(p, a, b):
        return sign * ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) >= 0

    def cut(p, q, a, b):
        x1, y1, x2, y2 = p[0], p[1], q[0], q[1]
        x3, y3, x4, y4 = a[0], a[1], b[0], b[1]
        den = (x1 - x2) * (y3 - y4) - (y1 - y2) * (x3 - x4)
        if den == 0:
            return q
        t = ((x1 - x3) * (y3 - y4) - (y1 - y3) * (x3 - x4)) / den
        return (x1 + t * (x2 - x1), y1 + t * (y2 - y1))

    out = list(subject)
    for i in range(len(clip)):
        a, b = clip[i], clip[(i + 1) % len(clip)]
        inp, out = out, []
        if not inp:
            break
        prev = inp[-1]
        for p in inp:
            if inside(p, a, b):
                if not inside(prev, a, b):
                    out.append(cut(prev, p, a, b))
                out.append(p)
            elif inside(prev, a, b):
                out.append(cut(prev, p, a, b))
            prev = p
    return out


def clip_segment(p, q, clip):
    """The part of segment p-q inside convex `clip`, or None (Cyrus-Beck)."""
    area = sum(clip[i][0] * clip[(i + 1) % len(clip)][1] - clip[(i + 1) % len(clip)][0] * clip[i][1] for i in range(len(clip)))
    sign = 1 if area > 0 else -1
    t0, t1 = 0.0, 1.0
    dx, dy = q[0] - p[0], q[1] - p[1]
    for i in range(len(clip)):
        a, b = clip[i], clip[(i + 1) % len(clip)]
        nx, ny = -(b[1] - a[1]) * sign, (b[0] - a[0]) * sign
        num = nx * (p[0] - a[0]) + ny * (p[1] - a[1])
        den = nx * dx + ny * dy
        if den == 0:
            if num < 0:
                return None
            continue
        t = -num / den
        if den > 0:
            t0 = max(t0, t)
        else:
            t1 = min(t1, t)
        if t0 > t1:
            return None
    return (p[0] + t0 * dx, p[1] + t0 * dy), (p[0] + t1 * dx, p[1] + t1 * dy)


def inside_convex(pt, clip):
    area = sum(clip[i][0] * clip[(i + 1) % len(clip)][1] - clip[(i + 1) % len(clip)][0] * clip[i][1] for i in range(len(clip)))
    sign = 1 if area > 0 else -1
    for i in range(len(clip)):
        a, b = clip[i], clip[(i + 1) % len(clip)]
        if sign * ((b[0] - a[0]) * (pt[1] - a[1]) - (b[1] - a[1]) * (pt[0] - a[0])) < -1e-6:
            return False
    return True


# ---------------------------------------------------------------- SVG elements

def num_attr(el, name, default=0.0):
    v = el.get(name)
    return float(v) if v not in (None, "") else default


def element_segs(el):
    tag = el.tag.replace(NS, "")
    if tag == "path":
        return parse_path(el.get("d", ""))
    if tag in ("circle", "ellipse"):
        cx, cy = num_attr(el, "cx"), num_attr(el, "cy")
        rx = num_attr(el, "r") if tag == "circle" else num_attr(el, "rx")
        ry = num_attr(el, "r") if tag == "circle" else num_attr(el, "ry")
        return [("M", cx - rx, cy), ("A", rx, ry, 0.0, 0, 1, cx + rx, cy), ("A", rx, ry, 0.0, 0, 1, cx - rx, cy), ("Z",)]
    if tag == "rect":
        x, y, w, h = num_attr(el, "x"), num_attr(el, "y"), num_attr(el, "width"), num_attr(el, "height")
        rx = el.get("rx")
        ry = el.get("ry")
        rx = float(rx) if rx else (float(ry) if ry else 0.0)
        ry = float(ry) if ry else rx
        rx, ry = min(rx, w / 2), min(ry, h / 2)
        if rx <= 0 or ry <= 0:
            return [("M", x, y), ("L", x + w, y), ("L", x + w, y + h), ("L", x, y + h), ("Z",)]
        return [("M", x + rx, y), ("L", x + w - rx, y), ("A", rx, ry, 0.0, 0, 1, x + w, y + ry),
                ("L", x + w, y + h - ry), ("A", rx, ry, 0.0, 0, 1, x + w - rx, y + h),
                ("L", x + rx, y + h), ("A", rx, ry, 0.0, 0, 1, x, y + h - ry),
                ("L", x, y + ry), ("A", rx, ry, 0.0, 0, 1, x + rx, y), ("Z",)]
    if tag == "line":
        return [("M", num_attr(el, "x1"), num_attr(el, "y1")), ("L", num_attr(el, "x2"), num_attr(el, "y2"))]
    if tag in ("polyline", "polygon"):
        v = [float(t) for t in re.split(r"[\s,]+", (el.get("points") or "").strip()) if t]
        pts = list(zip(v[0::2], v[1::2]))
        segs = [("M",) + pts[0]] + [("L",) + p for p in pts[1:]]
        return segs + ([("Z",)] if tag == "polygon" else [])
    raise ArtError(f"<{tag}> is not supported in companion art")


STYLE_KEYS = ("fill", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "opacity", "fill-opacity", "stroke-opacity")


def style_of(el, parent):
    st = dict(parent)
    if el.get("style"):
        raise ArtError("use attributes, not style=")
    for k in STYLE_KEYS:
        if el.get(k) is not None:
            if k == "opacity":
                st["opacity"] = st.get("opacity", 1.0) * float(el.get(k))
            else:
                st[k] = el.get(k)
    return st


def colour(v, alpha):
    if v is None or v == "none":
        return None
    v = v.strip()
    if not re.fullmatch(r"#[0-9A-Fa-f]{6}", v):
        if re.fullmatch(r"#[0-9A-Fa-f]{3}", v):
            v = "#" + "".join(ch * 2 for ch in v[1:])
        else:
            raise ArtError(f"colour {v!r}: write #RRGGBB")
    v = v.upper()
    if alpha < 0.999:
        v += f"{max(0, min(255, round(alpha * 255))):02X}"
    return v


def shape_of(segs, st, scale):
    alpha = float(st.get("opacity", 1.0))
    fill = colour(st.get("fill", "#000000"), alpha * float(st.get("fill-opacity", 1.0)))
    stroke = colour(st.get("stroke"), alpha * float(st.get("stroke-opacity", 1.0)))
    out = {"d": path_d(segs)}
    if fill:
        out["fill"] = fill
    if stroke:
        w = float(st.get("stroke-width", 1.0)) * scale
        if w > 0:
            out["stroke"] = stroke
            out["width"] = round(w, 2)
            out["cap"] = st.get("stroke-linecap", "butt")
            out["join"] = st.get("stroke-linejoin", "miter")
            if out["cap"] not in ("butt", "round", "square") or out["join"] not in ("miter", "round", "bevel"):
                raise ArtError("linecap butt/round/square and linejoin miter/round/bevel only")
    if "fill" not in out and "stroke" not in out:
        return None
    return out


class Reader:
    def __init__(self, path):
        self.path = path
        self.root = ET.parse(path).getroot()
        self.clips = {}
        for cp in self.root.iter(NS + "clipPath"):
            kids = [k for k in cp if k.tag.replace(NS, "") in ("ellipse", "circle", "rect", "path")]
            if len(kids) != 1:
                raise ArtError(f"{path}: clip path {cp.get('id')} must hold one shape")
            self.clips[cp.get("id")] = kids[0]

    def clip_polygon(self, cid, m):
        el = self.clips.get(cid)
        if el is None:
            raise ArtError(f"{self.path}: no clip path {cid}")
        segs = transform_segs(element_segs(el), mul(parse_transform(el.get("transform")), m))
        polys = flatten(segs, 32)
        if len(polys) != 1:
            raise ArtError("a clip path must be one closed shape")
        poly = polys[0][:-1] if polys[0][0] == polys[0][-1] else polys[0]
        return poly

    def layers(self):
        """[(id, [shape...])] in document order."""
        out = []
        top = list(self.root)
        for g in top:
            tag = g.tag.replace(NS, "")
            if tag == "clipPath" or tag in ("defs", "title", "desc"):
                continue
            lid = g.get("id")
            if tag != "g" or not lid or not LAYER_RE.match(lid):
                raise ArtError(f"{self.path}: top level holds only <g id=...> layers (keyline, body, eyes, mouth, prop-N); found <{tag} id={lid!r}>")
            shapes = []
            self.walk(g, IDENT, {}, None, shapes)
            if shapes:
                out.append((lid, shapes))
        return out

    def walk(self, el, m, st, clip, shapes):
        tag = el.tag.replace(NS, "")
        if tag in ("clipPath", "defs", "title", "desc"):
            return
        m = mul(parse_transform(el.get("transform")), m)
        st = style_of(el, st)
        if el.get("clip-path"):
            cid = re.fullmatch(r"url\(#([^)]+)\)", el.get("clip-path").strip())
            if not cid:
                raise ArtError("clip-path must be url(#id)")
            if clip is not None:
                raise ArtError("nested clip paths are not supported")
            clip = self.clip_polygon(cid.group(1), m)
        if tag == "g":
            for k in el:
                self.walk(k, m, st, clip, shapes)
            return
        if tag in ("text", "image", "use", "linearGradient", "radialGradient", "filter", "mask", "pattern"):
            raise ArtError(f"<{tag}> is not allowed in companion art: flat shapes only")
        if tag in ("line", "polyline"):
            st = dict(st, fill="none")
        segs = transform_segs(element_segs(el), m)
        sim = similarity(m)
        scale = sim[0] if sim else math.sqrt(abs(m[0] * m[3] - m[1] * m[2]))
        if clip is None:
            s = shape_of(segs, st, scale)
            if s:
                shapes.append(s)
            return
        polys = flatten(segs, 24)
        if all(inside_convex(p, clip) for poly in polys for p in poly):
            s = shape_of(segs, st, scale)
            if s:
                shapes.append(s)
            return
        filled = st.get("fill", "#000000") not in (None, "none")
        if filled:
            for poly in polys:
                cut = clip_poly(poly[:-1] if poly[0] == poly[-1] else poly, clip)
                if len(cut) >= 3:
                    cs = [("M",) + cut[0]] + [("L",) + p for p in cut[1:]] + [("Z",)]
                    s = shape_of(cs, dict(st, stroke="none"), scale)
                    if s:
                        shapes.append(s)
        if st.get("stroke") not in (None, "none"):
            for poly in polys:
                for a, b in zip(poly, poly[1:]):
                    seg = clip_segment(a, b, clip)
                    if seg:
                        s = shape_of([("M",) + seg[0], ("L",) + seg[1]], dict(st, fill="none"), scale)
                        if s:
                            shapes.append(s)


def bounds(shapes):
    xs, ys = [], []
    for s in shapes:
        pad = s.get("width", 0) / 2 if s.get("stroke") else 0
        for poly in flatten(parse_path(s["d"]), 8):
            for x, y in poly:
                xs += [x - pad, x + pad]
                ys += [y - pad, y + pad]
    if not xs:
        return None
    return min(xs), min(ys), max(xs), max(ys)


# ---------------------------------------------------------------- motion

def check_motion(tracks, where):
    if not isinstance(tracks, list):
        raise ArtError(f"{where}: motion is a list of tracks")
    for t in tracks:
        if t.get("ch") not in CHANNELS:
            raise ArtError(f"{where}: channel {t.get('ch')!r} (one of {sorted(CHANNELS)})")
        kinds = [k for k in ("wave", "keys", "mic") if k in t]
        if len(kinds) != 1:
            raise ArtError(f"{where}: a track has one of wave, keys or mic")
        if "wave" in t and (len(t["wave"]) != 3 or t["wave"][1] <= 0):
            raise ArtError(f"{where}: wave is [amplitude, period s, phase 0..1]")
        if "keys" in t:
            ks = t["keys"]
            if len(ks) < 2 or any(len(k) != 2 for k in ks) or any(ks[i][0] >= ks[i + 1][0] for i in range(len(ks) - 1)) or ks[0][0] != 0:
                raise ArtError(f"{where}: keys are [[0, v], [t, v], ...] with rising times")
            if t.get("ease", "smooth") not in ("smooth", "linear", "out", "in"):
                raise ArtError(f"{where}: ease is smooth, linear, out or in")
            if "delay" in t and not 0 <= t["delay"] < 60:
                raise ArtError(f"{where}: delay is seconds, 0 to 60")
            if "every" in t and (len(t["every"]) != 2 or not 0 < t["every"][0] <= t["every"][1]):
                raise ArtError(f"{where}: every is [shortest s, longest s]")
        if "mic" in t and len(t["mic"]) != 2:
            raise ArtError(f"{where}: mic is [base, gain]")
    return tracks


def build_states(folder, manifest):
    states = {}
    idle_body = None
    for key in STATES + OPTIONAL_STATES:
        spec = manifest.get("states", {}).get(key, {})
        variants = {}
        for variant in ("full", "small"):
            p = os.path.join(folder, variant, key + ".svg")
            if not os.path.exists(p):
                if key in OPTIONAL_STATES:
                    break
                raise ArtError(f"missing {variant}/{key}.svg")
            layers = []
            for lid, shapes in Reader(p).layers():
                b = bounds(shapes)
                layer = {"id": lid, "shapes": shapes, "pivot": [round((b[0] + b[2]) / 2, 2), round((b[1] + b[3]) / 2, 2)]}
                if lid == "keyline":
                    layer["keyline"] = True
                lm = spec.get("layers", {}).get(lid)
                if lm:
                    layer["motion"] = check_motion(lm, f"{key}.{lid}")
                layers.append(layer)
                if key == "idle" and variant == "full" and lid == "body":
                    idle_body = b
            ids = [lay["id"] for lay in layers]
            if "body" not in ids:
                raise ArtError(f"{variant}/{key}.svg has no body layer")
            variants[variant] = layers
        else:
            # A layer may be drawn in one variant only (fewer sound arcs at
            # cursor size), but motion for a layer neither has is a typo.
            have = {lay["id"] for v in variants.values() for lay in v}
            for lid in spec.get("layers", {}):
                if lid not in have:
                    raise ArtError(f"{key}: motion for layer {lid}, which neither full/ nor small/{key}.svg has")
            st = {"full": variants["full"], "small": variants["small"]}
            if spec.get("motion"):
                st["motion"] = check_motion(spec["motion"], key)
            states[key] = st
    for key in manifest.get("states", {}):
        if key not in states:
            raise ArtError(f"motion for state {key}, which has no drawing")
    return states, idle_body


def build_companion(folder):
    with open(os.path.join(folder, "companion.json"), encoding="utf-8") as f:
        manifest = json.load(f)
    states, idle = build_states(folder, manifest)
    hotspot = manifest.get("hotspot", [34, 34])
    center = manifest.get("center") or [round((idle[0] + idle[2]) / 2, 2), round((idle[1] + idle[3]) / 2, 2)]
    heading = manifest.get("heading")
    if heading is None:
        heading = round(math.degrees(math.atan2(hotspot[1] - center[1], hotspot[0] - center[0])), 1)
    out = {
        "format": FORMAT,
        "id": manifest["id"],
        "name": manifest["name"],
        "blurb": manifest.get("blurb", ""),
        "box": [352, 256],
        "hotspot": hotspot,
        "center": center,
        "length": round(idle[2] - idle[0], 2),
        "size": manifest.get("size", 30),
        "small_below": manifest.get("small_below", 72),
        "heading": heading,
        "max_tilt": manifest.get("max_tilt", 60),
        "trail": manifest.get("trail", "#7B93FF"),
        "states": states,
    }
    if not re.fullmatch(r"[a-z][a-z0-9-]{1,31}", out["id"]):
        raise ArtError("id: 2-32 lowercase letters, digits and dashes")
    return out


def build_mark(folder):
    variants = {}
    for cls in ("small", "medium", "large"):
        shapes = []
        for _lid, s in Reader(os.path.join(folder, cls + ".svg")).layers():
            shapes += s
        variants[cls] = shapes
    return {"format": FORMAT, "box": [256, 256], "small": variants["small"], "medium": variants["medium"], "large": variants["large"]}


def main(argv):
    mark = "--mark" in argv
    args = [a for a in argv if a != "--mark"]
    if len(args) != 2:
        print(__doc__)
        return 2
    try:
        data = build_mark(args[0]) if mark else build_companion(args[0])
    except ArtError as e:
        print(f"{args[0]}: {e}", file=sys.stderr)
        return 1
    with open(args[1], "w", encoding="utf-8", newline="\n") as f:
        json.dump(data, f, sort_keys=True, separators=(",", ":"))
        f.write("\n")
    print(f"wrote {args[1]} ({os.path.getsize(args[1]) // 1024} KB)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

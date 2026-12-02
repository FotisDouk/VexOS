"""Makes the sample wallpapers in disk/pictures/wallpapers/ (shown as /pictures/wallpapers).

    python -I gfx/tools/make_wallpapers.py            (from the repository root)

Needs Python 3 with numpy and Pillow. Every picture is painted here from noise and simple maths
with fixed seeds; nothing is downloaded or copied, so the pictures are original and carry no
license duties beyond the repository's. Running it again gives the same files.

* sunset.bmp  the sun going down behind layers of mountains, clouds lit from below.
* aurora.bmp  northern lights and stars over a still lake with a dark shore.
* sea.bmp     the open sea under a blue sky with clouds, the sun glittering on the waves.

Each is 1280x720, 24-bit (2.6 MiB on the disk, 3.5 MiB decoded): 16:9, so `fill` covers a
1920x1080 screen at 1.5x (the desktop interpolates when it enlarges) and a 1024x768 one by
cutting the sides. They are painted at twice the size and shrunk, so edges are smooth, and a
little grain hides the steps of the 8-bit gradients. The top-left, where the desktop's icons
sit, is kept dark enough for their white labels.
"""

import os

import numpy as np
from PIL import Image

W, H = 1280, 720
SS = 2  # painted at twice the size, then shrunk
PW, PH = W * SS, H * SS

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "disk", "pictures", "wallpapers")


def hexrgb(h):
    return np.array([int(h[i:i + 2], 16) for i in (1, 3, 5)], dtype=np.float32)


def gradient(stops, t):
    """Colours at positions t (array, 0..1) between (position, "#rrggbb") stops."""
    pos = np.array([p for p, _ in stops], dtype=np.float32)
    cols = np.stack([hexrgb(c) for _, c in stops])
    return np.stack([np.interp(t, pos, cols[:, k]) for k in range(3)], axis=-1).astype(np.float32)


def smooth_resize(grid, w, h):
    return np.asarray(Image.fromarray(grid.astype(np.float32), "F").resize((w, h), Image.BICUBIC), dtype=np.float32)


def fbm(rng, w, h, cells, octaves, gain=0.5, stretch=1.0):
    """Value noise summed over octaves, about 0..1. `cells` is the coarsest grid across the
    width; `stretch` > 1 makes features wider than tall."""
    out = np.zeros((h, w), np.float32)
    amp, total = 1.0, 0.0
    for o in range(octaves):
        gw = int(cells * 2 ** o) + 2
        gh = max(2, int(gw * h / w * stretch) + 2)
        out += amp * smooth_resize(rng.random((gh, gw)), w, h)
        total += amp
        amp *= gain
    return out / total


def ridge(rng, n, roughness, first=1.0):
    """A mountain ridge by midpoint displacement: n+1 heights about -1..1."""
    size = 1
    while size < n:
        size *= 2
    y = np.zeros(size + 1, np.float32)
    y[0], y[-1] = rng.uniform(-first, first, 2)
    step, amp = size, first
    while step > 1:
        half = step // 2
        for i in range(half, size, step):
            y[i] = (y[i - half] + y[i + half]) / 2 + rng.uniform(-amp, amp)
        amp *= roughness
        step = half
    return np.interp(np.linspace(0, size, n + 1), np.arange(size + 1), y)


def finish(img, rng, name):
    """Grain, shrink, save."""
    img = img + rng.normal(0, 1.2, img.shape).astype(np.float32)
    pic = Image.fromarray(np.clip(img, 0, 255).round().astype(np.uint8), "RGB")
    pic = pic.resize((W, H), Image.LANCZOS)
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, name)
    pic.save(path, "BMP")
    print("wrote", os.path.normpath(path), os.path.getsize(path), "bytes")


def mix(a, b, t):
    t = t[..., None] if np.ndim(t) == 2 else t
    return a * (1 - t) + b * t


def sunset():
    rng = np.random.default_rng(1961)
    y = np.linspace(0, 1, PH, dtype=np.float32)[:, None] * np.ones((1, PW), np.float32)
    x = np.linspace(0, 1, PW, dtype=np.float32)[None, :] * np.ones((PH, 1), np.float32)
    horizon = 0.70
    sky = gradient([(0.0, "#12143a"), (0.20, "#2b2358"), (0.38, "#6a2f6e"), (0.48, "#c2456a"),
                    (0.55, "#ee7a43"), (0.60, "#ffc874"), (1.0, "#ffe2a0")], y)
    # the sun, low over the ridges, and its glow
    sx, sy, sr = 0.64, 0.545, 0.030
    d = np.sqrt(((x - sx) * PW / PH) ** 2 + (y - sy) ** 2)
    glow = np.exp(-d / 0.05) * 0.6 + np.exp(-d / 0.25) * 0.3
    sky = sky + glow[..., None] * hexrgb("#ffb35a") * 0.6
    sky = mix(sky, hexrgb("#fff4d6") * np.ones_like(sky), np.clip((sr - d) / 0.004, 0, 1))
    # long thin clouds, lit orange near the sun and the horizon, dusky higher up
    n = fbm(rng, PW, PH, 3, 6, stretch=6.0)
    band = np.exp(-((y - 0.36) / 0.12) ** 2)
    cloud = np.clip((n - 0.53) * 5.0, 0, 1) * band
    lit = np.clip(1 - np.abs(y - 0.50) / 0.30, 0, 1) * (0.45 + 0.55 * np.exp(-np.abs(x - sx) / 0.30))
    ccol = mix(hexrgb("#3a2550") * np.ones_like(sky), hexrgb("#ff9a6a") * np.ones_like(sky), lit)
    sky = mix(sky, ccol, cloud * 0.85)
    img = sky
    # mountain layers, far to near: hazy and light, then darker and sharper
    layers = [
        (0.60, 0.08, "#a85478", 0.60, 0.55),
        (0.64, 0.09, "#7d3a6a", 0.58, 0.45),
        (0.69, 0.10, "#4a2350", 0.58, 0.25),
        (0.78, 0.13, "#22122e", 0.60, 0.10),
        (0.88, 0.10, "#0e0814", 0.62, 0.0),
    ]
    for base, height, col, rough, haze in layers:
        r = ridge(rng, PW - 1, rough)
        top = base - height * (0.5 + 0.5 * r)  # top of the ridge per column
        inside = np.clip((y - top[None, :]) * PH / 1.5, 0, 1)
        c = hexrgb(col) * np.ones_like(img)
        # light from the sun along the ridge tops of the far layers, then haze toward the base
        fade = np.clip((y - top[None, :]) / 0.12, 0, 1)
        c = mix(c, hexrgb("#ff9e70") * np.ones_like(img), (1 - fade) * haze * 0.5)
        c = mix(c, img, haze * 0.35 * (1 - fade))
        img = mix(img, c, inside)
        # a little mist sits in front of each layer's foot
        mist = np.exp(-((y - (base + 0.02)) / 0.03) ** 2) * haze * 0.35
        img = mix(img, hexrgb("#e78a7a") * np.ones_like(img), mist)
    finish(img, rng, "sunset.bmp")


def aurora():
    rng = np.random.default_rng(1859)
    y = np.linspace(0, 1, PH, dtype=np.float32)[:, None] * np.ones((1, PW), np.float32)
    x = np.linspace(0, 1, PW, dtype=np.float32)[None, :] * np.ones((PH, 1), np.float32)
    shore = 0.66
    sky = gradient([(0.0, "#03050d"), (0.45, "#071428"), (0.66, "#0f2a3c"), (1.0, "#0f2a3c")], y)
    # stars: more toward the top, a few bright ones with a soft halo
    stars = np.zeros((PH, PW), np.float32)
    count = 2600
    sxs = rng.integers(0, PW, count)
    sys_ = (rng.random(count) ** 1.6 * shore * PH).astype(int)
    mags = rng.random(count) ** 6
    for sx, sy, m in zip(sxs, sys_, mags):
        rad = 1 + int(m * 3)
        y0, y1, x0, x1 = max(0, sy - rad), min(PH, sy + rad + 1), max(0, sx - rad), min(PW, sx + rad + 1)
        yy, xx = np.mgrid[y0:y1, x0:x1]
        stars[y0:y1, x0:x1] += (0.25 + 0.75 * m) * np.exp(-((yy - sy) ** 2 + (xx - sx) ** 2) / (0.6 + 2.2 * m))
    tint = mix(hexrgb("#bcd4ff") * np.ones((PH, PW, 3), np.float32), hexrgb("#fff0d8") * np.ones((PH, PW, 3), np.float32), rng.random((PH, PW)).astype(np.float32) * 0.0 + 0.3)
    sky = sky + np.clip(stars, 0, 1.2)[..., None] * tint
    # the aurora: curtains with a bright lower edge, fading upward, combed into rays
    light = np.zeros((PH, PW, 3), np.float32)
    rays = fbm(rng, PW, 1, 180, 3)[0]
    curtains = [
        # (edge at the left, at the right, fold size, strength, height)
        (0.20, 0.46, 0.05, 1.0, 0.20),
        (0.33, 0.24, 0.03, 0.55, 0.14),
    ]
    xs = x[0]
    for left, right, fold, strength, length in curtains:
        wobble = ridge(rng, PW - 1, 0.62, 1.0) * fold
        sweep = left + (right - left) * (3 * xs ** 2 - 2 * xs ** 3)
        edge = sweep + wobble + 0.02 * np.sin(2 * np.pi * (xs * 1.7 + rng.random()))
        h = y - edge[None, :]  # negative above the edge
        up = np.exp(np.minimum(h, 0) / length) * (0.55 + 0.45 * np.exp(np.minimum(h, 0) / 0.02))
        down = np.exp(-np.maximum(h, 0) / 0.02)  # a soft lower edge
        shape = np.where(h < 0, up, down)
        along = 0.25 + 0.75 * fbm(rng, PW, 1, 5, 3)[0] ** 1.5
        comb = 0.55 + 0.45 * rays
        k = shape * (comb * along)[None, :] * strength
        hue = np.clip(-h / (length * 1.6), 0, 1)  # green at the edge, violet high up
        col = gradient([(0.0, "#62ffb0"), (0.35, "#2fe08f"), (0.7, "#1f8f9a"), (1.0, "#7a3fc8")], hue)
        light += k[..., None] * col
    sky = sky + light * 1.5
    img = sky
    # far mountains and the forested shore, black against the sky
    r = ridge(rng, PW - 1, 0.55)
    top = 0.60 - 0.10 * (0.5 + 0.5 * r) ** 1.4
    img = mix(img, hexrgb("#060b14") * np.ones_like(img), np.clip((y - top[None, :]) * PH / 1.5, 0, 1))
    trees = np.abs(np.sin(np.linspace(0, 1, PW) * np.pi * 330 + rng.random() * 9)) ** 3 * 0.018
    trees *= 0.5 + 0.5 * fbm(rng, PW, 1, 40, 3)[0]
    tree_top = shore - 0.012 - trees - 0.01 * (0.5 + 0.5 * ridge(rng, PW - 1, 0.5))
    img = mix(img, hexrgb("#02050a") * np.ones_like(img), np.clip((y - tree_top[None, :]) * PH / 1.5, 0, 1))
    # the lake: the sky mirrored, darker, broken by slow ripples
    sh = int(shore * PH)
    for row in range(sh, PH):
        depth = (row - sh) / (PH - sh)
        src = sh - 1 - int((row - sh) * 1.0)
        src = max(0, src)
        shift = int(7 * depth * np.sin(row * 0.45 + 3 * np.sin(row * 0.051)))
        line = np.roll(img[src], shift, axis=0)
        img[row] = line * (0.55 - 0.2 * depth) + hexrgb("#030a12") * (0.45 + 0.2 * depth)
    shine = np.exp(-((y - shore) / 0.003) ** 2) * 0.08
    img = img + shine[..., None] * hexrgb("#3a8f9a")
    finish(img, rng, "aurora.bmp")


def sea():
    rng = np.random.default_rng(1492)
    y = np.linspace(0, 1, PH, dtype=np.float32)[:, None] * np.ones((1, PW), np.float32)
    x = np.linspace(0, 1, PW, dtype=np.float32)[None, :] * np.ones((PH, 1), np.float32)
    horizon = 0.60
    sky = gradient([(0.0, "#123a78"), (0.30, "#2a62a8"), (0.52, "#7fb2de"), (0.60, "#c6e0f2"), (1.0, "#c6e0f2")], y)
    sx, sy = 0.70, 0.20
    d = np.sqrt(((x - sx) * PW / PH) ** 2 + (y - sy) ** 2)
    sky = sky + (np.exp(-d / 0.05) * 0.9 + np.exp(-d / 0.22) * 0.35)[..., None] * hexrgb("#fff6dc") * 0.55
    sky = mix(sky, hexrgb("#fffdf4") * np.ones_like(sky), np.clip((0.022 - d) / 0.004, 0, 1))
    # cumulus: puffy noise, flatter toward the horizon, fewer at the top left (the icons)
    n = fbm(rng, PW, PH, 5, 7, gain=0.55, stretch=0.6)
    detail = fbm(rng, PW, PH, 24, 4)
    band = np.exp(-((y - 0.36) / 0.16) ** 2) * (0.55 + 0.45 * np.clip(x * 1.6, 0, 1))
    dens = np.clip((n * 0.85 + detail * 0.15 - 0.52) * 9.0, 0, 1) * band
    shade = np.clip((n - np.roll(n, -int(0.012 * PH), axis=0)) * 9 + 0.5, 0, 1)  # lit from above
    ccol = mix(hexrgb("#8ea6c2") * np.ones_like(sky), hexrgb("#ffffff") * np.ones_like(sky), shade)
    ccol = mix(ccol, hexrgb("#fff1d6") * np.ones_like(sky), np.exp(-d / 0.2) * 0.6)
    sky = mix(sky, ccol, dens * (y < horizon))
    img = sky
    # the sea: waves in perspective, deep blue near, hazy at the horizon, the sun's glitter
    hy = int(horizon * PH)
    rows = np.arange(hy, PH)
    dist = 1.0 / ((rows - hy + 1.5) / PH)  # far = large
    X = (np.arange(PW)[None, :] - PW / 2) / PH * dist[:, None]
    Z = dist[:, None] * np.ones((1, PW))
    wave = np.zeros((PH - hy, PW), np.float32)
    for k in range(9):
        ang = rng.uniform(-0.7, 0.7)
        f = 6 * 1.55 ** k
        wave += np.sin(f * (X * np.sin(ang) + Z * np.cos(ang) * 0.18) + rng.uniform(0, 6.3)) / 1.45 ** k
    wave /= 2.2
    near = np.clip((rows - hy) / (PH - hy), 0, 1)[:, None]
    base = gradient([(0.0, "#8fb7d4"), (0.08, "#4f86b0"), (0.4, "#1c5a8a"), (1.0, "#0a3358")], near[:, 0])[:, None, :]
    sea = base * (1 + 0.10 * wave[..., None] * (0.3 + 0.7 * near[..., None]))
    sea = sea + hexrgb("#ffffff") * np.clip(wave - 0.8, 0, 1)[..., None] * 0.15 * near[..., None]
    col = np.arange(PW)[None, :] / PW
    spread = 0.03 + 0.25 * near
    glitter = np.exp(-((col - sx) / spread) ** 2) * np.clip(wave - 0.15, 0, 1) ** 3 * (1.3 - near * 0.6)
    sea = sea + glitter[..., None] * hexrgb("#fff5d8") * 1.6
    haze = np.exp(-(rows - hy) / (0.02 * PH))[:, None, None]
    sea = mix(sea, hexrgb("#c6e0f2") * np.ones_like(sea), haze[..., 0] * 0.8)
    img[hy:] = sea
    finish(img, rng, "sea.bmp")


if __name__ == "__main__":
    sunset()
    aurora()
    sea()

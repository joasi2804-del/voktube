"""Generates the RustTube app icons (rounded graphite tile + ember play mark).

Run from the project root:  python scripts\\make_icons.py
"""
import math
from pathlib import Path

from PIL import Image, ImageDraw


TOP = (30, 30, 34)
BOTTOM = (14, 14, 16)
ACCENT = (255, 68, 56, 255)


def artwork(size: int) -> Image.Image:
    s = size * 4
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))

    pad = int(s * 0.055)
    radius = int(s * 0.235)

    # Soft matte charcoal gradient, opaque inside the rounded tile.
    grad = Image.new("RGBA", (1, s))
    for y in range(s):
        t = y / max(1, s - 1)
        grad.putpixel((0, y), (
            int(TOP[0] + (BOTTOM[0] - TOP[0]) * t),
            int(TOP[1] + (BOTTOM[1] - TOP[1]) * t),
            int(TOP[2] + (BOTTOM[2] - TOP[2]) * t),
            255,
        ))
    grad = grad.resize((s, s))
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([pad, pad, s - pad, s - pad], radius=radius, fill=255)
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)

    # Very subtle top-edge highlight so the tile reads as a physical surface.
    d.rounded_rectangle(
        [pad + 2, pad + 2, s - pad - 2, s - pad - 2],
        radius=radius - 2,
        outline=(255, 255, 255, 22),
        width=max(2, s // 320),
    )

    # Ember play triangle with softly rounded corners, optically centred.
    # The outline is built explicitly: straight edges end in tangent points,
    # corners are sampled arcs of radius r.
    corner_r = 0.022 * s
    pts = [
        (0.372 * s, 0.268 * s),
        (0.372 * s, 0.732 * s),
        (0.752 * s, 0.500 * s),
    ]
    outline = []
    for i in range(3):
        px, py = pts[i]
        ax, ay = pts[(i + 1) % 3]
        bx, by = pts[(i + 2) % 3]
        ux, uy = ax - px, ay - py
        vx, vy = bx - px, by - py
        ul = math.hypot(ux, uy)
        vl = math.hypot(vx, vy)
        ux, uy, vx, vy = ux / ul, uy / ul, vx / vl, vy / vl
        cos_t = max(-1.0, min(1.0, ux * vx + uy * vy))
        sin_half = math.sqrt(max(1e-9, (1.0 - cos_t) / 2.0))
        cos_half = math.sqrt(max(1e-9, (1.0 + cos_t) / 2.0))
        # Distance from the vertex to each tangent point and to the arc centre.
        tangent_d = corner_r * cos_half / sin_half
        center_d = corner_r / sin_half
        qx, qy = ux + vx, uy + vy
        ql = math.hypot(qx, qy)
        cx, cy = px + qx / ql * center_d, py + qy / ql * center_d
        t_in = (px + vx * tangent_d, py + vy * tangent_d)
        t_out = (px + ux * tangent_d, py + uy * tangent_d)
        a_in = math.atan2(t_in[1] - cy, t_in[0] - cx)
        a_out = math.atan2(t_out[1] - cy, t_out[0] - cx)
        delta = a_out - a_in
        while delta > math.pi:
            delta -= 2 * math.pi
        while delta < -math.pi:
            delta += 2 * math.pi
        steps = 16
        for k in range(steps + 1):
            ang = a_in + delta * k / steps
            outline.append((cx + corner_r * math.cos(ang), cy + corner_r * math.sin(ang)))
    d.polygon(outline, fill=ACCENT)

    return img.resize((size, size), Image.Resampling.LANCZOS)


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    icons = root / "src-tauri" / "icons"
    icons.mkdir(parents=True, exist_ok=True)

    outputs = [
        ("32x32.png", 32),
        ("128x128.png", 128),
        ("128x128@2x.png", 256),
        ("icon.png", 1024),
    ]
    for name, size in outputs:
        target = icons / name
        artwork(size).save(target)
        print(f"{target}  {size}x{size}  {target.stat().st_size} bytes")

    ico = icons / "icon.ico"
    artwork(256).save(ico, sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    print(f"{ico}  multi-size ICO  {ico.stat().st_size} bytes")


if __name__ == "__main__":
    main()

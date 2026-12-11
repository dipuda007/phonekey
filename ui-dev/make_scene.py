"""Draw a made-up game scene (2400 x 1080) for UI screenshots: dusk sky, hills, a road and crates.

Everything here is drawn from code: no game art. Usage: python ui-dev/make_scene.py <out.png>
"""

import math
import random
import sys

from PIL import Image, ImageDraw, ImageFilter

W, H = 2400, 1080
HORIZON = 520


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))


def main(out):
    random.seed(7)
    img = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(img)
    # sky: deep blue at the top, warm near the horizon
    for y in range(HORIZON + 1):
        t = y / HORIZON
        c = lerp((24, 38, 74), (96, 120, 168), t / 0.7) if t < 0.7 else lerp((96, 120, 168), (236, 168, 120), (t - 0.7) / 0.3)
        d.line([(0, y), (W, y)], fill=c)
    # sun glow
    glow = Image.new("RGB", (W, H), (0, 0, 0))
    ImageDraw.Draw(glow).ellipse((1500, 300, 1900, 700), fill=(255, 190, 120))
    glow = glow.filter(ImageFilter.GaussianBlur(90))
    img = Image.blend(img, Image.composite(glow, img, glow.convert("L")), 0.55)
    d = ImageDraw.Draw(img)
    d.ellipse((1655, 455, 1745, 545), fill=(255, 226, 180))
    # hill layers, far to near
    for layer, (col, amp, base) in enumerate([((70, 84, 118), 70, 470), ((52, 66, 88), 90, 505), ((38, 52, 60), 60, 530)]):
        pts = [(0, H)]
        ph = random.random() * 6
        for x in range(0, W + 40, 40):
            y = base - amp * (0.55 + 0.45 * math.sin(x / (260 + layer * 90) + ph)) - 18 * math.sin(x / 70 + ph * 2)
            pts.append((x, y))
        pts.append((W, H))
        d.polygon(pts, fill=col)
    # ground
    for y in range(HORIZON + 10, H):
        t = (y - HORIZON) / (H - HORIZON)
        d.line([(0, y), (W, y)], fill=lerp((62, 74, 54), (34, 42, 30), t))
    # road to the horizon
    vx = W * 0.47
    d.polygon([(vx - 14, HORIZON + 12), (vx + 14, HORIZON + 12), (W * 0.78, H), (W * 0.16, H)], fill=(70, 70, 74))
    for i in range(14):
        t0, t1 = (i / 14) ** 2, ((i + 0.5) / 14) ** 2
        y0, y1 = HORIZON + 12 + (H - HORIZON - 12) * t0, HORIZON + 12 + (H - HORIZON - 12) * t1
        x0 = vx + (W * 0.47 - vx) * t0
        w0, w1 = 2 + 10 * t0, 2 + 10 * t1
        d.polygon([(x0 - w0, y0), (x0 + w0, y0), (x0 + w1, y1), (x0 - w1, y1)], fill=(214, 204, 160))
    # crates and a wall
    def crate(x, y, s):
        d.rectangle((x, y - s, x + s, y), fill=(122, 92, 58), outline=(70, 52, 32), width=max(2, s // 18))
        d.line((x, y - s, x + s, y), fill=(90, 66, 40), width=max(2, s // 14))
        d.polygon([(x, y - s), (x + s * 0.25, y - s * 1.18), (x + s * 1.25, y - s * 1.18), (x + s, y - s)], fill=(146, 112, 72))
        d.polygon([(x + s, y), (x + s, y - s), (x + s * 1.25, y - s * 1.18), (x + s * 1.25, y - s * 0.18)], fill=(96, 72, 46))
    crate(260, 900, 150)
    crate(430, 930, 110)
    crate(1720, 700, 70)
    crate(1800, 705, 52)
    d.rectangle((1250, 600, 1480, 690), fill=(86, 92, 100))
    d.rectangle((1250, 600, 1480, 612), fill=(110, 116, 124))
    # trees
    for x, y, s in [(980, 560, 60), (1040, 566, 46), (2050, 600, 90), (2160, 610, 70), (640, 590, 70)]:
        d.rectangle((x - s * 0.06, y - s * 0.4, x + s * 0.06, y), fill=(48, 36, 28))
        d.polygon([(x - s * 0.45, y - s * 0.3), (x + s * 0.45, y - s * 0.3), (x, y - s * 1.6)], fill=(36, 70, 52))
    img = img.filter(ImageFilter.GaussianBlur(0.6))
    img.save(out)
    print(out)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "scene.png")

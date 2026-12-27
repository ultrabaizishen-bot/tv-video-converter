"""生成应用图标：Google 蓝圆角方块 + 播放三角 + 进度条。"""

import os

from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT_ICO = os.path.join(ROOT, "assets", "icon.ico")
OUT_UI = os.path.join(ROOT, "ui", "icon.ico")

SIZE = 1024
BLUE = (26, 115, 232, 255)
TRACK = (122, 178, 246, 255)
WHITE = (255, 255, 255, 255)
SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]


def draw_icon():
    img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))

    pad = int(SIZE * 0.045)
    radius = int(SIZE * 0.235)
    box = [pad, pad, SIZE - pad, SIZE - pad]

    base = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    ImageDraw.Draw(base).rounded_rectangle(box, radius=radius, fill=BLUE)
    img = Image.alpha_composite(img, base)

    # 顶部柔和高光（单独图层做 alpha 合成，避免直接写入半透明像素）
    sheen = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    ImageDraw.Draw(sheen).rounded_rectangle(
        [pad, pad, SIZE - pad, pad + int(SIZE * 0.34)], radius=radius,
        fill=(255, 255, 255, 22))
    img = Image.alpha_composite(img, sheen)

    d = ImageDraw.Draw(img)

    # 播放三角
    cx, cy = SIZE * 0.515, SIZE * 0.435
    tri_w, tri_h = SIZE * 0.20, SIZE * 0.255
    d.polygon([
        (cx - tri_w * 0.55, cy - tri_h / 2),
        (cx - tri_w * 0.55, cy + tri_h / 2),
        (cx + tri_w * 0.80, cy),
    ], fill=WHITE)

    # 底部进度条
    bar_y = SIZE * 0.705
    bar_h = int(SIZE * 0.062)
    x0, x1 = SIZE * 0.225, SIZE * 0.775
    d.rounded_rectangle([x0, bar_y, x1, bar_y + bar_h], radius=bar_h // 2, fill=TRACK)
    d.rounded_rectangle([x0, bar_y, x0 + (x1 - x0) * 0.56, bar_y + bar_h],
                        radius=bar_h // 2, fill=WHITE)

    return img


def main():
    master = draw_icon()
    for path in (OUT_ICO, OUT_UI):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        master.resize((256, 256), Image.LANCZOS).save(path, format="ICO", sizes=SIZES)
    print("icon ok:", OUT_ICO, os.path.getsize(OUT_ICO), "bytes")


if __name__ == "__main__":
    main()

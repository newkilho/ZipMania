"""설치 마법사 배경 그림 - 위에서 아래로 은은한 그라데이션 + 아이콘 뒤 원형 빛 + 바깥쪽 아자살(亞) 창살 (ZipMania.iss WizardBackImageFile)

python installer/make_back.py  ->  installer/back-<배율>.png, back-dark-<배율>.png
크기는 Inno Setup 6.7 도움말 WizardBackImageFile 의 배율별 영역 (497:360)
"""
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

SIZES = {100: (596, 432), 125: (796, 576), 150: (994, 720), 200: (1272, 922)}
GLOW = (0x32, 0xA3, 0xF2)  # 로고 파랑
CENTER = (0.5, 0.27)  # 첫 페이지 아이콘 자리 (폭·높이 비율)

TILE = 64  # 창살 한 칸 (100% 기준 px) - 촘촘하면 작은 무늬가 몰려 보여 키움 (44 -> 64)
SS = 4  # 선을 매끄럽게 - 이만큼 크게 그려 줄인다

THEMES = {
    # 단색 바탕 (top = bottom, glow 0) - 그라데이션과 빛은 빼고 창살만 (2026-11-21 사용자)
    "back": {"top": (0xFF, 0xFF, 0xFF), "bottom": (0xFF, 0xFF, 0xFF), "glow": 0.0,
             "line": (0x1E, 0x5A, 0x9A), "line_a": 0.11},
    "back-dark": {"top": (0x11, 0x18, 0x26), "bottom": (0x11, 0x18, 0x26), "glow": 0.0,
                  "line": (0x8C, 0xC8, 0xFF), "line_a": 0.09},
}


def lattice(w, h):
    """아자살 선의 덮임(0~1) - 칸마다 亞 꼴 테두리와, 이웃 칸과 잇는 가운데 선"""
    t = TILE * w / 596 * SS
    i, n = t * 0.17, t * 0.11  # 칸 안쪽 여백, 亞 의 모서리 홈 (깊으면 십자로 보인다)
    img = Image.new("L", (w * SS, h * SS), 0)
    d = ImageDraw.Draw(img)
    lw = max(SS, round(1.1 * w / 596 * SS))
    for cy in range(-1, int(h * SS / t) + 2):
        for cx in range(-1, int(w * SS / t) + 2):
            x0, y0 = cx * t, cy * t
            p = [(i + n, i), (t - i - n, i), (t - i - n, i + n), (t - i, i + n), (t - i, t - i - n),
                 (t - i - n, t - i - n), (t - i - n, t - i), (i + n, t - i), (i + n, t - i - n),
                 (i, t - i - n), (i, i + n), (i + n, i + n), (i + n, i)]
            d.line([(x0 + x, y0 + y) for x, y in p], fill=255, width=lw, joint="curve")
            m = t / 2
            for a, b in (((m, 0), (m, i)), ((m, t - i), (m, t)), ((0, m), (i, m)), ((t - i, m), (t, m))):
                d.line([(x0 + a[0], y0 + a[1]), (x0 + b[0], y0 + b[1])], fill=255, width=lw)
    return np.asarray(img.resize((w, h), Image.LANCZOS), float) / 255


def edge_mask(w, h):
    """가운데(아이콘·이름·체크 자리)는 0, 바깥으로 갈수록 1"""
    xs = (np.arange(w) - 0.5 * w) / (0.30 * w)
    ys = (np.arange(h) - 0.45 * h) / (0.46 * h)
    r = np.sqrt(xs[None, :] ** 2 + ys[:, None] ** 2)
    s = np.clip((r - 0.85) / 0.55, 0, 1)
    return s * s * (3 - 2 * s)


def render(w, h, top, bottom, glow, line, line_a):
    y = np.linspace(0.0, 1.0, h)[:, None, None]
    img = np.array(top, float) * (1 - y) + np.array(bottom, float) * y
    img = np.broadcast_to(img, (h, w, 3)).copy()
    xs = (np.arange(w) - CENTER[0] * w) / w
    ys = (np.arange(h) - CENTER[1] * h) / w  # 폭 기준이라 원이 찌그러지지 않는다
    d2 = xs[None, :] ** 2 + ys[:, None] ** 2
    a = (glow * np.exp(-d2 / (2 * 0.16**2)))[:, :, None]
    img = img * (1 - a) + np.array(GLOW, float) * a
    a = (line_a * lattice(w, h) * edge_mask(w, h))[:, :, None]
    img = img * (1 - a) + np.array(line, float) * a
    return Image.fromarray(np.clip(img + 0.5, 0, 255).astype(np.uint8), "RGB")


def main():
    out = Path(__file__).parent
    for name, t in THEMES.items():
        for pct, (w, h) in SIZES.items():
            # 쓰인 색이 50가지 남짓이라 64색 팔레트면 손실 없이 RGB 의 3/4 크기
            img = render(w, h, **t).quantize(64, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
            img.save(out / f"{name}-{pct}.png", optimize=True)


if __name__ == "__main__":
    main()

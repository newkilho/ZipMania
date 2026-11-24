"""icon/*.ico 의 48px 이하 프레임 생성(화소 칸에 직접, 안티앨리어스 없음, 비트맵 글꼴), 64px 이상은 원본 프레임 유지

python icon/make_small.py [출력 폴더] [미리보기.png]
출력 폴더를 주지 않으면 icon/ 의 파일을 그 자리에서 고치고 app/icons/icon.ico 도 ZipMania.ico 로 맞춤
"""
import os
import shutil
import sys
from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
SMALL = [16, 20, 24, 32, 40, 48]

TAB = (0x2c, 0xe1, 0xff, 255)
BODY = (0x00, 0xd0, 0xff, 255)
DEEP = (0x00, 0xb8, 0xff, 255)
WHITE = (255, 255, 255, 255)
BLACK = (0, 0, 0, 255)
CLEAR = (0, 0, 0, 0)

# 3x5, 1px 획(16, 20)
FS = {
    '0': ["111", "101", "101", "101", "111"],
    '1': ["01", "11", "01", "01", "01"],
    '2': ["110", "001", "010", "100", "111"],
    '7': ["111", "001", "010", "010", "010"],
    'A': ["010", "101", "111", "101", "101"],
    'B': ["110", "101", "110", "101", "110"],
    'C': ["011", "100", "100", "100", "011"],
    'E': ["111", "100", "110", "100", "111"],
    'G': ["011", "100", "101", "101", "011"],
    'H': ["101", "101", "111", "101", "101"],
    'I': ["1", "1", "1", "1", "1"],
    'L': ["100", "100", "100", "100", "111"],
    'O': ["010", "101", "101", "101", "010"],
    'P': ["110", "101", "110", "100", "100"],
    'R': ["110", "101", "110", "101", "101"],
    'S': ["011", "100", "010", "001", "110"],
    'T': ["111", "010", "010", "010", "010"],
    'X': ["101", "101", "010", "101", "101"],
    'Z': ["111", "001", "010", "100", "111"],
}

# 6x7, 2px 획(24, 32)
FM = {
    '0': ["011110", "110011", "110011", "110011", "110011", "110011", "011110"],
    '1': ["0110", "1110", "0110", "0110", "0110", "0110", "0110"],
    '2': ["011110", "110011", "000011", "000110", "001100", "011000", "111111"],
    '7': ["111111", "000011", "000110", "001100", "001100", "001100", "001100"],
    'A': ["001100", "011110", "110011", "110011", "111111", "110011", "110011"],
    'B': ["111110", "110011", "110011", "111110", "110011", "110011", "111110"],
    'C': ["011110", "110011", "110000", "110000", "110000", "110011", "011110"],
    'E': ["111111", "110000", "110000", "111110", "110000", "110000", "111111"],
    'G': ["011110", "110011", "110000", "110111", "110011", "110011", "011111"],
    'H': ["110011", "110011", "110011", "111111", "110011", "110011", "110011"],
    'I': ["11"] * 7,
    'L': ["110000"] * 6 + ["111111"],
    'O': ["011110", "110011", "110011", "110011", "110011", "110011", "011110"],
    'P': ["111110", "110011", "110011", "111110", "110000", "110000", "110000"],
    'R': ["111110", "110011", "110011", "111110", "111100", "110110", "110011"],
    'S': ["011110", "110011", "110000", "011110", "000011", "110011", "011110"],
    'T': ["111111"] + ["001100"] * 6,
    'X': ["110011", "110011", "011110", "001100", "011110", "110011", "110011"],
    'Z': ["111111", "000011", "000110", "001100", "011000", "110000", "111111"],
}

# 8x11, 2px 획(40, 48)
FL = {
    '0': ["00111100", "01111110", "11100111", "11000011", "11000011", "11000011",
          "11000011", "11000011", "11100111", "01111110", "00111100"],
    '1': ["00110", "01110", "11110", "00110", "00110", "00110", "00110", "00110",
          "00110", "00110", "00110"],
    '2': ["00111100", "01111110", "11000011", "00000011", "00000110", "00001100",
          "00011000", "00110000", "01100000", "11111111", "11111111"],
    '7': ["11111111", "11111111", "00000011", "00000110", "00000110", "00001100",
          "00001100", "00011000", "00011000", "00011000", "00011000"],
    'A': ["00011000", "00111100", "00111100", "01100110", "01100110", "11000011",
          "11111111", "11111111", "11000011", "11000011", "11000011"],
    'B': ["11111100", "11111110", "11000011", "11000011", "11111110", "11111110",
          "11000011", "11000011", "11000011", "11111110", "11111100"],
    'C': ["00111110", "01111111", "11100001", "11000000", "11000000", "11000000",
          "11000000", "11000000", "11100001", "01111111", "00111110"],
    'E': ["11111111", "11111111", "11000000", "11000000", "11111110", "11111110",
          "11000000", "11000000", "11000000", "11111111", "11111111"],
    'G': ["00111110", "01111111", "11100001", "11000000", "11000000", "11001111",
          "11001111", "11000011", "11100011", "01111111", "00111110"],
    'H': ["11000011"] * 4 + ["11111111"] * 2 + ["11000011"] * 5,
    'I': ["11"] * 11,
    'L': ["11000000"] * 9 + ["11111111"] * 2,
    'O': ["00111100", "01111110", "11100111", "11000011", "11000011", "11000011",
          "11000011", "11000011", "11100111", "01111110", "00111100"],
    'P': ["11111100", "11111110", "11000111", "11000011", "11000111", "11111110",
          "11111100", "11000000", "11000000", "11000000", "11000000"],
    'R': ["11111100", "11111110", "11000111", "11000011", "11000111", "11111110",
          "11111100", "11001100", "11000110", "11000011", "11000011"],
    'S': ["00111110", "01111111", "11000001", "11000000", "01111100", "00111110",
          "00000011", "00000011", "10000011", "11111110", "01111100"],
    'T': ["11111111"] * 2 + ["00011000"] * 9,
    'X': ["11000011", "11000011", "01100110", "00111100", "00011000", "00011000",
          "00111100", "01100110", "11000011", "11000011", "11000011"],
    'Z': ["11111111", "11111111", "00000111", "00001110", "00011100", "00111000",
          "01110000", "11100000", "11000000", "11111111", "11111111"],
}


def text(d, word, font, gap, cx, top):
    """word 를 가운데 cx, 위 top 에"""
    w = sum(len(font[c][0]) for c in word) + (len(word) - 1) * gap
    x = cx - w // 2
    for c in word:
        g = font[c]
        for r, row in enumerate(g):
            for col, bit in enumerate(row):
                if bit == '1':
                    d.point((x + col, top + r), fill=WHITE)
        x += len(g[0]) + gap


def zipper(d, n, y, last):
    """흰 선 1px + 위/아래 번갈아 이빨"""
    d.line([0, y, last, y], fill=WHITE)
    if n < 24:
        return
    if n >= 40:
        tw, period = 2, 6
    else:
        tw, period = 1, 3
    for x in range(1, last, period):
        if n >= 40:
            d.rectangle([x, y - 2, x + tw - 1, y - 1], fill=WHITE)
            xb = x + period // 2
            if xb + tw - 1 < last:
                d.rectangle([xb, y + 1, xb + tw - 1, y + 1], fill=WHITE)
        else:
            d.point((x, y - 1), fill=WHITE)
            if x + 1 < last:
                d.point((x + 1, y + 1), fill=WHITE)


def folder(d, im, n, bottom):
    """탭 + 몸통(밝은 윗단) 을 0..bottom 까지, 모서리 깎기"""
    f = n / 256
    px = lambda v: int(round(v * f))
    last = n - 1
    tab_top, body_top, tab_right = px(22), px(54), px(112)
    d.rectangle([0, tab_top, tab_right, body_top], fill=TAB)
    d.rectangle([0, body_top, last, bottom], fill=BODY)
    d.rectangle([0, body_top, last, body_top + max(1, px(24)) - 1], fill=TAB)
    return tab_top, body_top, tab_right


def corners(im, n, pts):
    if n >= 24:
        for p in pts:
            im.putpixel(p, CLEAR)


def draw_label(n, word):
    """파일 연결 아이콘: 폴더 + 지퍼 + 검은 띠에 형식 이름"""
    im = Image.new('RGBA', (n, n), CLEAR)
    d = ImageDraw.Draw(im)
    f = n / 256
    last = n - 1
    if n <= 20:
        font, gap, th = FS, 1, 5
    elif n < 40:
        font, gap, th = FM, 1, 7
    else:
        font, gap, th = FL, 2, 11
    label_top = min(int(round(166 * f)), n - th - 2 if n >= 24 else n - th - 1)
    zip_y = label_top - (2 if n < 40 else 3)

    tab_top, body_top, tab_right = folder(d, im, n, label_top - 1)
    d.rectangle([0, label_top, last, last], fill=BLACK)
    corners(im, n, [(0, tab_top), (tab_right, tab_top), (last, body_top), (0, last), (last, last)])

    zipper(d, n, zip_y, last)
    if n >= 20:
        cx = int(round(176 * f))
        hw = max(1, int(round(22 * f)))
        hh = max(1, int(round(10 * f)))
        d.rectangle([cx - hw, zip_y - hh, cx + hw, zip_y + hh], fill=WHITE)

    text(d, word, font, gap, n // 2, label_top + (n - label_top - th + 1) // 2)
    return im


def draw_app(n):
    """앱 아이콘: 폴더 + 가운데 지퍼 + 손잡이(머리 + 고리)"""
    im = Image.new('RGBA', (n, n), CLEAR)
    d = ImageDraw.Draw(im)
    f = n / 256
    px = lambda v: int(round(v * f))
    last = n - 1
    tab_top, body_top, tab_right = folder(d, im, n, last)
    # 아랫단 조금 진하게
    d.rectangle([0, last - max(1, px(20)) + 1, last, last], fill=DEEP)
    corners(im, n, [(0, tab_top), (tab_right, tab_top), (last, body_top), (0, last), (last, last)])

    zip_y = px(150)
    zipper(d, n, zip_y, last)
    # 손잡이 머리
    cx = px(176)
    hw = max(1, px(20))
    d.rectangle([cx - hw, zip_y - max(1, px(16)), cx + hw, zip_y + max(1, px(8))], fill=WHITE)
    if n >= 24:
        d.point((cx - hw, zip_y - max(1, px(16))), fill=BODY)
        d.point((cx + hw, zip_y - max(1, px(16))), fill=BODY)
    # 고리: 흰 테 + 가운데 구멍
    rw = max(1, px(8))
    top = zip_y + max(1, px(8)) + 1
    bot = min(last - 2, px(206))
    d.rectangle([cx - rw, top, cx + rw, bot], fill=WHITE)
    if n >= 32:
        d.rectangle([cx - rw + 2 if rw >= 3 else cx, top + 1, cx + rw - 2 if rw >= 3 else cx, bot - 2], fill=DEEP)
    return im


def label_of(stem):
    return None if stem.lower() == 'zipmania' else stem.upper()[:3]


def build(src, dst):
    stem = os.path.splitext(os.path.basename(src))[0]
    word = label_of(stem)
    o = Image.open(src)
    bigs = sorted(s for s in o.info['sizes'] if s[0] > 48)
    frames = {}
    for s in bigs:
        o = Image.open(src)
        o.size = s
        frames[s[0]] = o.copy().convert('RGBA')
    for n in SMALL:
        frames[n] = draw_app(n) if word is None else draw_label(n, word)
    sizes = sorted(frames)
    top = frames[sizes[-1]]
    top.save(dst, format='ICO', sizes=[(n, n) for n in sizes], append_images=[frames[n] for n in sizes[:-1]])
    return [frames[n] for n in SMALL]


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else None
    preview = sys.argv[2] if len(sys.argv) > 2 else None
    names = sorted(p for p in os.listdir(HERE) if p.lower().endswith('.ico'))
    rows = []
    for name in names:
        src = os.path.join(HERE, name)
        if out:
            os.makedirs(out, exist_ok=True)
            dst = os.path.join(out, name)
        else:
            tmp = src + '.new'
            dst = tmp
        rows.append(build(src, dst))
        if not out:
            os.replace(tmp, src)
    if not out:
        shutil.copyfile(os.path.join(HERE, 'ZipMania.ico'),
                        os.path.join(HERE, '..', 'app', 'icons', 'icon.ico'))
    if preview:
        k = 4
        W = sum(n * k + 8 for n in SMALL)
        H = len(rows) * (48 * k + 8)
        sheet = Image.new('RGBA', (W, H), (255, 255, 255, 255))
        for r, frames in enumerate(rows):
            x = 0
            for n, im in zip(SMALL, frames):
                b = im.resize((n * k, n * k), Image.NEAREST)
                sheet.paste(b, (x, r * (48 * k + 8)), b)
                x += n * k + 8
        sheet.save(preview)


main()

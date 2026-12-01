"""生成 InkBase 应用图标（纯 Pillow，无 SVG 渲染依赖）。

方案：
  LK L+K 组合 —— L 的竖线与 K 的主干重合，K 的分叉化作知识树（当前默认）
  A  知识树   —— 米白纸页上长出知识树
  B  墨水瓶   —— 墨水滴入瓶中，瓶内是墨水
  C  开卷落墨 —— 一滴墨落进翻开的书页
  D  卡片堆叠 —— 层叠的笔记卡片

用法：python assets/generate_icons.py
换方案：把下面的 DEFAULT 改成 "A"/"B"/"C"/"D" 再跑一次即可。
"""

from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
S = 512
SCALE = S / 116.0
DEFAULT = "LK"


def q(*xs):
    return tuple(int(round(x * SCALE)) for x in xs)


def col(hexstr):
    h = hexstr.lstrip("#")
    return tuple(int(h[i : i + 2], 16) for i in (0, 2, 4))


BG = col("#1E3A5F")
PAPER = col("#F3EFE4")
PAPER2 = col("#DED7C5")
FOLD = col("#D6CFBC")
INK = col("#2A4A76")
TEAL = col("#2E9E7B")
TEAL2 = col("#4FBFA0")
AMBER = col("#D9922F")
DARK = col("#16283F")
MID = col("#2F5480")


def base():
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle(q(0, 0, 116, 116), radius=int(26 * SCALE), fill=BG)
    return im, d


def line(d, pts, fill=INK, width=2.6):
    d.line([q(*p) for p in pts], fill=fill, width=max(2, int(width * SCALE)), joint="curve")


def stroke(d, pts, fill, width):
    """带圆头端点的粗笔画"""
    w = max(2, int(width * SCALE))
    d.line([q(*p) for p in pts], fill=fill, width=w, joint="curve")
    r = w / 2.0
    for x, y in (pts[0], pts[-1]):
        cx, cy = q(x, y)
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=fill)


def dot(d, x, y, r, fill):
    d.ellipse([q(x - r, y - r), q(x + r, y + r)], fill=fill)


def icon_a():
    im, d = base()
    d.rounded_rectangle(q(32, 40, 84, 106), radius=int(5 * SCALE), fill=PAPER)
    d.polygon([q(79, 40), q(84, 40), q(84, 45)], fill=FOLD)
    line(d, [(58, 98), (58, 70)])
    line(d, [(58, 82), (44, 70)])
    line(d, [(58, 82), (72, 70)])
    line(d, [(44, 70), (38, 60)])
    line(d, [(72, 70), (78, 60)])
    dot(d, 58, 70, 4.5, INK)
    dot(d, 44, 70, 3.8, TEAL)
    dot(d, 72, 70, 3.8, TEAL)
    dot(d, 38, 60, 3.2, AMBER)
    dot(d, 78, 60, 3.2, AMBER)
    dot(d, 58, 96, 3.2, INK)
    return im


def icon_b():
    im, d = base()
    d.ellipse([q(49, 38), q(67, 56)], fill=TEAL2)
    d.polygon([q(58, 24), q(67, 46), q(49, 46)], fill=TEAL2)
    d.rounded_rectangle(q(46, 54, 70, 65), radius=int(4 * SCALE), fill=AMBER)
    d.rectangle(q(51, 65, 65, 75), fill=PAPER)
    d.rounded_rectangle(q(35, 74, 81, 112), radius=int(10 * SCALE), fill=PAPER)
    d.rounded_rectangle(q(36, 92, 80, 112), radius=int(10 * SCALE), fill=TEAL2)
    line(d, [(36, 92), (80, 92)], TEAL, 2.4)
    return im


def icon_c():
    im, d = base()
    d.ellipse([q(48, 39), q(68, 59)], fill=TEAL2)
    d.polygon([q(58, 28), q(68, 49), q(48, 49)], fill=TEAL2)
    line(d, [(58, 66), (58, 74)], TEAL2)
    d.polygon([q(58, 82), q(31, 74), q(31, 104), q(58, 112)], fill=PAPER)
    d.polygon([q(58, 82), q(85, 74), q(85, 104), q(58, 112)], fill=PAPER2)
    line(d, [(58, 82), (58, 112)], INK, 2.2)
    return im


def icon_d():
    im, d = base()
    d.rounded_rectangle(q(26, 70, 74, 110), radius=int(8 * SCALE), fill=DARK)
    d.rounded_rectangle(q(31, 64, 79, 104), radius=int(8 * SCALE), fill=MID)
    d.rounded_rectangle(q(36, 58, 84, 98), radius=int(8 * SCALE), fill=PAPER)
    for y, x2 in ((70, 76), (78, 76), (86, 64)):
        line(d, [(44, y), (x2, y)], INK, 2.4)
    d.ellipse([q(52, 34), q(68, 50)], fill=AMBER)
    d.polygon([q(60, 24), q(68, 43), q(52, 43)], fill=AMBER)
    return im


def icon_lk():
    """L 的竖线与 K 的主干重合；K 的两条斜臂画成知识树的枝杈。"""
    im, d = base()
    stroke(d, [(32, 26), (32, 94)], PAPER, 6.0)      # L 竖 = K 主干
    stroke(d, [(32, 94), (78, 94)], PAPER, 6.0)      # L 底横
    stroke(d, [(35, 60), (74, 30)], PAPER, 5.5)      # K 上臂 = 树枝
    stroke(d, [(35, 60), (70, 84)], PAPER, 5.5)      # K 下臂 = 树枝
    dot(d, 32, 60, 4.2, TEAL2)                       # 分叉根节点
    dot(d, 55, 43, 3.2, TEAL2)                       # 上枝节点
    dot(d, 74, 30, 4.6, TEAL2)                       # 上枝末梢
    dot(d, 53, 73, 3.2, AMBER)                       # 下枝节点
    dot(d, 70, 84, 4.6, AMBER)                       # 下枝末梢
    return im


ICONS = {"LK": icon_lk, "A": icon_a, "B": icon_b, "C": icon_c, "D": icon_d}


def main():
    for key, fn in ICONS.items():
        fn().save(HERE / f"preview-{key}.png")

    icon = ICONS[DEFAULT]()
    icon.save(HERE / "icon.png")
    for size in (16, 32, 48, 64, 128, 256):
        icon.resize((size, size), Image.Resampling.LANCZOS).save(
            HERE / f"icon-{size}.png"
        )
    icon.save(
        HERE / "icon.ico",
        format="ICO",
        sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"图标已生成，默认方案 {DEFAULT}：{HERE}")


if __name__ == "__main__":
    main()

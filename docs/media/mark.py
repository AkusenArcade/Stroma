# Writes the Stroma mark, icon and logo (docs/media/README.md): python3 mark.py <dir>
#
# Bioma's capsule (the same 10.8 x 18.8, radius 5.4, on the 24 grid) holding
# one membrane folded twice from wall to wall, as the lamellae lie in a
# chloroplast's stroma: three layers, one line, an S.
import sys

OUT = sys.argv[1] if len(sys.argv) > 1 else "."
# The fold's ends (just inside the walls, so its caps do not show past
# them), the middle, the fold's radius, and how far its turns'
# centres are either side of the middle.
LEFT, RIGHT, C, R, TURN = 6.85, 17.15, 12.0, 2.3, 0.3
GRAD = ('<linearGradient id="p" gradientUnits="userSpaceOnUse" x1="9.5" y1="2.6" x2="14.5" y2="21.4">'
        '<stop offset="0" stop-color="#dbf4a7"/><stop offset="1" stop-color="#94bc41"/></linearGradient>')
GROUND = "#12160f"


def n(v):
    return f"{v:.2f}".rstrip("0").rstrip(".")


FOLD = (f"M{n(RIGHT)} {n(C - 2 * R)}H{n(C - TURN)}A{n(R)} {n(R)} 0 0 0 {n(C - TURN)} {n(C)}"
        f"H{n(C + TURN)}A{n(R)} {n(R)} 0 0 1 {n(C + TURN)} {n(C + 2 * R)}H{n(LEFT)}")


def mark(stroke):
    return (f'<g fill="none" stroke="{stroke}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">'
            f'<rect x="6.6" y="2.6" width="10.8" height="18.8" rx="5.4"/><path d="{FOLD}"/></g>')


def placed(scale, cx, cy):
    return f'<g transform="translate({n(cx - 12 * scale)} {n(cy - 12 * scale)}) scale({n(scale)})">{mark("url(#p)")}</g>'


def write(name, size, body):
    open(f"{OUT}/{name}", "w").write(f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}">{body}</svg>\n')


BACK = f'<defs>{GRAD}</defs><rect width="1024" height="1024" fill="{GROUND}"/>'
write("stroma-mark.svg", 24, mark("currentColor"))
write("stroma-icon.svg", 1024, BACK + placed(1024 / 24 * 0.82, 512, 512))
write("logo.svg", 1024, BACK + placed(21.5, 512, 400)
      + '<text x="512" y="752" text-anchor="middle" font-family="Orbitron" font-size="104" letter-spacing="6" fill="#ffffff">STROMA</text>'
      + '<text x="512" y="842" text-anchor="middle" font-family="Spectral" font-size="66" fill="#c9e89a">A Living Compositor</text>')

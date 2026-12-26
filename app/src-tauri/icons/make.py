"""Draws the app and tray icons and the picture of the installer: a replay ring that is also a C,
with a play mark inside."""
import math
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
S = 1024  # drawn large, then scaled down for smooth edges


def mark(colour, inner, thick, radius, play, tile=None):
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    if tile:
        d.rounded_rectangle((0, 0, S - 1, S - 1), S * 0.225, fill=tile)
    c = S / 2
    box = (c - radius, c - radius, c + radius, c + radius)
    a, b = 42, 318  # the opening of the C
    d.arc(box, a, b, fill=colour, width=int(thick))
    for angle in (a, b):  # round ends
        r = radius - thick / 2
        x, y = c + r * math.cos(math.radians(angle)), c + r * math.sin(math.radians(angle))
        d.ellipse((x - thick / 2, y - thick / 2, x + thick / 2, y + thick / 2), fill=colour)
    x, h = c + play * 0.12, play
    pts = [(x - h * 0.52, c - h * 0.62), (x - h * 0.52, c + h * 0.62), (x + h * 0.62, c)]
    d.polygon(pts, fill=inner)
    d.line(pts + pts[:2], fill=inner, width=int(h * 0.22), joint="curve")
    return im


GREEN, RED, GREY, WHITE, DARK = "#3DD68C", "#F2555A", "#8E949B", "#F4F5F6", "#121315"
app = mark(GREEN, WHITE, 104, 318, 190, DARK)
small = mark(GREEN, WHITE, 132, 372, 230, DARK)  # bolder, for 16 to 32 pixels
sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
frames = [(small if s <= 32 else app).resize((s, s), Image.LANCZOS) for s in sizes]
frames[-1].save(HERE / "icon.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
app.resize((512, 512), Image.LANCZOS).save(HERE / "icon.png")
for name, colour in {"idle": GREY, "ready": GREEN, "recording": RED}.items():
    mark(colour, colour, 150, 470, 270).resize((32, 32), Image.LANCZOS).save(HERE / f"tray-{name}.png")
side = Image.new("RGB", (164 * 4, 314 * 4), DARK)
logo = mark(GREEN, WHITE, 104, 318, 190).resize((440, 440), Image.LANCZOS)
side.paste(logo, ((side.width - 440) // 2, (side.height - 440) // 2), logo)
side.resize((164, 314), Image.LANCZOS).save(HERE.parent / "installer" / "sidebar.bmp")

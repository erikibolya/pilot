"""Vygeneruje installer/pilot.ico (tmavý čtverec, bílé P, oranžová tečka)."""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "installer" / "pilot.ico"
SIZES = [16, 24, 32, 48, 64, 128, 256]


def draw_icon(size: int) -> Image.Image:
    scale = 4
    big = size * scale
    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    r = int(big * 0.22)
    d.rounded_rectangle([0, 0, big - 1, big - 1], radius=r, fill=(22, 25, 32, 255))
    # subtle border
    d.rounded_rectangle([int(big * 0.03), int(big * 0.03), big - 1 - int(big * 0.03), big - 1 - int(big * 0.03)],
                        radius=int(r * 0.85), outline=(76, 86, 108, 255), width=max(1, int(big * 0.025)))
    # amber accent dot
    dot_r = int(big * 0.08)
    dot_cx = int(big * 0.78)
    dot_cy = int(big * 0.26)
    d.ellipse([dot_cx - dot_r, dot_cy - dot_r, dot_cx + dot_r, dot_cy + dot_r], fill=(255, 176, 32, 255))
    # letter P
    font_size = int(big * 0.62)
    font = None
    for candidate in (
        r"C:\Windows\Fonts\segoeuib.ttf",
        r"C:\Windows\Fonts\arialbd.ttf",
        r"C:\Windows\Fonts\seguiemj.ttf",
    ):
        try:
            font = ImageFont.truetype(candidate, font_size)
            break
        except Exception:
            continue
    if font is None:
        font = ImageFont.load_default()
    bbox = d.textbbox((0, 0), "P", font=font)
    w = bbox[2] - bbox[0]
    h = bbox[3] - bbox[1]
    x = (big - w) // 2 - bbox[0] - int(big * 0.03)
    y = (big - h) // 2 - bbox[1]
    d.text((x, y), "P", font=font, fill=(245, 247, 250, 255))
    return img.resize((size, size), Image.LANCZOS)


def main() -> None:
    OUT.parent.mkdir(parents=True, exist_ok=True)
    images = [draw_icon(s) for s in SIZES]
    largest = images[-1]
    largest.save(OUT, format="ICO", sizes=[(s, s) for s in SIZES], append_images=list(reversed(images[:-1])))
    print(f"icon: {OUT} ({OUT.stat().st_size} B)")


if __name__ == "__main__":
    main()

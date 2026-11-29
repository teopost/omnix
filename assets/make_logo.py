"""Genera il logo di Omnix: icona Windows multi-dimensione e immagini BGRA per l'interfaccia.

Uso:  python assets/make_logo.py
Produce in assets/: omnix.ico, logo64/128/256.bgra, logo-preview.png
"""
import math
import os

from PIL import Image, ImageDraw, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
S = 1024  # disegno in alta risoluzione, poi ridimensionato


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def logo(size=S):
    # Sfondo: quadrato arrotondato con sfumatura diagonale blu -> viola.
    c0, c1 = (0x2F, 0x86, 0xFF), (0x7A, 0x3C, 0xFF)
    grad = Image.new("RGB", (size, size))
    px = grad.load()
    for y in range(size):
        for x in range(size):
            t = (x + y) / (2 * size - 2)
            px[x, y] = lerp(c0, c1, t)
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, size - 1, size - 1), radius=int(size * 0.235), fill=255)
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)

    # Riflesso morbido in alto.
    gloss = Image.new("L", (size, size), 0)
    ImageDraw.Draw(gloss).ellipse((-size * 0.25, -size * 0.75, size * 1.25, size * 0.42), fill=34)
    gloss = gloss.filter(ImageFilter.GaussianBlur(size * 0.04))
    white = Image.new("RGBA", (size, size), (255, 255, 255, 0))
    white.putalpha(Image.composite(gloss, Image.new("L", (size, size), 0), mask))
    img = Image.alpha_composite(img, white)

    # Anello "O" con uno spazio in alto a destra occupato da un nodo: la connessione.
    d = ImageDraw.Draw(img)
    cx = cy = size / 2
    r = size * 0.265
    w = size * 0.112
    gap_center = -45.0  # gradi, 0 = ore 3, senso orario come PIL
    gap = 72.0
    start, end = gap_center + gap / 2, gap_center - gap / 2 + 360
    box = (cx - r - w / 2, cy - r - w / 2, cx + r + w / 2, cy + r + w / 2)
    ring = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    rd = ImageDraw.Draw(ring)
    rd.arc(box, start=start, end=end, fill=(255, 255, 255, 255), width=int(w))
    for a in (start, end):  # estremità arrotondate
        x, y = cx + r * math.cos(math.radians(a)), cy + r * math.sin(math.radians(a))
        rd.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=(255, 255, 255, 255))
    # Nodo nello spazio dell'anello.
    nr = w * 0.62
    nx, ny = cx + r * math.cos(math.radians(gap_center)), cy + r * math.sin(math.radians(gap_center))
    rd.ellipse((nx - nr, ny - nr, nx + nr, ny + nr), fill=(255, 255, 255, 255))
    # Ombra leggera sotto l'anello.
    shadow = ring.split()[3].filter(ImageFilter.GaussianBlur(size * 0.018))
    sh = Image.new("RGBA", (size, size), (20, 10, 60, 0))
    sh.putalpha(shadow.point(lambda v: v * 0.35))
    sh = sh.transform(sh.size, Image.AFFINE, (1, 0, 0, 0, 1, -size * 0.012))
    img = Image.alpha_composite(img, sh)
    img = Image.alpha_composite(img, ring)
    return img


def bgra_premultiplied(im):
    out = bytearray()
    for r, g, b, a in zip(*[iter(im.convert("RGBA").tobytes())] * 4):
        out += bytes((b * a // 255, g * a // 255, r * a // 255, a))
    return bytes(out)


def main():
    big = logo()
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    icons = [big.resize((s, s), Image.LANCZOS) for s in sizes]
    icons[-1].save(os.path.join(HERE, "omnix.ico"), sizes=[(s, s) for s in sizes], append_images=icons[:-1])
    for s in (64, 128, 256):
        with open(os.path.join(HERE, f"logo{s}.bgra"), "wb") as f:
            f.write(bgra_premultiplied(big.resize((s, s), Image.LANCZOS)))
    # Anteprima: varie dimensioni su sfondo chiaro e scuro.
    prev = Image.new("RGBA", (760, 300), (245, 245, 247, 255))
    ImageDraw.Draw(prev).rectangle((0, 150, 760, 300), fill=(24, 24, 28, 255))
    x = 16
    for s in (256 // 2, 64, 48, 32, 24, 16):
        im = big.resize((s, s), Image.LANCZOS)
        prev.alpha_composite(im, (x, 75 - s // 2))
        prev.alpha_composite(im, (x, 225 - s // 2))
        x += s + 24
    prev.save(os.path.join(HERE, "logo-preview.png"))
    print("ok")


if __name__ == "__main__":
    main()

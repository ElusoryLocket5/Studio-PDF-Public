"""Crea i due documenti sintetici del piano. I file esistenti sono protetti."""
from io import BytesIO
from pathlib import Path

import reportlab
from PIL import Image, ImageDraw
from reportlab.lib.colors import HexColor, white
from reportlab.lib.utils import ImageReader
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen.canvas import Canvas

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "output" / "pdf"
NAVY, TEAL, MUTE = "#16304A", "#007068", "#405D72"
W, H = 620, 480
pdfmetrics.registerFont(TTFont("Vera", str(Path(reportlab.__file__).parent / "fonts/Vera.ttf")))


def line(c, x, y, text, size=12, font="Helvetica", color=NAVY):
    c.setFillColor(HexColor(color))
    c.setFont(font, size)
    c.drawString(x, y, text)


def head(c, tag, title, page):
    c.setFillColor(HexColor(TEAL))
    c.rect(42, 430, 17, 7, fill=1, stroke=0)
    line(c, 67, 430, tag, 10, "Helvetica-Bold", TEAL)
    line(c, 42, 388, title, 28, "Helvetica-Bold")
    c.setStrokeColor(HexColor("#CAD9DE"))
    c.line(42, 58, 578, 58)
    line(c, 42, 34, "Studio PDF    /    Documenti di prova", 10, color=MUTE)
    line(c, 545, 34, page, 10, "Helvetica-Bold", TEAL)


def source(c):
    head(c, "A    /    ORIGINE", "Elementi da trasferire", "1 / 1")
    line(c, 42, 338, "Il percorso parte dal centro storico e segue il fiume.", 17)
    line(c, 42, 307, "Città di Forlì", 16, "Vera", TEAL)
    # Distinct raster, vector and text objects, all within (40, 138, 560, 270).
    bitmap = Image.new("RGB", (432, 256), "#B9E6EC")
    pen = ImageDraw.Draw(bitmap)
    pen.ellipse((262, 25, 350, 113), fill="#F8AE49")
    pen.polygon([(0, 170), (135, 47), (326, 234), (0, 256)], fill="#277674")
    pen.polygon([(0, 223), (155, 163), (250, 189), (432, 118), (432, 256), (0, 256)], fill=NAVY)
    c.drawImage(ImageReader(bitmap), 42, 139, 216, 128)
    c.setStrokeColor(HexColor(TEAL))
    c.setLineWidth(4)
    route = c.beginPath()
    route.moveTo(300, 163)
    route.curveTo(375, 262, 412, 110, 510, 198)
    c.drawPath(route)
    c.setFillColor(HexColor("#EC9344"))
    for x, y in ((300, 163), (510, 198)):
        c.circle(x, y, 7, fill=1, stroke=0)
    line(c, 290, 235, "Percorso fluviale", 18, "Helvetica-Bold")
    line(c, 42, 93, "Controllo esterno alla selezione", 11, color=MUTE)
    line(c, 458, 93, "SENTINELLA-47", 12, "Helvetica-Bold")
    c.showPage()


def destination(c):
    head(c, "B    /    DESTINAZIONE", "Scheda di viaggio", "1 / 2")
    line(c, 42, 344, "Roma", 21)
    line(c, 42, 308, "Spazio per gli elementi del documento A", 11, color=MUTE)
    c.setStrokeColor(HexColor("#95B5C1"))
    c.setDash(4, 4)
    c.rect(40, 130, 536, 150)
    c.setDash()
    line(c, 42, 87, "Riferimento", 12, "Helvetica-Bold")
    c.acroForm.textfield(name="codice", value="IT-042", x=127, y=78, width=145, height=26,
                         fillColor=white, borderColor=HexColor("#95B5C1"), textColor=HexColor(NAVY),
                         borderWidth=1, fontName="Helvetica", fontSize=13)
    c.textAnnotation("Nota di controllo B", Rect=(542, 84, 562, 104), name="nota_b")
    c.showPage()
    c.setPageRotation(90)
    c.translate(H, 0)
    c.rotate(90)
    head(c, "B    /    ROTAZIONE 90°", "Verifica dell’orientamento", "2 / 2")
    line(c, 42, 337, "Roma", 21, "Vera")
    line(c, 42, 308, "Testo con caratteri incorporati parzialmente e area per il ritaglio", 11, color=MUTE)
    c.setStrokeColor(HexColor("#95B5C1"))
    c.setDash(4, 4)
    c.rect(40, 92, 536, 187)
    c.showPage()


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    for name, draw in [("A-origine", source), ("B-destinazione", destination)]:
        buf = BytesIO()
        canvas = Canvas(buf, pagesize=(W, H), invariant=1, pageCompression=1)
        canvas.setTitle(name)
        canvas.setAuthor("Studio PDF")
        draw(canvas)
        canvas.save()
        path = OUT / (name + ".pdf")
        if path.exists() and path.read_bytes() == buf.getvalue():
            print("Invariato", path)
            continue
        with path.open("xb") as file:
            file.write(buf.getvalue())
        print("Creato", path)

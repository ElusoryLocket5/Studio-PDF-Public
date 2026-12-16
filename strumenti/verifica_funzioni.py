"""Controlli indipendenti sugli esempi di PDF e sulle tre esportazioni."""
from pathlib import Path
import sys
from zipfile import ZipFile
from xml.etree import ElementTree

from docx import Document
from pptx import Presentation
from openpyxl import load_workbook
from pypdf import PdfReader


def check(ok, detail):
    if not ok:
        raise ValueError(detail)


def verify(path):
    pdf = PdfReader(path, strict=True)
    check(len(pdf.pages) == 2 and pdf.pages[1].rotation == 90, "Pagine o rotazione")
    fields = {k: v["/V"] for k, v in pdf.get_fields().items()}
    check(fields == {"codice": "IT-123", "luogo": "Forlì", "visto": "/Yes"}, "Valori AcroForm")
    annotations = [a.get_object() for a in pdf.pages[0]["/Annots"]]
    widgets = {a["/T"]: a["/V"] for a in annotations if a["/Subtype"] == "/Widget"}
    check(widgets == fields, "Widget diversi dai campi")
    check(any(a.get("/Contents") == "Nuova nota" for a in annotations), "Nota")
    check({"/Highlight", "/Circle", "/Ink"} <= {a["/Subtype"] for a in annotations}, "Annotazioni")
    print("PDF con tre campi, due note, evidenziazione, ovale e tratto verificato")
    for suffix in [".docx", ".xlsx", ".pptx"]:
        with ZipFile(path.with_suffix(suffix)) as z:
            check(z.testzip() is None, f"Archivio {suffix}")
            for name in z.namelist():
                if name.endswith((".xml", ".rels")):
                    ElementTree.fromstring(z.read(name))
    word = Document(path.with_suffix(".docx"))
    paragraphs = [p.text for p in word.paragraphs if p.text.strip()]
    check("Città di Forlì" in "\n".join(paragraphs), "Accenti Word")
    excel = load_workbook(path.with_suffix(".xlsx"), read_only=True)
    rows = list(excel.active.values)
    check(rows[0] == ("Pagina", "Testo") and {r[0] for r in rows[1:]} == {1, 2}, "Pagine Excel")
    check([r[1] for r in rows[1:]] == paragraphs, "Righe Word ed Excel")
    excel.close()
    slides = Presentation(path.with_suffix(".pptx"))
    check(len(slides.slides) == 2, "Numero di diapositive")
    for slide in slides.slides:
        check(len(slide.shapes) == 1 and slide.shapes[0].image.ext == "png", "Immagine")
    print(f"DOCX e XLSX con {len(paragraphs)} righe concordi, PPTX con due immagini di pagina")


if __name__ == "__main__":
    verify(Path(sys.argv[1]))

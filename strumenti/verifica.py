"""Confronto ripetibile dei campioni A, B, C e di un risultato Rust (anche alternativo)."""
import argparse
from collections import Counter
from hashlib import sha256
from pathlib import Path

import pypdfium2 as pdfium
from pypdf import PdfReader

ROOT = Path(__file__).resolve().parents[1] / "output" / "pdf"
HASHES = {
    "A-origine.pdf": "da3b524b220eba87fbf5dfaab2ae5c86e5de88bac6450ecfaeeb878978046ffb",
    "B-destinazione.pdf": "6c1f8bbfd0baa69d04d34ec62464798ac1cfe47a3523eabb4daa9f5d3d5387df",
    "C-riferimento-Windows.pdf": "8c0b0dafa56da9e871918049466e86e0243371e89c45ac23ec1f0b4c153b8ba6",
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def verify_document(path, original):
    reader = PdfReader(path, strict=True)
    check(len(reader.pages) == 2, f"{path}: numero di pagine")
    first, second = reader.pages
    check((first.rotation, second.rotation) == (0, 90), f"{path}: orientamento")
    check(all(a.mediabox == b.mediabox for a, b in zip(reader.pages, original.pages)),
          f"{path}: dimensioni delle pagine")
    check(second.extract_text() == original.pages[1].extract_text(), f"{path}: testo della seconda pagina")
    text = first.extract_text()
    expected = original.pages[0].extract_text().replace("Roma", "Città di Forlì") + "\nPercorso fluviale"
    check(Counter(text.split()) == Counter(expected.split()), f"{path}: parole diverse in pagina 1")
    check("Città di Forlì" in text and "Percorso fluviale" in text, f"{path}: accenti o titolo")
    fields = reader.get_fields()
    check(set(fields) == {"codice"} and fields["codice"]["/V"] == "IT-042", f"{path}: campo")
    annotations = {a.get_object()["/Subtype"]: a.get_object() for a in first["/Annots"]}
    check(len(first["/Annots"]) == 2 and annotations["/Text"]["/Contents"] == "Nota di controllo B",
          f"{path}: nota o numero di annotazioni")
    check(annotations["/Widget"]["/V"] == "IT-042", f"{path}: valore del widget")
    # Cerca anche nei flussi decodificati di questi campioni, inclusi quelli non visualizzati.
    for index in reader.xref.get(0, {}):
        if not index:
            continue
        obj = reader.get_object(index)
        if hasattr(obj, "get_data"):
            check(b"SENTINELLA-47" not in obj.get_data(), f"{path}: testo esterno nel flusso {index}")
    print(f"{path.name}: testo, seconda pagina, nota, campo e parola di controllo verificati")
    with pdfium.PdfDocument(path) as doc:
        page = doc[0]
        return [(obj.type, obj.get_bounds()) for obj in page.get_objects(max_depth=1)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("risultato", type=Path, nargs="?", default=ROOT / "D-risultato-Rust.pdf")
    args = parser.parse_args()
    for name, digest in HASHES.items():
        check(sha256((ROOT / name).read_bytes()).hexdigest() == digest, f"Campione alterato: {name}")
    original = PdfReader(ROOT / "B-destinazione.pdf")
    reference = verify_document(ROOT / "C-riferimento-Windows.pdf", original)
    result = verify_document(args.risultato, original)
    check(len(reference) == len(result) == 15, "Numero di oggetti diverso da 15")
    # La sequenza dei flussi cambia. Confronta per tipo e posizione, a corrispondenza univoca.
    remaining = result.copy()
    errors = []
    for kind, rect in reference:
        matches = [(max(abs(x - y) for x, y in zip(rect, box)), i)
                   for i, (other, box) in enumerate(remaining) if kind == other]
        check(matches, f"Oggetto mancante per il tipo {kind}")
        delta, index = min(matches)
        check(delta <= 0.02, f"Scarto di {delta:.4f} pt per {rect}")
        remaining.pop(index)
        errors.append(delta)
    print(f"15 oggetti abbinati. Scarto massimo sui bordi: {max(errors):.5f} pt")
    print("Ordine dei tipi nel flusso:", "uguale" if [o[0] for o in reference] == [o[0] for o in result]
          else "diverso, controllare le sovrapposizioni")


if __name__ == "__main__":
    main()

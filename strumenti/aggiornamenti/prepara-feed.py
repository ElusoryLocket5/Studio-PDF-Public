#!/usr/bin/env python3
"""Prepare/sign a public GitHub appcast without publishing anything.

The release asset must be published before clients can download it. No GitHub
token or credential is used. The existing private Ed25519 signing key stays in
the builder's Keychain and is accessed only by Sparkle's official signing tool,
after the exact stable-signed app/ZIP and public channel have been validated.
"""
import argparse
import base64
import email.utils
import pathlib
import plistlib
import os
import re
import stat
import subprocess
import xml.etree.ElementTree as ET
import zipfile

SPARKLE = "http://www.andymatuschak.org/xml-namespaces/sparkle"
PUBLIC_REPOSITORY = "ElusoryLocket5/Studio-PDF-Public"
PUBLIC_FEED = "https://raw.githubusercontent.com/" + PUBLIC_REPOSITORY + "/main/updates/appcast.xml"
ACCOUNT = "local.studiopdf.updates.ed25519"
ET.register_namespace("sparkle", SPARKLE)


def public_release_url(repository, tag, archive_name, info):
    if repository != PUBLIC_REPOSITORY:
        raise ValueError("Il repository pubblico deve essere esattamente " + PUBLIC_REPOSITORY + ".")
    release = re.fullmatch(r"v((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))(?:-rc\.([1-9][0-9]*))?", tag or "")
    if not release or len(tag) > 80 or release.group(1) != info.get("CFBundleShortVersionString"):
        raise ValueError("Il tag deve essere vVERSIONE o vVERSIONE-rc.N e corrispondere alla versione dell’app.")
    if not re.fullmatch(r"Studio-PDF-[A-Za-z0-9][A-Za-z0-9._-]{0,170}\.zip", archive_name) or ".." in archive_name:
        raise ValueError("L’asset deve avere nome ASCII Studio-PDF-*.zip, senza spazi o codifica URL.")
    if info.get("StudioPDFUpdateChannel") != "public" or info.get("SUFeedURL") != PUBLIC_FEED:
        raise ValueError("Il pacchetto deve dichiarare il canale pubblico e il feed HTTPS previsto.")
    for key in ("SURequireSignedFeed", "SUVerifyUpdateBeforeExtraction", "SURequireFeedBundleIdentifier"):
        if info.get(key) is not True:
            raise ValueError("Il canale pubblico richiede " + key + " attivo.")
    if type(info.get("SUSignedFeedFailureExpirationInterval")) is not int or info["SUSignedFeedFailureExpirationInterval"] != 0:
        raise ValueError("Il feed firmato non deve avere un fallback temporale non firmato.")
    # Every component is a validated ASCII literal. No userinfo, query, port,
    # fragment, percent-encoding, credentials or arbitrary host can be inserted.
    return f"https://github.com/{repository}/releases/download/{tag}/{archive_name}"


def verify_release_app(archive_path, app_path, info):
    """Verify the exact ZIP against a separately verified, stably signed app.

    No archive extraction, credential queries or signing happen in this gate.
    The private update signer is called only after this check succeeds.
    """
    if app_path is None:
        raise ValueError("Indica --app con il pacchetto firmato e verificato; la firma ad hoc è solo per --sviluppo.")
    app = app_path.resolve(strict=True)
    if app.name != "Studio PDF.app" or not app.is_dir() or app_path.is_symlink():
        raise ValueError("Il pacchetto di riferimento deve essere Studio PDF.app, senza collegamenti simbolici.")
    metadata = (app / "Contents/Info.plist").read_bytes()
    if plistlib.loads(metadata) != info:
        raise ValueError("Info.plist nello ZIP e nel pacchetto verificato sono diversi.")
    if info.get("StudioPDFUpdateChannel") == "public" and (
        any(key.startswith("StudioPDFCredentialBroker") for key in info)
        or (app / "Contents/Resources/UpdateAccess").exists()
        or (app / "Contents/Resources/UpdateAccess").is_symlink()
    ):
        raise ValueError("La release pubblica non deve contenere il componente di accesso privato.")
    sha1 = info.get("StudioPDFSigningCertificateSHA1", "")
    sha256 = info.get("StudioPDFSigningCertificateSHA256", "")
    if not isinstance(sha1, str) or not re.fullmatch(r"[0-9A-Fa-f]{40}", sha1) or not isinstance(sha256, str) or not re.fullmatch(r"[0-9A-Fa-f]{64}", sha256):
        raise ValueError("Manca l’identità permanente del certificato. Ricompila in modalità --distribuzione.")
    requirement = f'identifier "local.studiopdf.pilot" and certificate leaf = H"{sha1}"'
    subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", "--all-architectures", "-R", "=" + requirement, str(app)], check=True, capture_output=True)
    designated = subprocess.run(["/usr/bin/codesign", "-d", "-r-", str(app)], check=True, capture_output=True, text=True)
    actual = designated.stdout + designated.stderr
    if "cdhash" in actual.lower() or "certificate leaf" not in actual or re.search(r"\bor\b", actual):
        raise ValueError("Il requisito della firma deve mantenere certificato e identificatore fra le versioni.")
    expected = {}
    for folder, directories, filenames in os.walk(app, followlinks=False):
        for name in list(directories) + filenames:
            path = pathlib.Path(folder) / name
            relative = path.relative_to(app).as_posix()
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode):
                expected[relative] = ("link", os.readlink(path).encode("utf-8"), stat.S_IMODE(mode))
            elif stat.S_ISREG(mode):
                expected[relative] = ("file", path.read_bytes(), stat.S_IMODE(mode))
            elif stat.S_ISDIR(mode):
                expected[relative] = ("directory", b"", stat.S_IMODE(mode))
            else:
                raise ValueError("Il pacchetto contiene un tipo di file non distribuibile.")
    found = {}
    with zipfile.ZipFile(archive_path) as archive:
        for item in archive.infolist():
            path = pathlib.PurePosixPath(item.filename)
            if path.parts[0] == "__MACOSX" or len(path.parts) == 1:
                continue
            relative = pathlib.PurePosixPath(*path.parts[1:]).as_posix()
            if relative in found:
                raise ValueError("Lo ZIP contiene percorsi duplicati.")
            mode = item.external_attr >> 16
            kind = "directory" if item.is_dir() else "link" if stat.S_ISLNK(mode) else "file"
            found[relative] = (kind, archive.read(item), stat.S_IMODE(mode))
    if found != expected:
        raise ValueError("Lo ZIP non coincide esattamente con l’app firmata verificata.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=pathlib.Path)
    parser.add_argument("asset_id", type=int, nargs="?", help="ID pubblico asset facoltativo, mantenuto per compatibilità CLI")
    parser.add_argument("output", type=pathlib.Path)
    parser.add_argument("--sparkle-sdk", type=pathlib.Path, required=True)
    parser.add_argument("--notes", default="Miglioramenti e correzioni di Studio PDF.")
    parser.add_argument("--app", type=pathlib.Path, help="App firmata permanente, identica allo ZIP")
    parser.add_argument("--public-repository", required=True, help="Repository pubblico autorizzato")
    parser.add_argument("--release-tag", required=True, help="Tag pubblicato vVERSIONE[-rc.N]")
    parser.add_argument("--sviluppo", action="store_true", help="Non ammesso per la firma del feed pubblico")
    args = parser.parse_args()
    if (args.asset_id is not None and args.asset_id <= 0) or args.output.exists() or args.output.is_symlink():
        parser.error("ID asset non valido oppure file di destinazione già esistente.")
    if args.sviluppo:
        parser.error("Il feed pubblico richiede sempre --app e firma permanente; nessun ripiego di sviluppo.")
    if args.archive.suffix.lower() != ".zip" or not args.archive.is_file() or not (0 < args.archive.stat().st_size <= 1_073_741_824):
        parser.error("Gli aggiornamenti accettano solo ZIP dell’applicazione, fino a 1 GiB; non DMG o sorgenti.")
    with zipfile.ZipFile(args.archive) as archive:
        for entry in archive.infolist():
            path = pathlib.PurePosixPath(entry.filename)
            if not path.parts or path.is_absolute() or ".." in path.parts or path.parts[0] not in ["Studio PDF.app", "__MACOSX"]:
                parser.error("Lo ZIP deve contenere soltanto Studio PDF.app, non il progetto o altri pacchetti.")
        try:
            metadata = archive.getinfo("Studio PDF.app/Contents/Info.plist")
        except KeyError:
            parser.error("ZIP dell’applicazione non valido: manca Studio PDF.app/Contents/Info.plist.")
        if metadata.file_size > 1_048_576:
            parser.error("Metadati del pacchetto troppo grandi.")
        info = plistlib.loads(archive.read(metadata))
    try:
        public_key = base64.b64decode(info.get("SUPublicEDKey", ""), validate=True)
    except (ValueError, TypeError):
        parser.error("La chiave pubblica Ed25519 non è valida.")
    if info.get("CFBundleIdentifier") != "local.studiopdf.pilot" or info.get("CFBundlePackageType") != "APPL" or info.get("CFBundleExecutable") != "studio-pdf" or len(public_key) != 32:
        parser.error("Il pacchetto non contiene l’identità e la chiave pubblica previste.")
    try:
        release_url = public_release_url(args.public_repository, args.release_tag, args.archive.name, info)
        verify_release_app(args.archive, args.app, info)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.error(f"Release non firmabile: {error}")
    signer = args.sparkle_sdk.resolve() / "bin/sign_update"
    signature = subprocess.run(
        [str(signer), "--account", ACCOUNT, "-p", str(args.archive.resolve())],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    if not signature or any(c.isspace() for c in signature):
        parser.error("Il tool ufficiale non ha restituito una firma valida.")
    rss = ET.Element("rss", version="2.0")
    channel = ET.SubElement(rss, "channel")
    ET.SubElement(channel, "title").text = "Studio PDF · aggiornamenti"
    ET.SubElement(channel, "link").text = "https://github.com/" + PUBLIC_REPOSITORY
    ET.SubElement(channel, "language").text = "it"
    ET.SubElement(channel, f"{{{SPARKLE}}}bundleIdentifier").text = info["CFBundleIdentifier"]
    item = ET.SubElement(channel, "item")
    ET.SubElement(item, "title").text = "Studio PDF " + info["CFBundleShortVersionString"]
    ET.SubElement(item, "pubDate").text = email.utils.formatdate(usegmt=True)
    ET.SubElement(item, "description").text = args.notes
    ET.SubElement(item, f"{{{SPARKLE}}}minimumSystemVersion").text = info.get("LSMinimumSystemVersion", "13.0")
    ET.SubElement(item, "enclosure", {
        "url": release_url,
        "length": str(args.archive.stat().st_size),
        "type": "application/octet-stream",
        f"{{{SPARKLE}}}version": info["CFBundleVersion"],
        f"{{{SPARKLE}}}shortVersionString": info["CFBundleShortVersionString"],
        f"{{{SPARKLE}}}edSignature": signature,
        f"{{{SPARKLE}}}installationType": "application",
    })
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("xb") as stream:
        ET.ElementTree(rss).write(stream, encoding="utf-8", xml_declaration=True)
    subprocess.run([str(signer), "--account", ACCOUNT, str(args.output.resolve())], check=True)
    subprocess.run([str(signer), "--account", ACCOUNT, "--verify", str(args.output.resolve())], check=True)
    print(f"Feed firmato preparato in {args.output}. Nessun file pubblicato.")


if __name__ == "__main__":
    main()

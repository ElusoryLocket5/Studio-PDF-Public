#!/usr/bin/env python3
"""Pinned local signing for the private family build; never changes system trust.

preflight reads public certificates only. sign uses the already provisioned local
private identity through codesign, only on the fresh bundle supplied by the build.
No token, private key, trust setting or broad Keychain ACL is created here.
"""

import argparse
import base64
import datetime
import hashlib
import json
import os
import plistlib
import re
import ssl
import stat
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

APP_IDENTIFIER = "local.studiopdf.pilot"
DEFAULT_IDENTITY = Path.home() / "Library/Application Support/StudioPDFSigning/public-identity.json"
PIN_SHA1 = "StudioPDFSigningCertificateSHA1"
PIN_SHA256 = "StudioPDFSigningCertificateSHA256"
BROKER_IDENTIFIER = APP_IDENTIFIER + ".credential-broker"
BROKER_RELATIVE = "Contents/Resources/UpdateAccess/StudioPDFUpdateAccess"
BROKER_SHA = "StudioPDFCredentialBrokerSHA256"
BROKER_HASHES = "StudioPDFCredentialBrokerCDHashes"
BROKER_VERSION = "StudioPDFCredentialBrokerVersion"


class SigningError(Exception):
    pass


def run_command(arguments, input_data=None):
    result = subprocess.run(arguments, input=input_data, capture_output=True, check=False)
    if result.returncode:
        diagnostic = result.stderr.decode("utf-8", errors="replace").strip()[:2048]
        raise SigningError(f"Comando non riuscito: {arguments[0]}: {diagnostic}")
    return result.stdout + result.stderr


def public_file(path, limit):
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o022 or metadata.st_nlink != 1 or metadata.st_size > limit:
        raise SigningError(f"File pubblico di identità non sicuro: {path}")
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(descriptor, "rb") as handle:
        actual = os.fstat(handle.fileno())
        if (actual.st_dev, actual.st_ino) != (metadata.st_dev, metadata.st_ino):
            raise SigningError("Il file di identità è cambiato durante la lettura.")
        data = handle.read(limit + 1)
    if len(data) != metadata.st_size:
        raise SigningError("Dimensione del file pubblico non valida.")
    return data


def load_identity(path):
    value = json.loads(public_file(path, 16384))
    permitted = {"schema", "mode", "app_identifier", "certificateSHA1", "certificateSHA256", "certificate_der", "public_key_der", "key_label", "key_tag", "public_key_label", "keychain_path", "certificate_common_name", "createdAt", "notBefore", "notAfter"}
    if not isinstance(value, dict) or set(value) - permitted or value.get("schema", 1) != 1 or value.get("mode") != "local" or value.get("app_identifier") != APP_IDENTIFIER:
        raise SigningError("Configurazione pubblica della firma locale non valida.")
    for key, length in (("certificateSHA1", 40), ("certificateSHA256", 64)):
        pin = value.get(key)
        if not isinstance(pin, str) or not re.fullmatch(r"[0-9a-fA-F]{%d}" % length, pin):
            raise SigningError(f"Impronta {key} non valida.")
        value[key] = pin.upper()
    for field in ("certificate_der", "public_key_der"):
        if field in value:
            name = value[field]
            if not isinstance(name, str) or Path(name).name != name or name in ("", ".", ".."):
                raise SigningError("I file pubblici devono essere accanto alla configurazione.")
    for field in ("key_label", "key_tag", "public_key_label"):
        if field in value and (not isinstance(value[field], str) or not 1 <= len(value[field]) <= 1024 or any(ord(char) < 32 for char in value[field])):
            raise SigningError("Metadati pubblici dell’identità non validi.")
    for field in ("createdAt", "notBefore", "notAfter"):
        if field in value:
            text = value[field]
            if not isinstance(text, str) or not 1 <= len(text) <= 128 or any(ord(char) < 32 for char in text):
                raise SigningError("Data pubblica dell’identità non valida.")
            try:
                parsed = datetime.datetime.fromisoformat(text.replace("Z", "+00:00"))
            except ValueError as error:
                raise SigningError("Data pubblica dell’identità non valida.") from error
            if parsed.tzinfo is None:
                raise SigningError("La data pubblica deve indicare il fuso orario.")
    # These informational dates never authorize an expired certificate. The
    # validity decision in check_certificate always comes from the actual DER.
    if not isinstance(value.get("keychain_path"), str) or not Path(value["keychain_path"]).is_absolute():
        raise SigningError("Indica il solo Portachiavi utente esistente per questa identità.")
    common_name = value.get("certificate_common_name")
    if not isinstance(common_name, str) or not 1 <= len(common_name) <= 256 or any(ord(char) < 32 for char in common_name):
        raise SigningError("Nome del certificato pubblico non valido.")
    return value


def keychain_path(identity, keychain_base=None):
    base = Path.home() / "Library/Keychains" if keychain_base is None else keychain_base
    path = Path(identity["keychain_path"])
    metadata = path.lstat()
    if not path.is_relative_to(base.absolute()) or path.resolve() != path.absolute() or not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.geteuid() or metadata.st_mode & 0o022 or metadata.st_nlink != 1:
        raise SigningError("Il Portachiavi deve essere un file utente esistente, senza collegamenti, nella cartella Library/Keychains.")
    return path


def check_certificate(der, identity, runner=run_command, now=None):
    if hashlib.sha1(der).hexdigest().upper() != identity["certificateSHA1"] or hashlib.sha256(der).hexdigest().upper() != identity["certificateSHA256"]:
        raise SigningError("Il certificato pubblico non corrisponde a entrambe le impronte configurate.")
    details = runner(["/usr/bin/openssl", "x509", "-inform", "DER", "-noout", "-dates", "-text"], der).decode("utf-8", errors="strict")
    dates = {}
    for key in ("notBefore", "notAfter"):
        match = re.search(r"^" + key + r"=(.+)$", details, re.MULTILINE)
        if not match:
            raise SigningError("Date del certificato non disponibili.")
        dates[key] = ssl.cert_time_to_seconds(match.group(1).strip())
    current = datetime.datetime.now(datetime.timezone.utc).timestamp() if now is None else now
    if not dates["notBefore"] <= current < dates["notAfter"]:
        raise SigningError("Il certificato locale è scaduto o non ancora valido.")
    usage = re.search(r"X509v3 Extended Key Usage:[^\n]*\n([^\n]+)", details)
    if not usage or not re.search(r"\bCode Signing\b|\b1\.3\.6\.1\.5\.5\.7\.3\.3\b", usage.group(1)):
        raise SigningError("Il certificato deve autorizzare esplicitamente Code Signing.")
    return {"certificateSHA1": identity["certificateSHA1"], "certificateSHA256": identity["certificateSHA256"], "notBefore": dates["notBefore"], "notAfter": dates["notAfter"]}


def certificate_from_keychain(identity, runner=run_command, keychain_base=None):
    # Public certificates only: never find-identity, export, unlock-keychain,
    # find-generic-password, private key APIs or trust-settings modifications.
    selected_keychain = keychain_path(identity, keychain_base)
    pem = runner(["/usr/bin/security", "find-certificate", "-a", "-p", "-c", identity["certificate_common_name"], str(selected_keychain)])
    if len(pem) > 8 * 1024 * 1024:
        raise SigningError("Elenco dei certificati pubblici troppo grande.")
    matches = []
    for body in re.findall(rb"-----BEGIN CERTIFICATE-----\s*(.*?)\s*-----END CERTIFICATE-----", pem, re.DOTALL):
        der = base64.b64decode(re.sub(rb"\s+", b"", body), validate=True)
        if hashlib.sha1(der).hexdigest().upper() == identity["certificateSHA1"]:
            matches.append(der)
    if not matches or any(hashlib.sha256(der).hexdigest().upper() != identity["certificateSHA256"] for der in matches):
        raise SigningError("Certificato locale assente o impronte discordanti; nessun ripiego ad hoc.")
    return matches[0]


def preflight(identity_path, runner=run_command, now=None, keychain_base=None):
    identity = load_identity(identity_path)
    der = certificate_from_keychain(identity, runner, keychain_base)
    if "certificate_der" in identity and public_file(identity_path.parent / identity["certificate_der"], 65536) != der:
        raise SigningError("Il DER pubblico locale differisce dal certificato configurato.")
    certificate = check_certificate(der, identity, runner, now)
    return identity, certificate


def public_identity(identity_path, runner=run_command, now=None):
    """Verify a distributed bundle without searching or opening any Keychain."""
    identity = load_identity(identity_path)
    if "certificate_der" not in identity:
        raise SigningError("La verifica senza Portachiavi richiede il file certificate_der pubblico.")
    der = public_file(identity_path.parent / identity["certificate_der"], 65536)
    return identity, check_certificate(der, identity, runner, now)


def requirement(identifier, identity):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,254}", identifier):
        raise SigningError("Identificatore del componente non valido.")
    return f'identifier "{identifier}" and certificate leaf = H"{identity["certificateSHA1"]}"'


@dataclass(frozen=True)
class Component:
    path: Path
    identifier: str
    preserve_policy: bool = False
    immutable: bool = False


def helper_policy(path, runner=run_command):
    text = runner(["/usr/bin/codesign", "--display", "--verbose=4", str(path)]).decode()
    flags = re.search(r"\bflags=0x([0-9a-fA-F]+)", text)
    if not flags:
        raise SigningError("Flags di firma dell’helper non disponibili.")
    raw = runner(["/usr/bin/codesign", "--display", "--entitlements", ":-", str(path)])
    xml = re.search(rb"(<\?xml.*?</plist>)", raw, re.DOTALL)
    entitlements = plistlib.loads(xml.group(1)) if xml else {}
    if entitlements.get("com.apple.security.get-task-allow"):
        raise SigningError("Un helper di distribuzione non deve consentire get-task-allow.")
    # CS_ADHOC is signature identity metadata, not a runtime policy to preserve.
    return int(flags.group(1), 16) & ~2, entitlements


def bundle_identifier(path):
    with (path / "Contents/Info.plist").open("rb") as handle:
        return plistlib.load(handle)["CFBundleIdentifier"]


def components(app, runner=run_command):
    if not app.is_dir() or app.is_symlink():
        raise SigningError("Il pacchetto deve essere una cartella senza collegamenti.")
    if bundle_identifier(app) != APP_IDENTIFIER:
        raise SigningError("Identità del pacchetto principale inattesa.")
    framework = app / "Contents/Frameworks/Sparkle.framework"
    version = framework / "Versions/B"
    installer = version / "XPCServices/Installer.xpc"
    downloader = version / "XPCServices/Downloader.xpc"
    updater = version / "Updater.app"
    autoupdate = version / "Autoupdate"
    existing = runner(["/usr/bin/codesign", "--display", "--verbose=4", str(autoupdate)]).decode()
    identifier = re.search(r"^Identifier=(.+)$", existing, re.MULTILINE)
    if not identifier:
        raise SigningError("Identificatore Autoupdate non disponibile.")
    with (version / "Resources/Info.plist").open("rb") as handle:
        framework_identifier = plistlib.load(handle)["CFBundleIdentifier"]
    result = [Component(installer, bundle_identifier(installer), True), Component(downloader, bundle_identifier(downloader), True), Component(autoupdate, identifier.group(1), True), Component(updater, bundle_identifier(updater), True), Component(framework, framework_identifier), Component(app / "Contents/Frameworks/libpdfium.dylib", APP_IDENTIFIER + ".pdfium"), Component(app / "Contents/Frameworks/libStudioUpdater.dylib", APP_IDENTIFIER + ".updater"), Component(app / "Contents/Frameworks/libStudioPhoto.dylib", APP_IDENTIFIER + ".photo"), Component(app, APP_IDENTIFIER)]
    with (app / "Contents/Info.plist").open("rb") as handle:
        info = plistlib.load(handle)
    worker = app / "Contents/Helpers/StudioPDFWorker.app"
    if worker.exists():
        if bundle_identifier(worker) != APP_IDENTIFIER + ".worker" or helper_policy(worker, runner)[1] != {"com.apple.security.app-sandbox": True}:
            raise SigningError("Identità o autorizzazioni del lettore isolato non valide.")
        result.insert(-1, Component(worker / "Contents/Frameworks/libpdfium.dylib", APP_IDENTIFIER + ".pdfium"))
        result.insert(-1, Component(worker, APP_IDENTIFIER + ".worker", True))
    access_directory = app / "Contents/Resources/UpdateAccess"
    if info.get("StudioPDFUpdateChannel") == "public" and (
        any(key.startswith("StudioPDFCredentialBroker") for key in info)
        or access_directory.exists() or access_directory.is_symlink()
    ):
        raise SigningError("Il canale pubblico non deve includere componenti o impronte di accesso privato.")
    if any(key in info for key in (BROKER_SHA, BROKER_HASHES, BROKER_VERSION)):
        result.insert(-1, Component(app / BROKER_RELATIVE, BROKER_IDENTIFIER, immutable=True))
    for component in result:
        if not component.path.exists() or not component.path.resolve().is_relative_to(app.resolve()):
            raise SigningError(f"Componente assente o esterno al pacchetto: {component.path}")
        requirement(component.identifier, {"certificateSHA1": "0" * 40})
    return result


def actual_requirement(path, runner=run_command):
    data = runner(["/usr/bin/codesign", "--display", "--requirements", "-", str(path)]).decode()
    match = re.search(r"^(?:#\s*)?designated => (.+)$", data, re.MULTILINE)
    if not match:
        raise SigningError("Requisito designato non disponibile.")
    return match.group(1).strip()


def verify_component(component, identity, runner=run_command):
    expected = requirement(component.identifier, identity)
    runner(["/usr/bin/codesign", "--verify", "--strict", "--all-architectures", "--test-requirement", "=" + expected, str(component.path)])
    if actual_requirement(component.path, runner).lower() != expected.lower():
        raise SigningError(f"Requisito designato inatteso (vietati cdhash, OR e identità alternative): {component.path}")


def previous_requirement(previous, identity, runner=run_command):
    if bundle_identifier(previous) != APP_IDENTIFIER:
        raise SigningError("Identificatore dell’app precedente non valido.")
    component = Component(previous, APP_IDENTIFIER)
    verify_component(component, identity, runner)
    runner(["/usr/bin/codesign", "--verify", "--deep", "--strict", str(previous)])
    with (previous / "Contents/Info.plist").open("rb") as handle:
        info = plistlib.load(handle)
    if any(key in info for key in (BROKER_SHA, BROKER_HASHES, BROKER_VERSION)):
        observed = broker_receipt(previous / BROKER_RELATIVE, identity, runner)
        if info.get(BROKER_VERSION) != 1 or info.get(BROKER_SHA) != observed["sha256"] or info.get(BROKER_HASHES) != observed["cdhashes"]:
            raise SigningError("L’helper della versione precedente non corrisponde alle impronte sigillate.")
    return actual_requirement(previous, runner)


def previous_broker_compatible(previous, app):
    with (previous / "Contents/Info.plist").open("rb") as handle:
        old = plistlib.load(handle)
    with (app / "Contents/Info.plist").open("rb") as handle:
        new = plistlib.load(handle)
    keys = (BROKER_SHA, BROKER_HASHES, BROKER_VERSION)
    if new.get("StudioPDFUpdateChannel") == "public":
        if any(key.startswith("StudioPDFCredentialBroker") for key in new):
            raise SigningError("Il nuovo canale pubblico non deve contenere impronte di accesso privato.")
        return  # Explicit migration removes the helper; old pins are verified separately.
    if any(key in old for key in keys) and any(old.get(key) != new.get(key) for key in keys):
        raise SigningError("Helper credenziali diverso dalla versione precedente: la v1 è immutabile; occorre una migrazione esplicita di protocollo.")


def verify_app(app, identity, runner=run_command, previous=None):
    with (app / "Contents/Info.plist").open("rb") as handle:
        info = plistlib.load(handle)
    if info.get(PIN_SHA1, "").upper() != identity["certificateSHA1"] or info.get(PIN_SHA256, "").upper() != identity["certificateSHA256"]:
        raise SigningError("Le impronte sigillate in Info.plist non corrispondono alla configurazione.")
    for component in components(app, runner):
        verify_component(component, identity, runner)
        if component.immutable:
            observed = broker_receipt(component.path, identity, runner)
            if info.get(BROKER_VERSION) != 1 or info.get(BROKER_SHA) != observed["sha256"] or info.get(BROKER_HASHES) != observed["cdhashes"]:
                raise SigningError("Le impronte sigillate dell’helper immutabile non corrispondono.")
    runner(["/usr/bin/codesign", "--verify", "--deep", "--strict", "--all-architectures", str(app)])
    with tempfile.TemporaryDirectory(prefix="studio-pdf-public-signature-") as temporary:
        prefix = Path(temporary) / "certificate"
        runner(["/usr/bin/codesign", "--display", "--extract-certificates=" + str(prefix), str(app)])
        der = public_file(Path(str(prefix) + "0"), 65536)
        if hashlib.sha1(der).hexdigest().upper() != identity["certificateSHA1"] or hashlib.sha256(der).hexdigest().upper() != identity["certificateSHA256"]:
            raise SigningError("La firma effettiva non contiene il certificato pubblico previsto.")
    if previous:
        previous_broker_compatible(previous, app)
        old = previous_requirement(previous, identity, runner)
        runner(["/usr/bin/codesign", "--verify", "--strict", "--all-architectures", "--test-requirement", "=" + old, str(app)])


def sign_app(app, identity, runner=run_command, previous=None):
    target = Path(__file__).resolve().parent.parent / "target"
    if not app.resolve().is_relative_to(target.resolve()):
        raise SigningError("Firmare soltanto una nuova copia sotto target, mai l’app installata o i sorgenti.")
    ordered = components(app, runner)
    policies = {component.path: helper_policy(component.path, runner) for component in ordered if component.preserve_policy}
    if previous:
        previous_broker_compatible(previous, app)
        previous_requirement(previous, identity, runner)
    plist = app / "Contents/Info.plist"
    with plist.open("rb") as handle:
        info = plistlib.load(handle)
    info[PIN_SHA1] = identity["certificateSHA1"]
    info[PIN_SHA256] = identity["certificateSHA256"]
    with plist.open("wb") as handle:
        plistlib.dump(info, handle, sort_keys=False)
    for component in ordered:
        if component.immutable:
            # Its exact signed bytes identify the Keychain owner across host
            # updates. Re-signing even with the same leaf is forbidden here.
            verify_component(component, identity, runner)
            continue
        command = ["/usr/bin/codesign", "--force", "--sign", identity["certificateSHA1"], "--keychain", identity["keychain_path"], "--identifier", component.identifier, "--requirements", "=designated => " + requirement(component.identifier, identity), "--timestamp=none"]
        if component.preserve_policy:
            command.append("--preserve-metadata=flags,entitlements")
        else:
            command.extend(["--options", "0"])
        runner(command + [str(component.path)])
    for path, before in policies.items():
        if helper_policy(path, runner) != before:
            raise SigningError(f"La policy runtime o gli entitlement dell’helper sono cambiati: {path}")
    verify_app(app, identity, runner, previous)


def broker_receipt(path, identity, runner=run_command):
    verify_component(Component(path, BROKER_IDENTIFIER), identity, runner)
    runtime, entitlements = helper_policy(path, runner)
    if not runtime & 0x10000 or entitlements:
        raise SigningError("L’helper credenziali richiede Hardened Runtime e nessun entitlement.")
    runner(["/usr/bin/lipo", str(path), "-verify_arch", "arm64", "x86_64"])
    cdhashes = []
    for architecture in ("arm64", "x86_64"):
        detail = runner(["/usr/bin/codesign", "--display", "--arch", architecture, "--verbose=4", str(path)]).decode()
        match = re.search(r"^CDHash=([a-fA-F0-9]{40})$", detail, re.MULTILINE)
        flags = re.search(r"\bflags=0x([a-fA-F0-9]+)", detail)
        if not match or not flags or not int(flags.group(1), 16) & 0x10000:
            raise SigningError("Firma o runtime dell’architettura helper non validi.")
        cdhashes.append(match.group(1).lower())
    data = public_file(path, 64 * 1024 * 1024)
    with tempfile.TemporaryDirectory(prefix="studio-pdf-broker-certificate-") as temporary:
        prefix = Path(temporary) / "certificate"
        runner(["/usr/bin/codesign", "--display", "--extract-certificates=" + str(prefix), str(path)])
        der = public_file(Path(str(prefix) + "0"), 65536)
        if hashlib.sha1(der).hexdigest().upper() != identity["certificateSHA1"] or hashlib.sha256(der).hexdigest().upper() != identity["certificateSHA256"]:
            raise SigningError("Il certificato incorporato nell’helper non corrisponde a entrambe le impronte.")
    return {"sha256": hashlib.sha256(data).hexdigest(), "cdhashes": cdhashes, "bytes": len(data), "version": 1, "certificateSHA256": identity["certificateSHA256"], "hardened_runtime": True, "entitlements": {}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("preflight", "sign", "verify"))
    parser.add_argument("app", type=Path, nargs="?")
    parser.add_argument("--identity-json", type=Path, default=Path(os.environ.get("STUDIO_SIGNING_IDENTITY_JSON", DEFAULT_IDENTITY)))
    parser.add_argument("--previous-app", "--previousApp", type=Path)
    args = parser.parse_args()
    if args.action != "preflight" and args.app is None:
        parser.error("Indica il pacchetto da firmare/verificare.")
    try:
        identity, certificate = public_identity(args.identity_json) if args.action == "verify" else preflight(args.identity_json)
        if args.action == "sign":
            sign_app(args.app.absolute(), identity, previous=args.previous_app)
        elif args.action == "verify":
            verify_app(args.app.absolute(), identity, previous=args.previous_app)
        elif args.previous_app:
            previous_requirement(args.previous_app, identity)
        print(json.dumps({"mode": "local", "action": args.action, "app_identifier": APP_IDENTIFIER, **certificate, "developer_id": False, "notarized": False}, ensure_ascii=False))
    except (SigningError, OSError, ValueError, KeyError) as error:
        parser.exit(1, f"Firma locale interrotta: {error}\n")


if __name__ == "__main__":
    main()

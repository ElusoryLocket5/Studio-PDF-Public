#!/usr/bin/env python3
"""Isolated signing-policy tests: all Security/codesign/openssl calls are mocked."""

import base64
import hashlib
import importlib.util
import json
import os
import plistlib
import re
import tempfile
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("firma-macos.py")
SPEC = importlib.util.spec_from_file_location("studio_pdf_signing", MODULE_PATH)
SIGNING = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SIGNING)
DER = b"synthetic-public-certificate-fixture-not-a-real-identity"
VALID_CERTIFICATE = b"""notBefore=Jan  1 00:00:00 2020 GMT
notAfter=Jan  1 00:00:00 2040 GMT
            X509v3 Extended Key Usage:
                Code Signing
"""


class FakeCommands:
    def __init__(self):
        self.calls = []
        self.requirements = {}
        self.policies = {}
        self.entitlements = {}
        self.certificate = VALID_CERTIFICATE
        self.der = DER
        self.fail_sign = False
        self.drop_runtime = False
        self.broker_by_bytes = {}

    def __call__(self, arguments, input_data=None):
        self.calls.append(list(arguments))
        if arguments[0] == "/usr/bin/security":
            if arguments[1:5] != ["find-certificate", "-a", "-p", "-c"] or len(arguments) != 7:
                raise AssertionError("Only the named public certificate in the exact Keychain is allowed")
            return b"-----BEGIN CERTIFICATE-----\n" + base64.b64encode(self.der) + b"\n-----END CERTIFICATE-----\n"
        if arguments[0] == "/usr/bin/openssl":
            self.asserted_der = input_data
            return self.certificate
        if arguments[0] == "/usr/bin/lipo":
            if "-create" in arguments:
                raise AssertionError("No credential-helper build is allowed in the public packaging tests")
            return b""
        if arguments[0] != "/usr/bin/codesign":
            raise AssertionError(arguments)
        path = arguments[-1]
        if "--sign" in arguments:
            if self.fail_sign:
                raise SIGNING.SigningError("Synthetic signing failure")
            self.requirements[path] = arguments[arguments.index("--requirements") + 1].removeprefix("=designated => ")
            if self.drop_runtime:
                self.policies[path] = 0
            elif "--options" in arguments:
                self.policies[path] = 0x10000 if arguments[arguments.index("--options") + 1] == "runtime" else 0
            else:
                self.policies[path] = self.policies.get(path, 0x10002) & ~2
            if arguments[arguments.index("--identifier") + 1] == SIGNING.BROKER_IDENTIFIER:
                self.broker_by_bytes[Path(path).read_bytes()] = (self.requirements[path], self.policies[path])
            return b""
        if "--requirements" in arguments:
            copied_broker = self.broker_by_bytes.get(Path(path).read_bytes(), (None, None)) if Path(path).is_file() else (None, None)
            return ("designated => " + self.requirements.get(path, copied_broker[0] or 'cdhash H"' + "0" * 40 + '"')).encode()
        if "--entitlements" in arguments:
            return plistlib.dumps(self.entitlements.get(path, {}))
        if "--extract-certificates" in arguments:
            raise SIGNING.SigningError("codesign richiede il prefisso opzionale collegato con =")
        if any(value.startswith("--extract-certificates=") for value in arguments):
            prefix = next(value.split("=", 1)[1] for value in arguments if value.startswith("--extract-certificates="))
            Path(prefix + "0").write_bytes(self.der)
            return b""
        if "--display" in arguments:
            copied_broker = self.broker_by_bytes.get(Path(path).read_bytes(), (None, None)) if Path(path).is_file() else (None, None)
            flags = self.policies.get(path, copied_broker[1] if copied_broker[1] is not None else 0x10002)
            cdhash = hashlib.sha256((arguments[arguments.index("--arch") + 1] if "--arch" in arguments else "native").encode()).hexdigest()[:40]
            return f"Identifier=org.sparkle-project.Sparkle.Autoupdate\nCodeDirectory v=20500 flags=0x{flags:x}(runtime)\nCDHash={cdhash}\n".encode()
        if "--verify" in arguments:
            if "--test-requirement" in arguments:
                literal = arguments[arguments.index("--test-requirement") + 1]
                if not literal.startswith("="):
                    raise SIGNING.SigningError("codesign richiede = per requisiti letterali, altrimenti cerca un file")
            return b""
        raise AssertionError(arguments)


class SigningTests(unittest.TestCase):
    def setUp(self):
        target = MODULE_PATH.parent.parent / "target"
        target.mkdir(exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(prefix="signing-policy-test-", dir=target)
        self.root = Path(self.temporary.name)
        self.keychain_base = self.root / "Library/Keychains"
        self.keychain_base.mkdir(parents=True)
        self.keychain = self.keychain_base / "login.keychain-db"
        # Plain mock input file; no Keychain database or identity is created.
        self.keychain.write_bytes(b"not a keychain; metadata-only fixture")
        self.keychain.chmod(0o600)
        self.identity = {"schema": 1, "mode": "local", "app_identifier": SIGNING.APP_IDENTIFIER, "certificateSHA1": hashlib.sha1(DER).hexdigest().upper(), "certificateSHA256": hashlib.sha256(DER).hexdigest().upper(), "certificate_der": "certificate.der", "keychain_path": str(self.keychain), "certificate_common_name": "Studio PDF Private Signing"}
        self.config = self.root / "public-identity.json"
        self.save_config()
        (self.root / "certificate.der").write_bytes(DER)
        self.fake = FakeCommands()
        self.app = self.root / "fresh/Studio PDF.app"
        self.bundle(self.app, SIGNING.APP_IDENTIFIER)
        version = self.app / "Contents/Frameworks/Sparkle.framework/Versions/B"
        for path, identifier in ((version / "XPCServices/Installer.xpc", "org.sparkle-project.Installer"), (version / "XPCServices/Downloader.xpc", "org.sparkle-project.Downloader"), (version / "Updater.app", "org.sparkle-project.Updater")):
            self.bundle(path, identifier)
        (version / "Resources").mkdir()
        (version / "Resources/Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "org.sparkle-project.Sparkle"}))
        (version / "Autoupdate").write_bytes(b"mock executable")
        for name in ("libpdfium.dylib", "libStudioUpdater.dylib", "libStudioPhoto.dylib"):
            (self.app / "Contents/Frameworks" / name).write_bytes(b"mock library")

    def tearDown(self):
        self.temporary.cleanup()

    @staticmethod
    def bundle(path, identifier):
        (path / "Contents").mkdir(parents=True)
        (path / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": identifier, "CFBundleVersion": "1"}))

    def save_config(self):
        self.config.write_text(json.dumps(self.identity))

    def preflight(self):
        return SIGNING.preflight(self.config, self.fake, now=1900000000, keychain_base=self.keychain_base)

    def test_preflight_is_public_scoped_and_validates_both_pins(self):
        identity, certificate = self.preflight()
        self.assertEqual(identity["certificateSHA256"], certificate["certificateSHA256"])
        self.assertEqual(self.fake.calls[0], ["/usr/bin/security", "find-certificate", "-a", "-p", "-c", "Studio PDF Private Signing", str(self.keychain)])
        self.assertTrue(all("--sign" not in call for call in self.fake.calls))
        self.assertEqual(self.fake.asserted_der, DER)

    def test_complete_generator_metadata_is_accepted_without_trusting_json_dates(self):
        self.identity.update({"public_key_der": "public-key.der", "key_label": "Studio PDF Private Signing", "key_tag": "local.studiopdf.private-signing.key", "public_key_label": "synthetic-public-label", "createdAt": "2026-12-16T12:00:00Z", "notBefore": "2026-12-16T11:55:00Z", "notAfter": "2056-12-16T12:00:00Z"})
        generator = MODULE_PATH.parent / "aggiornamenti/prepara-identita.swift"
        metadata = re.search(r"struct Metadata: Codable \{(.*?)\n\}", generator.read_text(), re.DOTALL).group(1)
        self.assertEqual(set(re.findall(r"let (\w+):", metadata)), set(self.identity))
        self.save_config()
        loaded, _ = self.preflight()
        self.assertEqual(loaded["createdAt"], self.identity["createdAt"])
        self.fake.certificate = VALID_CERTIFICATE.replace(b"2040", b"2025")
        with self.assertRaises(SIGNING.SigningError):
            self.preflight()
        self.identity["notAfter"] = {"invalid": "not a date string"}
        self.save_config()
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.load_identity(self.config)

    def test_pin_mismatch_or_missing_certificate_stops_before_signing(self):
        self.identity["certificateSHA256"] = "0" * 64
        self.save_config()
        with self.assertRaises(SIGNING.SigningError):
            self.preflight()
        self.assertTrue(all("--sign" not in call for call in self.fake.calls))

    def test_expired_or_future_certificate_is_rejected(self):
        for dates in ((b"2020", b"2019"), (b"2040", b"2050")):
            self.fake.certificate = VALID_CERTIFICATE.replace(b"2020", dates[0]).replace(b"2040", dates[1])
            with self.assertRaises(SIGNING.SigningError):
                self.preflight()

    def test_certificate_without_explicit_code_signing_is_rejected(self):
        self.fake.certificate = VALID_CERTIFICATE.replace(b"Code Signing", b"TLS Web Server Authentication")
        with self.assertRaises(SIGNING.SigningError):
            self.preflight()

    def test_unexpected_identity_or_symlink_configuration_is_rejected(self):
        self.identity["mode"] = "adhoc"
        self.save_config()
        with self.assertRaises(SIGNING.SigningError):
            self.preflight()
        self.assertEqual(self.fake.calls, [])
        self.config.unlink()
        self.config.symlink_to(self.root / "certificate.der")
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.load_identity(self.config)

    def test_foreign_or_symlink_keychain_stops_before_any_security_call(self):
        self.identity["keychain_path"] = str(self.root / "certificate.der")
        self.save_config()
        with self.assertRaises(SIGNING.SigningError):
            self.preflight()
        self.assertEqual(self.fake.calls, [])

    def test_inside_out_signing_preserves_helper_policy_and_seals_pins(self):
        SIGNING.sign_app(self.app, self.identity, self.fake)
        signatures = [call for call in self.fake.calls if "--sign" in call]
        self.assertEqual(len(signatures), 9)
        self.assertTrue(signatures[0][-1].endswith("Installer.xpc"))
        self.assertTrue(signatures[3][-1].endswith("Updater.app"))
        self.assertTrue(signatures[4][-1].endswith("Sparkle.framework"))
        self.assertTrue(signatures[-2][-1].endswith("libStudioPhoto.dylib"))
        self.assertEqual(self.fake.requirements[signatures[-2][-1]], SIGNING.requirement(SIGNING.APP_IDENTIFIER + ".photo", self.identity))
        self.assertEqual(signatures[-1][-1], str(self.app))
        for index, call in enumerate(signatures):
            self.assertNotIn("--deep", call)
            self.assertIn("--timestamp=none", call)
            self.assertEqual(call[call.index("--keychain") + 1], str(self.keychain))
            self.assertNotIn("cdhash", " ".join(call))
            self.assertEqual("--preserve-metadata=flags,entitlements" in call, index < 4)
        info = plistlib.loads((self.app / "Contents/Info.plist").read_bytes())
        self.assertEqual(info[SIGNING.PIN_SHA256], self.identity["certificateSHA256"])
        self.assertEqual(info[SIGNING.PIN_SHA1], self.identity["certificateSHA1"])

    def test_missing_native_photo_component_stops_before_signing(self):
        (self.app / "Contents/Frameworks/libStudioPhoto.dylib").unlink()
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.sign_app(self.app, self.identity, self.fake)
        self.assertFalse(any("--sign" in call for call in self.fake.calls))

    def test_signing_failure_never_falls_back_to_adhoc(self):
        self.fake.fail_sign = True
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.sign_app(self.app, self.identity, self.fake)
        signatures = [call for call in self.fake.calls if "--sign" in call]
        self.assertEqual(len(signatures), 1)
        self.assertEqual(signatures[0][signatures[0].index("--sign") + 1], self.identity["certificateSHA1"])

    def test_debug_entitlement_or_lost_runtime_is_rejected(self):
        first = self.app / "Contents/Frameworks/Sparkle.framework/Versions/B/XPCServices/Installer.xpc"
        self.fake.entitlements[str(first)] = {"com.apple.security.get-task-allow": True}
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.sign_app(self.app, self.identity, self.fake)
        self.assertFalse(any("--sign" in call for call in self.fake.calls))
        self.fake.entitlements.clear()
        self.fake.drop_runtime = True
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.sign_app(self.app, self.identity, self.fake)

    def test_previous_identity_must_be_compatible_before_any_signing(self):
        previous = self.root / "previous/Studio PDF.app"
        self.bundle(previous, SIGNING.APP_IDENTIFIER)
        original = (self.app / "Contents/Info.plist").read_bytes()
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.sign_app(self.app, self.identity, self.fake, previous)
        self.assertEqual(original, (self.app / "Contents/Info.plist").read_bytes())
        self.assertFalse(any("--sign" in call for call in self.fake.calls))
        self.fake.requirements[str(previous)] = SIGNING.requirement(SIGNING.APP_IDENTIFIER, self.identity)
        SIGNING.sign_app(self.app, self.identity, self.fake, previous)
        self.assertEqual(self.fake.requirements[str(previous)], self.fake.requirements[str(self.app)])

    def test_weaker_actual_requirement_is_not_accepted(self):
        component = SIGNING.Component(self.app, SIGNING.APP_IDENTIFIER)
        self.fake.requirements[str(self.app)] = SIGNING.requirement(SIGNING.APP_IDENTIFIER, self.identity) + " or anchor apple"
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.verify_component(component, self.identity, self.fake)

    def test_public_verify_mode_never_searches_keychain(self):
        identity, _ = SIGNING.public_identity(self.config, self.fake, now=1900000000)
        self.assertEqual(identity["certificateSHA1"], self.identity["certificateSHA1"])
        self.assertFalse(any(call[0] == "/usr/bin/security" for call in self.fake.calls))

    def test_previous_host_pins_allow_bootstrap_but_never_rotate_existing_broker(self):
        previous = self.root / "previous/Studio PDF.app"
        self.bundle(previous, SIGNING.APP_IDENTIFIER)
        current_plist = self.app / "Contents/Info.plist"
        current = plistlib.loads(current_plist.read_bytes())
        pins = {SIGNING.BROKER_SHA: "1" * 64, SIGNING.BROKER_HASHES: ["2" * 40, "3" * 40], SIGNING.BROKER_VERSION: 1}
        current.update(pins);current_plist.write_bytes(plistlib.dumps(current))
        SIGNING.previous_broker_compatible(previous, self.app)
        old_plist = previous / "Contents/Info.plist"
        old = plistlib.loads(old_plist.read_bytes());old.update(pins);old_plist.write_bytes(plistlib.dumps(old))
        SIGNING.previous_broker_compatible(previous, self.app)
        current[SIGNING.BROKER_SHA] = "4" * 64;current_plist.write_bytes(plistlib.dumps(current))
        with self.assertRaisesRegex(SIGNING.SigningError, "immutabile"):
            SIGNING.previous_broker_compatible(previous, self.app)

    def test_broker_cannot_drop_runtime_or_add_entitlements(self):
        broker = self.root / "mock-broker"
        broker.write_bytes(b"mock helper executable")
        self.fake.requirements[str(broker)] = SIGNING.requirement(SIGNING.BROKER_IDENTIFIER, self.identity)
        self.fake.policies[str(broker)] = 0
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.broker_receipt(broker, self.identity, self.fake)
        self.fake.policies[str(broker)] = 0x10000
        self.fake.entitlements[str(broker)] = {"com.apple.security.cs.disable-library-validation": True}
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.broker_receipt(broker, self.identity, self.fake)

    def test_parent_signing_never_resigns_immutable_broker_and_verifies_sealed_hash(self):
        broker = self.app / SIGNING.BROKER_RELATIVE
        broker.parent.mkdir(parents=True)
        broker.write_bytes(b"immutable broker bytes")
        broker.chmod(0o755)
        self.fake.requirements[str(broker)] = SIGNING.requirement(SIGNING.BROKER_IDENTIFIER, self.identity)
        self.fake.policies[str(broker)] = 0x10000
        receipt = SIGNING.broker_receipt(broker, self.identity, self.fake)
        plist = self.app / "Contents/Info.plist"
        info = plistlib.loads(plist.read_bytes())
        info.update({SIGNING.BROKER_SHA:receipt["sha256"],SIGNING.BROKER_HASHES:receipt["cdhashes"],SIGNING.BROKER_VERSION:1})
        plist.write_bytes(plistlib.dumps(info))
        SIGNING.sign_app(self.app, self.identity, self.fake)
        self.assertEqual(broker.read_bytes(), b"immutable broker bytes")
        self.assertFalse(any("--sign" in call and call[-1] == str(broker) for call in self.fake.calls))
        info = plistlib.loads(plist.read_bytes());info[SIGNING.BROKER_SHA] = "0" * 64
        plist.write_bytes(plistlib.dumps(info))
        with self.assertRaises(SIGNING.SigningError):
            SIGNING.verify_app(self.app, self.identity, self.fake)

    def public_channel(self):
        plist = self.app / "Contents/Info.plist"
        info = plistlib.loads(plist.read_bytes());info["StudioPDFUpdateChannel"] = "public"
        plist.write_bytes(plistlib.dumps(info))

    def test_public_signing_has_nine_components_and_never_uses_credential_access(self):
        self.public_channel()
        SIGNING.sign_app(self.app, self.identity, self.fake)
        self.assertEqual(len([call for call in self.fake.calls if "--sign" in call]), 9)
        self.assertFalse((self.app / SIGNING.BROKER_RELATIVE).exists())
        self.assertFalse(any(call[0] == "/usr/bin/security" for call in self.fake.calls))
        self.assertFalse(any("--sign" in call and SIGNING.BROKER_IDENTIFIER in call for call in self.fake.calls))

    def test_public_signing_rejects_leftover_credential_resource_or_pins(self):
        self.public_channel()
        directory = self.app / "Contents/Resources/UpdateAccess"
        directory.mkdir(parents=True)
        with self.assertRaisesRegex(SIGNING.SigningError, "accesso privato"):
            SIGNING.sign_app(self.app, self.identity, self.fake)
        directory.rmdir()
        plist = self.app / "Contents/Info.plist"
        info = plistlib.loads(plist.read_bytes());info[SIGNING.BROKER_VERSION] = 1
        plist.write_bytes(plistlib.dumps(info))
        with self.assertRaisesRegex(SIGNING.SigningError, "accesso privato"):
            SIGNING.sign_app(self.app, self.identity, self.fake)
        self.assertFalse(any("--sign" in call for call in self.fake.calls))

    def test_public_migration_verifies_previous_private_helper_without_embedding_it(self):
        self.public_channel()
        previous = self.root / "previous/Studio PDF.app"
        self.bundle(previous, SIGNING.APP_IDENTIFIER)
        broker = previous / SIGNING.BROKER_RELATIVE
        broker.parent.mkdir(parents=True);broker.write_bytes(b"previous private helper")
        self.fake.requirements[str(previous)] = SIGNING.requirement(SIGNING.APP_IDENTIFIER, self.identity)
        self.fake.requirements[str(broker)] = SIGNING.requirement(SIGNING.BROKER_IDENTIFIER, self.identity)
        self.fake.policies[str(broker)] = 0x10000
        receipt = SIGNING.broker_receipt(broker, self.identity, self.fake)
        old_plist = previous / "Contents/Info.plist"
        old = plistlib.loads(old_plist.read_bytes())
        old.update({SIGNING.BROKER_SHA:receipt["sha256"],SIGNING.BROKER_HASHES:receipt["cdhashes"],SIGNING.BROKER_VERSION:1})
        old_plist.write_bytes(plistlib.dumps(old))
        SIGNING.sign_app(self.app, self.identity, self.fake, previous)
        self.assertFalse((self.app / SIGNING.BROKER_RELATIVE).exists())
        self.assertEqual(broker.read_bytes(), b"previous private helper")
        self.assertFalse(any("--sign" in call and call[-1].startswith(str(previous)) for call in self.fake.calls))
        self.fake.calls.clear();old[SIGNING.BROKER_SHA] = "0" * 64;old_plist.write_bytes(plistlib.dumps(old))
        with self.assertRaisesRegex(SIGNING.SigningError, "versione precedente"):
            SIGNING.sign_app(self.app, self.identity, self.fake, previous)
        self.assertFalse(any("--sign" in call for call in self.fake.calls))


if __name__ == "__main__":
    unittest.main()

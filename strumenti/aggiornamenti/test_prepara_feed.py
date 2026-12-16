"""Release guard tests: temporary app bytes only, no Keychain or signing."""
import importlib.util
import base64
import contextlib
import io
import sys
import os
import pathlib
import plistlib
import stat
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import xml.etree.ElementTree as ET

SPEC = importlib.util.spec_from_file_location("feed", pathlib.Path(__file__).with_name("prepara-feed.py"))
FEED = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FEED)


class ReleaseGateTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = pathlib.Path(self.temporary.name)
        self.app = self.root / "Studio PDF.app"
        (self.app / "Contents/MacOS").mkdir(parents=True)
        self.info = {"CFBundleIdentifier": "local.studiopdf.pilot",
                     "StudioPDFSigningCertificateSHA1": "A" * 40,
                     "StudioPDFSigningCertificateSHA256": "B" * 64}
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(self.info))
        executable = self.app / "Contents/MacOS/studio-pdf"
        executable.write_bytes(b"synthetic executable bytes")
        executable.chmod(0o755)
        (self.app / "Contents/ExecutableLink").symlink_to("MacOS/studio-pdf")
        self.archive = self.root / "update.zip"
        self.write_zip()

    def write_zip(self, changed=None, nonexecutable=False, extra=False):
        with zipfile.ZipFile(self.archive, "w") as archive:
            for path in sorted(self.app.rglob("*")):
                name = "Studio PDF.app/" + path.relative_to(self.app).as_posix()
                mode = path.lstat().st_mode
                if stat.S_ISDIR(mode):
                    name += "/"
                    raw = b""
                elif stat.S_ISLNK(mode):
                    raw = os.readlink(path).encode()
                else:
                    raw = path.read_bytes()
                if name.endswith("MacOS/studio-pdf"):
                    if changed is not None:
                        raw = changed
                    if nonexecutable:
                        mode = stat.S_IFREG | 0o644
                item = zipfile.ZipInfo(name)
                item.create_system = 3
                item.external_attr = mode << 16
                archive.writestr(item, raw)
            if extra:
                archive.writestr("Studio PDF.app/Contents/extra", b"extra")

    def verified_codesign(self, arguments, **options):
        self.assertEqual(arguments[0], "/usr/bin/codesign")
        return subprocess.CompletedProcess(arguments, 0, stdout="", stderr='designated => identifier "local.studiopdf.pilot" and certificate leaf = H"' + "A" * 40 + '"')

    def verify(self):
        FEED.verify_release_app(self.archive, self.app, self.info)

    @patch.object(FEED.subprocess, "run")
    def test_exact_signed_archive_with_symlinks_is_accepted(self, run):
        run.side_effect = self.verified_codesign
        self.verify()
        self.assertEqual(run.call_count, 2)
        self.assertIn("--deep", run.call_args_list[0].args[0])
        self.assertIn("-R", run.call_args_list[0].args[0])
        arguments = run.call_args_list[0].args[0]
        self.assertTrue(arguments[arguments.index("-R") + 1].startswith("="))

    @patch.object(FEED.subprocess, "run")
    def test_changed_archived_executable_is_rejected(self, run):
        run.side_effect = self.verified_codesign
        self.write_zip(changed=b"different unsigned bytes")
        with self.assertRaisesRegex(ValueError, "non coincide"):
            self.verify()

    @patch.object(FEED.subprocess, "run")
    def test_lost_executable_mode_is_rejected(self, run):
        run.side_effect = self.verified_codesign
        self.write_zip(nonexecutable=True)
        with self.assertRaisesRegex(ValueError, "non coincide"):
            self.verify()

    @patch.object(FEED.subprocess, "run")
    def test_extra_archived_payload_is_rejected(self, run):
        run.side_effect = self.verified_codesign
        self.write_zip(extra=True)
        with self.assertRaisesRegex(ValueError, "non coincide"):
            self.verify()

    @patch.object(FEED.subprocess, "run")
    def test_ad_hoc_metadata_is_rejected_before_any_signing(self, run):
        self.info.pop("StudioPDFSigningCertificateSHA1")
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(self.info))
        with self.assertRaisesRegex(ValueError, "identità permanente"):
            self.verify()
        run.assert_not_called()

    @patch.object(FEED.subprocess, "run")
    def test_cdhash_designated_requirement_is_rejected(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, stdout="", stderr='designated => cdhash H"' + "A" * 40 + '"')
        with self.assertRaisesRegex(ValueError, "requisito della firma"):
            self.verify()


class PublicFeedTests(ReleaseGateTests):
    def setUp(self):
        super().setUp()
        self.info.update({"CFBundlePackageType": "APPL", "CFBundleExecutable": "studio-pdf", "CFBundleShortVersionString": "0.8.6", "CFBundleVersion": "27", "SUPublicEDKey": base64.b64encode(b"s" * 32).decode(), "StudioPDFUpdateChannel": "public", "SUFeedURL": FEED.PUBLIC_FEED, "SURequireSignedFeed": True, "SUVerifyUpdateBeforeExtraction": True, "SURequireFeedBundleIdentifier": True, "SUSignedFeedFailureExpirationInterval": 0})
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(self.info))
        self.archive = self.root / "Studio-PDF-0.8.6-aggiornamento.zip"
        self.write_zip()
        self.output = self.root / "appcast.xml"

    def url(self, repository=FEED.PUBLIC_REPOSITORY, tag="v0.8.6", name="Studio-PDF-0.8.6-aggiornamento.zip"):
        return FEED.public_release_url(repository, tag, name, self.info)

    def arguments(self, asset_id=None, extra=()):
        positions = [str(self.archive)] + ([] if asset_id is None else [str(asset_id)]) + [str(self.output)]
        return ["prepara-feed.py", *positions, "--sparkle-sdk", str(self.root / "sdk"), "--app", str(self.app), "--public-repository", FEED.PUBLIC_REPOSITORY, "--release-tag", "v0.8.6", *extra]

    def fake_tools(self, arguments, **options):
        if arguments[0] == "/usr/bin/codesign":
            return self.verified_codesign(arguments, **options)
        self.assertEqual(arguments[0], str((self.root / "sdk/bin/sign_update").resolve()))
        return subprocess.CompletedProcess(arguments, 0, stdout="synthetic-signature==", stderr="")

    def test_public_url_is_literal_https_release_url(self):
        self.assertEqual(self.url(), "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v0.8.6/Studio-PDF-0.8.6-aggiornamento.zip")
        self.assertIn("/v0.8.6-rc.1/", self.url(tag="v0.8.6-rc.1"))

    def test_repository_tag_and_filename_cannot_insert_another_origin_or_query(self):
        for repository in ["example-owner/unrelated-private-repo", "https://github.com/ElusoryLocket5/Studio-PDF-Public", "ElusoryLocket5/Studio-PDF-Public/../evil", "user:pass@github.com", FEED.PUBLIC_REPOSITORY + "?token=forbidden"]:
            with self.assertRaises(ValueError): self.url(repository=repository)
        for tag in ["v0.8.5", "v0.8.6/../../evil", "v0.8.6?token=forbidden", "v0.8.6#fragment", "v0.8.6%2Ffile", "v0.8.6-rc.0", "v00.8.6", "v0.8.6-beta.1"]:
            with self.assertRaises(ValueError): self.url(tag=tag)
        for name in ["update.zip", "Studio-PDF-x%2F.zip", "Studio-PDF-x.zip?token=forbidden", "Studio-PDF-a b.zip", "Studio-PDF-x.zip#other", "../Studio-PDF-x.zip", "Studio-PDF-é.zip", "Studio-PDF-x..y.zip", "Studio-PDF-" + "x" * 180 + ".zip"]:
            with self.assertRaises(ValueError): self.url(name=name)

    def test_channel_feed_and_all_signature_flags_are_required(self):
        for key in ["SURequireSignedFeed", "SUVerifyUpdateBeforeExtraction", "SURequireFeedBundleIdentifier"]:
            self.info[key] = False
            with self.assertRaises(ValueError): self.url()
            self.info[key] = True
        self.info["StudioPDFUpdateChannel"] = "private"
        with self.assertRaises(ValueError): self.url()
        self.info["StudioPDFUpdateChannel"] = "public"
        self.info["SUSignedFeedFailureExpirationInterval"] = 3600
        with self.assertRaises(ValueError): self.url()
        self.info["SUSignedFeedFailureExpirationInterval"] = 0
        self.info["SUFeedURL"] = FEED.PUBLIC_FEED + "?token=forbidden"
        with self.assertRaises(ValueError): self.url()

    @patch.object(FEED.subprocess, "run")
    def test_complete_public_feed_without_asset_id_uses_no_api_or_auth_url(self, run):
        run.side_effect = self.fake_tools
        with patch.object(sys, "argv", self.arguments()), contextlib.redirect_stdout(io.StringIO()): FEED.main()
        root = ET.parse(self.output).getroot()
        enclosure = root.find("channel/item/enclosure")
        self.assertEqual(enclosure.attrib["url"], self.url())
        self.assertEqual(root.findtext("channel/title"), "Studio PDF · aggiornamenti")
        self.assertEqual(enclosure.attrib["{" + FEED.SPARKLE + "}version"], "27")
        self.assertFalse(any("api.github.com" in value or "Authorization" in value for value in enclosure.attrib.values()))
        self.assertEqual([call.args[0][0] for call in run.call_args_list[:2]], ["/usr/bin/codesign", "/usr/bin/codesign"])
        self.assertEqual(sum(call.args[0][0].endswith("sign_update") for call in run.call_args_list), 3)

    @patch.object(FEED.subprocess, "run")
    def test_existing_asset_id_cli_still_writes_direct_public_release_url(self, run):
        run.side_effect = self.fake_tools
        with patch.object(sys, "argv", self.arguments(asset_id=12345)), contextlib.redirect_stdout(io.StringIO()): FEED.main()
        self.assertEqual(ET.parse(self.output).find("channel/item/enclosure").attrib["url"], self.url())

    @patch.object(FEED.subprocess, "run")
    def test_invalid_archive_or_channel_is_rejected_before_private_signer(self, run):
        run.side_effect = self.fake_tools
        self.write_zip(changed=b"unsigned replacement")
        with patch.object(sys, "argv", self.arguments()), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit): FEED.main()
        self.assertFalse(any(call.args[0][0].endswith("sign_update") for call in run.call_args_list))

    @patch.object(FEED.subprocess, "run")
    def test_existing_feed_dangling_symlink_and_development_bypass_fail_before_tools(self, run):
        self.output.write_text("existing feed")
        with patch.object(sys, "argv", self.arguments()), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit): FEED.main()
        self.assertEqual(self.output.read_text(), "existing feed")
        self.output.unlink();self.output.symlink_to(self.root / "absent")
        with patch.object(sys, "argv", self.arguments()), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit): FEED.main()
        self.output.unlink()
        with patch.object(sys, "argv", self.arguments(extra=["--sviluppo"])), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit): FEED.main()
        run.assert_not_called()

    @patch.object(FEED.subprocess, "run")
    def test_public_package_rejects_private_broker_before_signature_checks(self, run):
        self.info["StudioPDFCredentialBrokerVersion"] = 1
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(self.info));self.write_zip()
        with self.assertRaisesRegex(ValueError, "accesso privato"): self.verify()
        run.assert_not_called()


if __name__ == "__main__":
    unittest.main()

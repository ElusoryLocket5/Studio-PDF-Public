<p align="center">
  <strong>English</strong> · <a href="README.it.md">Italiano</a>
</p>

<h1 align="center">
  <img src="strumenti/studio-pdf-en.svg" width="100%" alt="Studio PDF · PDF editor for macOS 13 and later · Apple silicon and Intel">
</h1>

<p align="center">
  <strong>Edit text, retouch photos and sign PDFs on your Mac.</strong><br>
  Free and open source · macOS 13+ · Apple silicon and Intel · Italian and English
</p>

<p align="center">
  <a href="https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2-universale.dmg"><img src="strumenti/scarica-mac-en.svg" width="216" alt="Download Studio PDF 2.8.2 for Mac · Universal DMG"></a>
  <a href="#whats-new-in-282"><img src="strumenti/novita-en.svg" width="184" alt="What’s new in Studio PDF 2.8.2"></a>
</p>

## Why Studio PDF?

| Task | What you can do |
| --- | --- |
| Correct a PDF | Edit a line, move a photo or group graphics. Supported edits include a visual check for changes elsewhere on the page. |
| Search a scan | Run OCR locally with Apple Vision. Review the text or make a searchable PDF. |
| Compare revisions | Use **Commento → Confronta** to spot differences in text and images, even in unsaved drafts. |
| Redact content | Mark an area under **Protezione → Crea redazione** and choose **Applica redazione** to remove content. **Sbianca** only covers it. |
| Convert multiple files | Select PDFs in Finder or run a batch from Shortcuts to compress files, extract text or export to Word, Excel and PowerPoint. |
| Keep work local | The app runs previews, searches and batch jobs in a sandbox. It needs no account and sends no diagnostic reports. |

## Get started

Open the **[universal DMG](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2-universale.dmg)**, drag **Studio PDF** to **Applications** and open it. Already installed? Choose **Studio PDF → Check for Updates…** to check for signed updates.

> [!NOTE]
> **First launch.** The app has a local signature and no Apple notarization. Verify the source and [SHA-256 checksum](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2.sha256).
> If macOS can’t verify the developer on first launch and you trust the file, use **System Settings → Privacy & Security → Open Anyway**. [Apple’s safety guide](https://support.apple.com/en-us/102445).

**Switch to English.** Choose **Studio PDF → Impostazioni… → Aspetto → English**. System dialogs follow macOS language settings.

**Try an edit.** Choose **☰ → Open Both Examples**. Select the **A-origine** tab and choose **Edit**. Double-click a line, type a correction and press <kbd>Return</kbd>. Choose **File → Save a Copy…** to save a separate PDF.

### Homebrew

The following commands install the project’s own Homebrew cask. Review it before granting trust. On older Homebrew versions without the trust command, omit the second line.

```sh
brew tap elusorylocket5/studio-pdf https://github.com/ElusoryLocket5/Studio-PDF-Public
brew trust --cask elusorylocket5/studio-pdf/studio-pdf
brew install --cask elusorylocket5/studio-pdf/studio-pdf
```

## Classic or Liquid Glass

Switch under **Studio PDF → Settings… → Appearance**. Both styles put the same tools in the same places. Click either screenshot to enlarge it.

| Classic | Liquid Glass |
| :---: | :---: |
| [![Studio PDF with the Classic toolbar](strumenti/studio-classico.png)](strumenti/studio-classico.png) | [![Studio PDF with the Liquid Glass toolbar](strumenti/studio-glass.png)](strumenti/studio-glass.png) |

## What's new in 2.8.2

- PDFs opened from Finder load in the background. For larger files, follow the progress and press Esc or Cancel to stop. The new tab appears when the first page is ready.
- Fixed a crash when choosing a PDF during a trackpad gesture. Open, Merge and Batch now use the macOS picker without interrupting gesture handling.
- Right-click selected text, pictures, graphics or compatible groups and choose Rotate Selection. Enter a custom angle in Properties. Positive values turn clockwise.
- Drag the circular handle above a photo to rotate it. Hold Shift to snap to 15° increments. Press Esc to cancel or ⌘Z to undo.
- Drag an object past the page edge to park it in the gray workspace. After reopening a PDF, use **View → Select Off-Page Object** and **View → Bring Selection Back to Page**. Off-page content stays in the file. Only the part on the page prints.
- Switch to English in Settings for the editing tools, menus, dialogs, alerts and update notifications. Document text and filenames stay in their original language.

[Full changelog](CHANGELOG.md) · [All releases and checksums](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases)

<details>
<summary><strong>Editing, signing and keyboard shortcuts</strong></summary>

| Action | How |
| --- | --- |
| Add several text boxes | **Modifica → Aggiungi testo**, press <kbd>Return</kbd> after each entry, then click the next location. <kbd>Esc</kbd> ends the tool and cancels any unconfirmed line. |
| Select and copy text | **Modifica → Seleziona testo**, drag across the words, then press <kbd>⌘C</kbd>. |
| Group or ungroup objects | Hold <kbd>⇧</kbd> while clicking. Press <kbd>⌘G</kbd> to group or <kbd>⇧⌘G</kbd> to ungroup. |
| Nudge an object | Arrow keys move it 1 point, <kbd>⇧</kbd> plus an arrow moves it 10 points. Hold <kbd>⌥</kbd> while dragging to bypass alignment guides. |
| Fill and sign | **Compila e Firma → Riconosci campi** detects compatible fields. Choose **Firma** to draw on a trackpad, iPhone or iPad. A certificate signature uses **Protezione → Firma digitale**. |
| Set up Shortcuts | Copy the script under **In lotto → Finder e Comandi Rapidi** into a **Run Shell Script** action. Pass files as arguments. |
| Save your work | <kbd>⌘S</kbd> saves the current file. <kbd>⇧⌘S</kbd> switches to a new file. <kbd>⌥⌘S</kbd> saves a copy and keeps the original open. |

</details>

<details>
<summary><strong>Privacy, recovery and limits</strong></summary>

- A diagnostic preview contains the app build, macOS major version, operation code and error code. It excludes the document, file path, signature and error message. Update checks contact GitHub.
- Recovery uses the last complete local draft. Apply pending photo edits before restarting. Optional version history is off by default and stores local copies without additional encryption.
- For a compatible read-only encrypted PDF, **Autorizza modifica…** requires the owner password and creates an **unencrypted** working copy. Its recovery drafts are also unencrypted. Digitally signed PDFs remain protected.
- Apply redactions to a copy and inspect the saved result before sharing. Redaction can remove whole objects, metadata and attachments. Automatic photo background removal requires macOS 14 or later.
- The sandbox covers specific reading and batch tasks. Editing, saving and some exports still run in the main app. See [process boundaries and resource limits](BUILD.md#isolamento-e-limiti-del-lettore).

</details>

## Build and contribute

Studio PDF uses Rust, egui, AppKit, Apple Vision and PDFium. See [build and test instructions](BUILD.md) for setup and packaging commands. For a reproducible bug report, include the app and macOS versions, steps and what you expected to happen. Use an [example document](output/pdf) instead of sharing private files or passwords.

[GNU GPL v3](LICENSE) · [Third-party notices](THIRD_PARTY.md) · [Tests](tests)

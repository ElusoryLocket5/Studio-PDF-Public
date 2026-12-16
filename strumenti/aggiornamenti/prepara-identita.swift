#!/usr/bin/env swift
// Local, one-time identity setup. Compile for review; do not run --create
// without the owner's explicit approval of the concrete Keychain changes.
// Public SDK contracts: Security/SecKey.h (SecKeyCreateRandomKey, public-key
// PKCS#1 export, RSA message signatures); SecItem.h (legacy kSecAttrAccess,
// extractability, public-key application label, explicit kSecUseKeychain);
// SecAccess.h / SecTrustedApplication.h / SecIdentity.h. No private API.
import Foundation
import Security
import CryptoKit
import Darwin

enum SetupError: Error, CustomStringConvertible {
    case message(String)
    var description: String { switch self { case .message(let value): return value } }
}
func fail(_ message: String) throws -> Never { throw SetupError.message(message) }
func checked(_ status: OSStatus, _ operation: String) throws {
    guard status == errSecSuccess else { try fail("\(operation): OSStatus \(status). Nessuna chiave viene cancellata automaticamente.") }
}
func hex<D: Sequence>(_ bytes: D) -> String where D.Element == UInt8 {
    bytes.map { String(format: "%02x", $0) }.joined()
}
func sha1(_ bytes: Data) -> String { hex(Insecure.SHA1.hash(data: bytes)) }
func sha256(_ bytes: Data) -> String { hex(SHA256.hash(data: bytes)) }

enum Settings {
    static let label = "Studio PDF Private Signing"
    static let tag = "local.studiopdf.private-signing.rsa3072.v1"
    static let application = "local.studiopdf.pilot"
    static let folder = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/StudioPDFSigning", isDirectory: true)
    static let config = folder.appendingPathComponent("public-identity.json")
    static let pending = folder.appendingPathComponent("setup-started.json")
    static let loginPaths = ["login.keychain-db", "login.keychain"].map {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Keychains/\($0)")
    }
}

struct Metadata: Codable {
    let schema: Int
    let mode: String
    let app_identifier: String
    let certificateSHA1: String
    let certificateSHA256: String
    let certificate_der: String
    let public_key_der: String
    let key_label: String
    let key_tag: String
    let public_key_label: String
    let keychain_path: String
    let certificate_common_name: String
    let createdAt: String
    let notBefore: String
    let notAfter: String
}

// Pure DER construction; no Security operations or private-key representation.
enum DER {
    static func length(_ count: Int) -> Data {
        if count < 128 { return Data([UInt8(count)]) }
        var value = count
        var bytes = [UInt8]()
        while value != 0 { bytes.insert(UInt8(value & 255), at: 0); value >>= 8 }
        return Data([0x80 | UInt8(bytes.count)] + bytes)
    }
    static func item(_ tag: UInt8, _ content: Data) -> Data {
        Data([tag]) + length(content.count) + content
    }
    static func sequence(_ items: Data...) -> Data { item(0x30, items.reduce(Data(), +)) }
    static func integer(_ input: Data) -> Data {
        var bytes = Array(input)
        while bytes.count > 1 && bytes[0] == 0 { bytes.removeFirst() }
        if bytes.isEmpty { bytes = [0] }
        if bytes[0] & 0x80 != 0 { bytes.insert(0, at: 0) }
        return item(0x02, Data(bytes))
    }
    static func base128(_ input: UInt64) -> [UInt8] {
        var value = input
        var bytes = [UInt8(value & 127)]
        value >>= 7
        while value != 0 { bytes.insert(UInt8(value & 127) | 0x80, at: 0); value >>= 7 }
        return bytes
    }
    static func oid(_ parts: [UInt64]) -> Data {
        precondition(parts.count >= 2 && parts[0] <= 2 && (parts[0] == 2 || parts[1] < 40))
        let body = base128(parts[0] * 40 + parts[1]) + parts.dropFirst(2).flatMap(base128)
        return item(0x06, Data(body))
    }
    static func bitString(_ bytes: Data, unused: UInt8 = 0) -> Data { item(0x03, Data([unused]) + bytes) }
    static let null = Data([0x05, 0x00])
    static let rsa = sequence(oid([1, 2, 840, 113549, 1, 1, 1]), null)
    static let rsaSHA256 = sequence(oid([1, 2, 840, 113549, 1, 1, 11]), null)
    static func name(_ commonName: String) -> Data {
        sequence(item(0x31, sequence(oid([2, 5, 4, 3]), item(0x0c, Data(commonName.utf8)))))
    }
    static func time(_ date: Date) -> Data {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        let year = formatter.calendar.component(.year, from: date)
        formatter.dateFormat = year >= 1950 && year < 2050 ? "yyMMddHHmmss'Z'" : "yyyyMMddHHmmss'Z'"
        return item(year >= 1950 && year < 2050 ? 0x17 : 0x18, Data(formatter.string(from: date).utf8))
    }
    static func ext(_ oidParts: [UInt64], critical: Bool, value: Data) -> Data {
        let body = oid(oidParts) + (critical ? Data([0x01, 0x01, 0xff]) : Data()) + item(0x04, value)
        return item(0x30, body)
    }
    static func certificateBody(publicPKCS1: Data, serial: Data, before: Date, after: Date) -> Data {
        let subject = name(Settings.label)
        let extensions = sequence(
            ext([2, 5, 29, 19], critical: true, value: sequence()), // CA=false
            ext([2, 5, 29, 15], critical: true, value: bitString(Data([0x80]), unused: 7)), // digitalSignature
            ext([2, 5, 29, 37], critical: false, value: sequence(oid([1, 3, 6, 1, 5, 5, 7, 3, 3])))) // codeSigning
        return sequence(item(0xa0, integer(Data([2]))), integer(serial), rsaSHA256,
                        subject, sequence(time(before), time(after)), subject,
                        sequence(rsa, bitString(publicPKCS1)), item(0xa3, extensions))
    }
}

func privateDirectory(_ url: URL) throws {
    let manager = FileManager.default
    if !manager.fileExists(atPath: url.path) {
        try manager.createDirectory(at: url, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    }
    var info = stat()
    guard lstat(url.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR,
          info.st_uid == geteuid(), info.st_mode & 0o777 == 0o700 else {
        try fail("Cartella identità non privata o non regolare: richiesti proprietario corrente e modo 0700.")
    }
}
func syncFolder(_ folder: URL) throws {
    let fd = open(folder.path, O_RDONLY | O_NOFOLLOW)
    guard fd >= 0 else { try fail("Apertura cartella per sincronizzazione fallita.") }
    defer { close(fd) }
    guard fsync(fd) == 0 else { try fail("Sincronizzazione cartella identità fallita.") }
}
func writeNew(_ bytes: Data, to url: URL) throws {
    let fd = open(url.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode_t(0o600))
    guard fd >= 0 else { try fail("File già presente o non creabile: \(url.lastPathComponent). Nessuna sovrascrittura.") }
    defer { close(fd) }
    try bytes.withUnsafeBytes { buffer in
        var offset = 0
        while offset < buffer.count {
            let count = Darwin.write(fd, buffer.baseAddress!.advanced(by: offset), buffer.count - offset)
            if count < 0 && errno == EINTR { continue }
            guard count > 0 else { try fail("Scrittura dei soli dati pubblici fallita.") }
            offset += count
        }
    }
    guard fsync(fd) == 0 else { try fail("Sincronizzazione dei dati pubblici fallita.") }
}
func readPublic(_ url: URL) throws -> Data {
    var info = stat()
    guard lstat(url.path, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
          info.st_uid == geteuid(), info.st_nlink == 1, info.st_size <= 131_072 else {
        try fail("File pubblico assente, non regolare o troppo grande: \(url.lastPathComponent).")
    }
    return try Data(contentsOf: url, options: [.mappedIfSafe])
}
func publicConfiguration() throws -> (Metadata, Data) {
    let metadata = try JSONDecoder().decode(Metadata.self, from: readPublic(Settings.config))
    guard metadata.schema == 1, metadata.mode == "local", metadata.app_identifier == Settings.application,
          metadata.key_label == Settings.label, metadata.key_tag == Settings.tag,
          metadata.certificate_common_name == Settings.label,
          Settings.loginPaths.contains(where: { $0.path == metadata.keychain_path }),
          metadata.certificate_der == "certificate.der", metadata.public_key_der == "public-key.der" else {
        try fail("Configurazione esistente diversa: nessuna rotazione o sovrascrittura automatica.")
    }
    let certificate = try readPublic(Settings.folder.appendingPathComponent(metadata.certificate_der))
    guard sha1(certificate) == metadata.certificateSHA1, sha256(certificate) == metadata.certificateSHA256 else {
        try fail("Fingerprint pubblico diverso dalla configurazione: identità non modificata.")
    }
    return (metadata, certificate)
}

func existingLogin() throws -> (SecKeychain, String) {
    // Explicit existing file-based login keychain. No Create, SetDefault,
    // SetSearchList or trust-settings API is used anywhere in this program.
    guard let path = Settings.loginPaths.first(where: { FileManager.default.fileExists(atPath: $0.path) }) else {
        try fail("Portachiavi login esistente non trovato nel percorso standard; nessun portachiavi viene creato.")
    }
    var file = stat()
    guard lstat(path.path, &file) == 0, file.st_mode & S_IFMT == S_IFREG,
          file.st_uid == geteuid(), file.st_nlink == 1, file.st_mode & 0o022 == 0 else {
        try fail("Il login deve essere un file regolare del proprietario, senza symlink o scrittura per altri utenti.")
    }
    var keychain: SecKeychain?
    try checked(path.path.withCString { SecKeychainOpen($0, &keychain) }, "Apri Portachiavi login esistente")
    guard let keychain else { try fail("Riferimento Portachiavi login assente.") }
    var status: SecKeychainStatus = 0
    try checked(SecKeychainGetStatus(keychain, &status), "Verifica Portachiavi login esistente")
    return (keychain, path.path)
}
func keyQuery(_ keychain: SecKeychain) -> [String: Any] {
    [kSecClass as String: kSecClassKey, kSecAttrKeyClass as String: kSecAttrKeyClassPrivate,
     kSecAttrApplicationTag as String: Data(Settings.tag.utf8), kSecMatchSearchList as String: [keychain]]
}
func ensureAbsent(_ query: [String: Any], label: String) throws {
    var query = query
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    let status = SecItemCopyMatching(query as CFDictionary, nil)
    guard status == errSecItemNotFound else {
        if status == errSecSuccess { try fail("\(label) già presente senza configurazione completa. Esame manuale richiesto; non genero o elimino altre chiavi.") }
        try checked(status, "Preflight \(label)")
        try fail("Preflight non concluso.")
    }
}
func restrictedAccess() throws -> SecAccess {
    var application: SecTrustedApplication?
    try checked(SecTrustedApplicationCreateFromPath("/usr/bin/codesign", &application), "Riferimento codesign")
    guard let application else { try fail("Trusted application codesign assente.") }
    var access: SecAccess?
    try checked(SecAccessCreate(Settings.label as CFString, [application] as CFArray, &access), "ACL codesign")
    guard let access else { try fail("ACL assente.") }
    return access
}
func verifyStoredKey(_ keychain: SecKeychain) throws -> String {
    var query = keyQuery(keychain)
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    try checked(SecItemCopyMatching(query as CFDictionary, &result), "Metadati chiave persistente")
    guard let attributes = result as? [String: Any],
          (attributes[kSecAttrKeySizeInBits as String] as? NSNumber)?.intValue == 3072,
          let publicLabel = attributes[kSecAttrApplicationLabel as String] as? Data,
          !publicLabel.isEmpty else {
        try fail("Non verificata chiave RSA 3072 non esportabile con etichetta pubblica. Chiave trattenuta per esame manuale.")
    }
    return hex(publicLabel)
}
func storedKeyReference(_ keychain: SecKeychain) throws -> SecKey {
    var query = keyQuery(keychain)
    query[kSecReturnRef as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    try checked(SecItemCopyMatching(query as CFDictionary, &result), "Riferimento opaco alla sola chiave di firma")
    guard let result, CFGetTypeID(result) == SecKeyGetTypeID() else { try fail("Riferimento alla chiave di firma assente.") }
    return unsafeBitCast(result, to: SecKey.self)
}
@_silgen_name("studio_signing_verify_key")
func nativeVerifyKeyMetadata(_ key: SecKey) -> Int32
func verifyKeyHeader(_ key: SecKey) throws {
    // The legacy query omits extractability. Inspect ONLY the public header of
    // the opaque reference; never read KeyData or export the private key.
    try checked(nativeVerifyKeyMetadata(key), "Verifica header pubblico: riferimento RSA 3072 non esportabile")
}
func inspectPublicMetadata() throws {
    let (keychain, _) = try existingLogin()
    var query = keyQuery(keychain)
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var result: CFTypeRef?
    try checked(SecItemCopyMatching(query as CFDictionary, &result), "Soli attributi della chiave di firma")
    guard let attributes = result as? [String: Any] else { try fail("Attributi pubblici assenti.") }
    for key in [kSecAttrKeyType, kSecAttrKeySizeInBits, kSecAttrIsExtractable, kSecAttrIsSensitive, kSecAttrCanSign, kSecAttrApplicationLabel] {
        guard let value = attributes[key as String] else { print("\(key): assente"); continue }
        if let data = value as? Data { print("\(key): dati pubblici \(data.count) byte, SHA256 \(sha256(data))") }
        else { print("\(key): \(value) [\(type(of: value))]") }
    }
    try verifyKeyHeader(storedKeyReference(keychain))
    print("Header pubblico: riferimento opaco RSA 3072, non esportabile verificato.")
}
func verifyExisting(_ keychain: SecKeychain, metadata: Metadata, certificate: Data) throws {
    guard let cert = SecCertificateCreateWithData(nil, certificate as CFData) else { try fail("Certificato pubblico esistente non valido.") }
    guard SecCertificateCopySubjectSummary(cert) as String? == Settings.label else { try fail("Nome del certificato pubblico diverso.") }
    let query: [String: Any] = [kSecClass as String: kSecClassCertificate,
        kSecMatchSearchList as String: [keychain], kSecAttrLabel as String: Settings.label,
        kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitAll]
    var result: CFTypeRef?
    try checked(SecItemCopyMatching(query as CFDictionary, &result), "Certificato esistente in sola lettura")
    guard let certificates = result as? [Data], certificates.count == 1,
          let stored = certificates.first, sha1(stored) == metadata.certificateSHA1,
          sha256(stored) == metadata.certificateSHA256 else {
        try fail("Certificato login diverso o assente: nessuna rotazione automatica.")
    }
}

func plan() throws {
    // Filesystem, JSON and public hashes only. No Security API is called here.
    print("PIANO SOLTANTO: nessuna operazione Portachiavi, firma o impostazione di fiducia.")
    print("Destinazione pubblica: \(Settings.config.path)")
    print("--create: login già esistente; RSA 3072 persistente non esportabile; etichetta \(Settings.label).")
    print("ACL automatica limitata a /usr/bin/codesign; firma del certificato può chiedere autorizzazione nativa.")
    print("Certificato X.509 v3 autofirmato SHA-256, digitalSignature/codeSigning, validità 20 anni.")
    print("Scrive solo certificato, chiave PUBBLICA e metadati/fingerprint; nessuna chiave privata viene esportata.")
    print("Configurazione o elementi preesistenti: verifica oppure stop, nessuna cancellazione/rotazione automatica.")
    if FileManager.default.fileExists(atPath: Settings.config.path) {
        let (metadata, _) = try publicConfiguration()
        print("Configurazione pubblica esistente coerente, SHA-256: \(metadata.certificateSHA256).")
    }
}

func create(retryEmpty: Bool = false, resumeExisting: Bool = false) throws {
    try privateDirectory(Settings.folder)
    let lockPath = Settings.folder.appendingPathComponent("setup.lock")
    let lock = open(lockPath.path, O_RDWR | O_CREAT | O_NOFOLLOW, mode_t(0o600))
    guard lock >= 0 else { try fail("Lock di setup non disponibile.") }
    defer { close(lock) }
    var info = stat()
    guard fstat(lock, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
          info.st_uid == geteuid(), info.st_nlink == 1, flock(lock, LOCK_EX | LOCK_NB) == 0 else {
        try fail("Setup già in corso o lock non sicuro.")
    }
    if FileManager.default.fileExists(atPath: Settings.config.path) {
        let (metadata, certificate) = try publicConfiguration()
        let (keychain, path) = try existingLogin()
        guard path == metadata.keychain_path else { try fail("Percorso login diverso dalla configurazione: nessuna modifica.") }
        try verifyExisting(keychain, metadata: metadata, certificate: certificate)
        print("Identità esistente verificata in sola lettura, nessuna modifica. SHA-256 \(metadata.certificateSHA256)")
        return
    }
    for filename in ["certificate.der", "public-key.der"] {
        guard !FileManager.default.fileExists(atPath: Settings.folder.appendingPathComponent(filename).path) else {
            try fail("Setup parziale presente (\(filename)). Conservato: esaminare manualmente prima di riprovare.")
        }
    }
    let (keychain, keychainPath) = try existingLogin()
    if !resumeExisting {
        try ensureAbsent(keyQuery(keychain), label: "Chiave \(Settings.label)")
        try ensureAbsent([kSecClass as String: kSecClassKey, kSecAttrLabel as String: Settings.label,
                          kSecMatchSearchList as String: [keychain]], label: "Etichetta chiave")
    }
    try ensureAbsent([kSecClass as String: kSecClassCertificate, kSecAttrLabel as String: Settings.label,
                      kSecMatchSearchList as String: [keychain]], label: "Certificato")
    if FileManager.default.fileExists(atPath: Settings.pending.path) {
        guard retryEmpty || resumeExisting else { try fail("Tentativo precedente presente: usare --retry-empty soltanto senza chiavi, oppure --resume-existing per completare la stessa chiave.") }
        _ = try readPublic(Settings.pending)
        let history = Settings.folder.appendingPathComponent("attempt-\(UUID().uuidString).json")
        try FileManager.default.moveItem(at: Settings.pending, to: history)
        try syncFolder(Settings.folder)
    }
    let started: [String: Any] = ["schema": 1, "key_label": Settings.label, "key_tag": Settings.tag,
                                "keychain_path": keychainPath,
                                "phase": "approved-create-started", "createdAt": ISO8601DateFormatter().string(from: Date())]
    try writeNew(JSONSerialization.data(withJSONObject: started, options: [.prettyPrinted, .sortedKeys]), to: Settings.pending)
    try syncFolder(Settings.folder)
    let access = try restrictedAccess()
    // kSecAttrAccess and kSecUseKeychain are top-level for the legacy macOS
    // backend. No Data Protection/Synchronizable/AccessControl API is selected.
    let attributes: [String: Any] = [
        kSecAttrKeyType as String: kSecAttrKeyTypeRSA, kSecAttrKeySizeInBits as String: 3072,
        kSecUseKeychain as String: keychain, kSecAttrAccess as String: access,
        kSecUseDataProtectionKeychain as String: false,
        // The file-based macOS backend reads extractability at the top level;
        // RSA does not support DERIVE usage, including on the public key.
        kSecAttrIsExtractable as String: false, kSecAttrCanDerive as String: false,
        kSecPrivateKeyAttrs as String: [kSecAttrIsPermanent as String: true,
            kSecAttrApplicationTag as String: Data(Settings.tag.utf8), kSecAttrLabel as String: Settings.label,
            kSecAttrIsExtractable as String: false, kSecAttrIsSensitive as String: true,
            kSecAttrCanSign as String: true, kSecAttrCanDecrypt as String: false,
            kSecAttrCanUnwrap as String: false, kSecAttrCanDerive as String: false],
        kSecPublicKeyAttrs as String: [kSecAttrIsPermanent as String: false,
            kSecAttrCanVerify as String: true, kSecAttrCanEncrypt as String: false,
            kSecAttrCanSign as String: false, kSecAttrCanDerive as String: false]
    ]
    var error: Unmanaged<CFError>?
    let privateKey: SecKey
    if resumeExisting {
        privateKey = try storedKeyReference(keychain)
    } else {
        guard let generated = SecKeyCreateRandomKey(attributes as CFDictionary, &error) else {
            let code = error.map { CFErrorGetCode($0.takeRetainedValue()) } ?? 0
            try fail("Generazione nativa fallita, CFError \(code). Verificare manualmente l’etichetta; nessuna chiave eliminata.")
        }
        privateKey = generated
    }
    try verifyKeyHeader(privateKey)
    let publicLabel = try verifyStoredKey(keychain)
    guard let publicKey = SecKeyCopyPublicKey(privateKey),
          let publicData = SecKeyCopyExternalRepresentation(publicKey, &error) as Data? else {
        try fail("Lettura della sola chiave pubblica fallita. Chiave privata conservata nel login.")
    }
    var serial = [UInt8](repeating: 0, count: 20)
    try checked(SecRandomCopyBytes(kSecRandomDefault, serial.count, &serial), "Seriale pubblico casuale")
    serial[0] = max(1, serial[0] & 0x7f)
    let before = Date().addingTimeInterval(-300)
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(secondsFromGMT: 0)!
    guard let after = calendar.date(byAdding: .year, value: 20, to: before) else { try fail("Validità certificato non calcolabile.") }
    let body = DER.certificateBody(publicPKCS1: publicData, serial: Data(serial), before: before, after: after)
    let algorithm = SecKeyAlgorithm.rsaSignatureMessagePKCS1v15SHA256
    guard SecKeyIsAlgorithmSupported(privateKey, .sign, algorithm),
          let signature = SecKeyCreateSignature(privateKey, algorithm, body as CFData, &error) as Data?,
          SecKeyVerifySignature(publicKey, algorithm, body as CFData, signature as CFData, &error) else {
        try fail("Firma/verifica nativa del certificato fallita. Chiave privata conservata, nessuna esportazione.")
    }
    // Reassert the restricted ACL after the one-time self-sign operation,
    // including after any owner-approved access dialog during that operation.
    let finalAccess = try restrictedAccess()
    try checked(SecItemUpdate(keyQuery(keychain) as CFDictionary,
                              [kSecAttrAccess as String: finalAccess] as CFDictionary), "Ripristino ACL codesign esclusiva")
    guard try verifyStoredKey(keychain) == publicLabel else { try fail("Etichetta pubblica della chiave cambiata.") }
    let certificateData = DER.sequence(body, DER.rsaSHA256, DER.bitString(signature))
    guard let certificate = SecCertificateCreateWithData(nil, certificateData as CFData),
          let parsedKey = SecCertificateCopyKey(certificate),
          let parsedPublic = SecKeyCopyExternalRepresentation(parsedKey, &error) as Data?, parsedPublic == publicData else {
        try fail("X.509 o chiave pubblica non validi. Chiave privata conservata per esame manuale.")
    }
    try checked(SecItemAdd([kSecClass as String: kSecClassCertificate,
                           kSecValueRef as String: certificate, kSecUseKeychain as String: keychain,
                           kSecAttrLabel as String: Settings.label] as CFDictionary, nil), "Aggiungi solo certificato pubblico al login")
    var identity: SecIdentity?
    try checked(SecIdentityCreateWithCertificate(keychain, certificate, &identity), "Associazione certificato/chiave persistente")
    guard identity != nil else { try fail("Identità non associata. Certificato e chiave conservati, nessuna rotazione.") }
    let formatter = ISO8601DateFormatter()
    let metadata = Metadata(schema: 1, mode: "local", app_identifier: Settings.application,
        certificateSHA1: sha1(certificateData), certificateSHA256: sha256(certificateData),
        certificate_der: "certificate.der", public_key_der: "public-key.der", key_label: Settings.label,
        key_tag: Settings.tag, public_key_label: publicLabel, keychain_path: keychainPath,
        certificate_common_name: Settings.label, createdAt: formatter.string(from: Date()),
        notBefore: formatter.string(from: before), notAfter: formatter.string(from: after))
    try writeNew(certificateData, to: Settings.folder.appendingPathComponent(metadata.certificate_der))
    try writeNew(DER.sequence(DER.rsa, DER.bitString(publicData)), to: Settings.folder.appendingPathComponent(metadata.public_key_der))
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    let temporary = Settings.folder.appendingPathComponent(".public-identity-\(UUID().uuidString).json")
    try writeNew(encoder.encode(metadata), to: temporary)
    // Commit the public configuration last; partial setup never triggers a new key.
    guard renamex_np(temporary.path, Settings.config.path, UInt32(RENAME_EXCL)) == 0 else { try fail("Commit dei metadati pubblici fallito o configurazione già presente; setup conservato.") }
    try syncFolder(Settings.folder)
    try FileManager.default.removeItem(at: Settings.pending)
    try syncFolder(Settings.folder)
    print("Identità locale creata. Solo dati pubblici in \(Settings.config.path)")
    print("Certificato SHA-1: \(metadata.certificateSHA1)")
    print("Certificato SHA-256: \(metadata.certificateSHA256)")
}

do {
    let arguments = Array(CommandLine.arguments.dropFirst())
    if arguments.isEmpty || arguments == ["--plan"] {
        try plan()
    } else if arguments == ["--inspect"] {
        try inspectPublicMetadata()
    } else if arguments == ["--create"] || arguments == ["--create", "--retry-empty"] || arguments == ["--create", "--resume-existing"] {
        guard geteuid() != 0 else { try fail("Eseguire come proprietario del login, mai con sudo.") }
        try create(retryEmpty: arguments.contains("--retry-empty"), resumeExisting: arguments.contains("--resume-existing"))
    } else {
        try fail("Uso: prepara-identita.swift --plan | --create. Default: piano senza API Security.")
    }
} catch {
    fputs("\(error)\n", stderr)
    exit(1)
}

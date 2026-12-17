// Anonymous public Sparkle updater. No credential provider, Keychain access,
// broker or authentication transport. A one-use IPv4 loopback endpoint serves
// only the pinned, verified public ZIP to the bundled Sparkle downloader.
import AppKit
import Foundation
import CryptoKit
import Network
import CFNetwork
import Sparkle
import UserNotifications

private func failure(_ text: String) -> NSError {
    NSError(domain: "StudioPDFUpdates", code: 1, userInfo: [NSLocalizedDescriptionKey: text])
}

private enum PublicUpdatePolicy {
    static let repository = "ElusoryLocket5/Studio-PDF-Public"
    static let feed = URL(string: "https://raw.githubusercontent.com/\(repository)/main/updates/appcast.xml")!
    // Independent of the mutable bundle metadata. Any deliberate key rotation
    // must ship in a bridge update verified by the preceding production key.
    static let signingKey = "9/oWq8876b3qNEA2PChIVZqrcGBg++///ZhRIVV3AIA="
    static let maximumArchive: UInt64 = 128 * 1024 * 1024
    static func feedAllowed(_ url: URL?) -> Bool { url?.absoluteString == feed.absoluteString }
    static func archiveAllowed(_ url: URL?) -> Bool {
        guard let url, let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == "https", parts.host == "github.com", parts.port == nil,
              parts.user == nil, parts.password == nil, parts.query == nil, parts.fragment == nil,
              parts.percentEncodedPath == parts.path else { return false }
        let components = parts.path.components(separatedBy: "/")
        guard components.count == 7, components[0].isEmpty,
              components[1] == "ElusoryLocket5", components[2] == "Studio-PDF-Public",
              components[3] == "releases", components[4] == "download",
              components[5].range(of: "^v[0-9]+\\.[0-9]+\\.[0-9]+(?:-rc\\.[1-9][0-9]*)?$", options: .regularExpression) != nil,
              components[6].range(of: "^Studio-PDF-[A-Za-z0-9][A-Za-z0-9._-]{0,170}\\.zip$", options: .regularExpression) != nil,
              !components[6].contains("..") else { return false }
        return true
    }
    static func configurationAllowed(_ info: [String: Any]) -> Bool {
        guard info["StudioPDFUpdateChannel"] as? String == "public",
              info["CFBundleIdentifier"] as? String == "local.studiopdf.pilot",
              let feedString = info["SUFeedURL"] as? String, feedAllowed(URL(string: feedString)),
              info["SURequireSignedFeed"] as? Bool == true,
              info["SUVerifyUpdateBeforeExtraction"] as? Bool == true,
              info["SURequireFeedBundleIdentifier"] as? Bool == true,
              (info["SUSignedFeedFailureExpirationInterval"] as? NSNumber)?.doubleValue == 0,
              let key = info["SUPublicEDKey"] as? String,
              key == signingKey, let bytes = Data(base64Encoded: key),
              bytes.count == 32, bytes.base64EncodedString() == key else { return false }
        return true
    }
    static func signatureAllowed(_ value: String?) -> Bool {
        guard let value, let data = Data(base64Encoded: value), data.count == 64,
              data.base64EncodedString() == value else { return false }
        return true
    }
    static func itemAllowed(url: URL?, length: UInt64, delta: Bool, signature: String?, installation: String) -> Bool {
        archiveAllowed(url) && length > 0 && length <= maximumArchive && !delta
            && signatureAllowed(signature) && installation == "application"
    }
    static func itemAllowed(_ item: SUAppcastItem) -> Bool {
        let enclosure = item.propertiesDictionary["enclosure"] as? [String: Any]
        return itemAllowed(url: item.fileURL, length: item.contentLength,
            delta: item.isDeltaUpdate || item.deltaUpdates?.isEmpty == false,
            signature: enclosure?["sparkle:edSignature"] as? String,
            installation: item.installationType) && !item.isInformationOnlyUpdate
    }
    static func stripAuthentication(_ request: NSMutableURLRequest) {
        for header in ["Authorization", "Proxy-Authorization", "Cookie"] { request.setValue(nil, forHTTPHeaderField: header) }
        request.httpShouldHandleCookies = false
    }
}

/// Identity comes exclusively from Sparkle's signed, policy-checked enclosure.
private struct SignedArchive: Equatable {
    let source: URL
    let size: Int
    let signature: Data
    let build: String

    init?(_ item: SUAppcastItem) {
        guard PublicUpdatePolicy.itemAllowed(item), let url = item.fileURL,
              let enclosure = item.propertiesDictionary["enclosure"] as? [String: Any],
              let encoded = enclosure["sparkle:edSignature"] as? String,
              let raw = Data(base64Encoded: encoded), raw.count == 64 else { return nil }
        source = url; size = Int(item.contentLength); signature = raw; build = item.versionString
    }
    func verify(_ data: Data) -> VerifiedArchive? {
        guard data.count == size, let bytes = Data(base64Encoded: PublicUpdatePolicy.signingKey),
              let key = try? Curve25519.Signing.PublicKey(rawRepresentation: bytes),
              key.isValidSignature(signature, for: data) else { return nil }
        return VerifiedArchive(archive: self, body: data)
    }
    struct VerifiedArchive {
        let archive: SignedArchive
        let body: Data
        fileprivate init(archive: SignedArchive, body: Data) { self.archive = archive; self.body = body }
    }
}

/// A serial URLSession data delegate, never a download task. No unverified ZIP
/// is written to a file, cached, or made available to Sparkle.
private final class ArchiveFetch: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let archive: SignedArchive
    private let progress: (UInt64) -> Void
    private let completion: (SignedArchive.VerifiedArchive?) -> Void
    private var body = Data()
    private var redirects = 0
    private var accepted = false

    init(_ archive: SignedArchive, progress: @escaping (UInt64) -> Void,
         completion: @escaping (SignedArchive.VerifiedArchive?) -> Void) {
        self.archive = archive; self.progress = progress; self.completion = completion
    }

    static func configuration() -> URLSessionConfiguration {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil; config.urlCredentialStorage = nil
        config.httpCookieStorage = nil; config.httpShouldSetCookies = false
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.timeoutIntervalForRequest = 30; config.timeoutIntervalForResource = 300
        config.connectionProxyDictionary = [:]
        return config
    }
    func start() -> URLSession {
        let queue = OperationQueue(); queue.maxConcurrentOperationCount = 1
        let session = URLSession(configuration: Self.configuration(), delegate: self, delegateQueue: queue)
        session.dataTask(with: Self.request(archive.source)).resume()
        return session
    }
    private static func request(_ url: URL) -> URLRequest {
        var request = URLRequest(url: url)
        request.httpShouldHandleCookies = false
        request.setValue("application/octet-stream", forHTTPHeaderField: "Accept")
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        return request
    }
    static func allowedDestination(_ url: URL) -> Bool {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == "https", parts.port == nil, parts.user == nil,
              parts.password == nil, parts.fragment == nil,
              ["release-assets.githubusercontent.com", "objects.githubusercontent.com"].contains(parts.host ?? "")
        else { return false }
        return parts.percentEncodedPath.hasPrefix("/github-production-release-asset/")
    }
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        redirects += 1
        guard redirects == 1, response.url == archive.source,
              let url = request.url, Self.allowedDestination(url) else {
            completionHandler(nil); return
        }
        completionHandler(Self.request(url))
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didReceive challenge: URLAuthenticationChallenge,
                    completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
        completionHandler(challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust
            ? .performDefaultHandling : .cancelAuthenticationChallenge, nil)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard !accepted, let http = response as? HTTPURLResponse, http.statusCode == 200,
              let url = response.url, url == archive.source || Self.allowedDestination(url),
              response.expectedContentLength == -1 || response.expectedContentLength == Int64(archive.size),
              (http.value(forHTTPHeaderField: "Content-Encoding") ?? "identity").lowercased() == "identity"
        else { completionHandler(.cancel); return }
        body.reserveCapacity(archive.size); accepted = true; completionHandler(.allow)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard accepted, data.count <= archive.size - body.count else {
            accepted = false; dataTask.cancel(); return
        }
        body.append(data)
        let count = UInt64(data.count)
        DispatchQueue.main.async { [progress] in progress(count) }
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        defer { session.finishTasksAndInvalidate() }
        let verified = error == nil && accepted ? archive.verify(body) : nil
        body = Data()
        DispatchQueue.main.async { [completion] in completion(verified) }
    }
}

/// Sparkle 2.11 accepts only HTTP(S). One IPv4 loopback connection receives the
/// already verified bytes. The source URL, signed parameters and archive remain
/// private to this process until the fixed-length handoff to Sparkle.
// Every NW callback and operation on this object is confined to the main queue.
private final class ArchiveHandoff: @unchecked Sendable {
    private let verified: SignedArchive.VerifiedArchive
    private let path: String
    private var listener: NWListener?
    private var connection: NWConnection?
    private var endpoint: URL?
    private var ready: ((Bool) -> Void)?
    private var deadline: DispatchWorkItem?
    private var header = Data()
    private var offered = false
    init(_ verified: SignedArchive.VerifiedArchive) {
        self.verified = verified
        path = "/" + UUID().uuidString + "/" + verified.archive.source.lastPathComponent
    }
    static func directOnly(_ url: URL) -> Bool {
        guard let settings = CFNetworkCopySystemProxySettings()?.takeRetainedValue(),
              let proxies = CFNetworkCopyProxiesForURL(url as CFURL, settings).takeRetainedValue() as? [[String: Any]],
              proxies.count == 1, let type = proxies.first?[kCFProxyTypeKey as String] as? String
        else { return false }
        return type == kCFProxyTypeNone as String
    }
    func start(_ completion: @escaping (Bool) -> Void) {
        dispatchPrecondition(condition: .onQueue(.main))
        ready = completion
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        parameters.requiredInterfaceType = .loopback
        guard let server = try? NWListener(using: parameters) else { stop(); return }
        listener = server
        server.newConnectionLimit = 1
        server.stateUpdateHandler = { [weak self, weak server] state in
            guard let self, let server, self.listener === server else { return }
            switch state {
            case .ready:
                guard let port = server.port,
                      let url = URL(string: "http://127.0.0.1:\(port.rawValue)\(self.path)"),
                      Self.directOnly(url) else { self.stop(); return }
                self.endpoint = url
                let callback = self.ready; self.ready = nil; callback?(true)
            case .failed, .cancelled: self.stop()
            default: break
            }
        }
        server.newConnectionHandler = { [weak self] connection in
            guard let self, self.listener != nil, self.offered, self.connection == nil,
                  case let .hostPort(.ipv4(peer), _) = connection.endpoint,
                  peer.rawValue == IPv4Address.loopback.rawValue else { connection.cancel(); self?.stop(); return }
            self.listener?.cancel(); self.listener = nil
            self.connection = connection
            connection.start(queue: .main)
            self.read()
        }
        let timeout = DispatchWorkItem { [weak self] in self?.stop() }
        deadline = timeout
        DispatchQueue.main.asyncAfter(deadline: .now() + 30, execute: timeout)
        server.start(queue: .main)
    }
    func take(_ archive: SignedArchive) -> URL? {
        dispatchPrecondition(condition: .onQueue(.main))
        guard !offered, archive == verified.archive, let endpoint, Self.directOnly(endpoint),
              listener != nil else { return nil }
        offered = true
        return endpoint
    }
    private func read() {
        connection?.receive(minimumIncompleteLength: 1, maximumLength: 8192 - header.count) {
            [weak self] data, _, done, error in
            guard let self else { return }
            guard error == nil, let data, !data.isEmpty else { self.stop(); return }
            self.header.append(data)
            guard self.header.range(of: Data("\r\n\r\n".utf8)) != nil else {
                if done || self.header.count >= 8192 { self.stop() } else { self.read() }
                return
            }
            guard let port = self.endpoint?.port, let raw = String(data: self.header, encoding: .ascii),
                  Self.validRequest(raw, path: self.path, port: port) else { self.stop(); return }
            let response = "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: \(self.verified.body.count)\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            self.connection?.send(content: Data(response.utf8), completion: .contentProcessed { [weak self] err in
                if err == nil { self?.send(0) } else { self?.stop() }
            })
        }
    }
    static func validRequest(_ raw: String, path: String, port: Int) -> Bool {
        guard raw.hasSuffix("\r\n\r\n") else { return false }
        let lines = String(raw.dropLast(2)).components(separatedBy: "\r\n")
        guard lines.first == "GET \(path) HTTP/1.1" else { return false }
        var host = false
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":"), colon != line.startIndex else { return false }
            let name = line[..<colon].lowercased()
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            switch name {
            case "host":
                guard !host, value == "127.0.0.1:\(port)" else { return false }
                host = true
            case "transfer-encoding", "authorization", "proxy-authorization", "origin", "range": return false
            case "content-length": if value != "0" { return false }
            default: break
            }
        }
        return host
    }
    private func send(_ offset: Int) {
        let end = min(offset + 256 * 1024, verified.body.count)
        let final = end == verified.body.count
        connection?.send(content: verified.body.subdata(in: offset..<end),
                         contentContext: final ? .finalMessage : .defaultMessage, isComplete: true,
                         completion: .contentProcessed { [weak self] error in
            if error != nil || final { self?.stop() } else { self?.send(end) }
        })
    }
    func stop() {
        dispatchPrecondition(condition: .onQueue(.main))
        deadline?.cancel(); deadline = nil
        listener?.cancel(); listener = nil
        connection?.cancel(); connection = nil; endpoint = nil
        let callback = ready; ready = nil; callback?(false)
    }
}

private final class InstallConsent {
    private var accepted = false
    func record(_ choice: SPUUserUpdateChoice) { accepted = choice == .install }
    func reset() { accepted = false }
    func consume() -> Bool { let value = accepted; accepted = false; return value }
    static func probe() -> Bool {
        let consent = InstallConsent()
        guard !consent.consume() else { return false }
        consent.record(.dismiss)
        guard !consent.consume() else { return false }
        consent.record(.install)
        guard consent.consume(), !consent.consume() else { return false }
        consent.record(.install); consent.reset()
        guard !consent.consume() else { return false }
        consent.record(.skip)
        return !consent.consume()
    }
}

/// Main-queue ownership of a single, consented transfer. The generation check
/// rejects callbacks from older, cancelled tasks. No automatic retry.
@MainActor private final class ArchiveTransfer {
    enum Outcome { case ready, cancelled, failed }
    private var generation: UUID?
    private var session: URLSession?
    private var handoff: ArchiveHandoff?
    private var completed: ((Outcome) -> Void)?
    var validConfiguration: () -> Bool = { false }
    var reportFailure: () -> Void = {}

    func begin(_ item: SUAppcastItem, progress: @escaping (UInt64) -> Void,
               completion: @escaping (Outcome) -> Void) {
        guard generation == nil, validConfiguration(), let archive = SignedArchive(item)
        else { completion(.failed); return }
        let id = UUID()
        generation = id; completed = completion
        let fetch = ArchiveFetch(archive, progress: { [weak self] count in
            if self?.generation == id { progress(count) }
        }, completion: { [weak self] verified in
            guard let self, self.generation == id else { return }
            self.session = nil
            guard let verified, self.validConfiguration() else { self.finish(.failed); return }
            let local = ArchiveHandoff(verified)
            self.handoff = local
            local.start { [weak self] ready in
                guard let self, self.generation == id else { return }
                self.finish(ready && self.validConfiguration() ? .ready : .failed)
            }
        })
        session = fetch.start()
    }
    private func finish(_ result: Outcome) {
        let callback = completed; completed = nil
        if result != .ready {
            generation = nil
            session?.invalidateAndCancel(); session = nil
            handoff?.stop(); handoff = nil
        }
        callback?(result)
    }
    func cancel() { finish(.cancelled) }
    func redirect(_ item: SUAppcastItem, request: NSMutableURLRequest) {
        PublicUpdatePolicy.stripAuthentication(request)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        let requested = request.url
        // Explicit rejection before network dispatch, including all unexpected
        // scheduled, repeated, or stale download requests.
        request.url = URL(string: "about:blank")!
        guard validConfiguration(), let archive = SignedArchive(item), requested == archive.source,
              request.httpMethod == "GET", let url = handoff?.take(archive) else { cancel(); return }
        request.url = url
    }
}

// Honor one click. Delay Sparkle's install reply until the ZIP has been verified,
// keeping its standard progress window and cancel action during the first phase.
private final class OneClickUserDriver: SPUStandardUserDriver {
    private let consent = InstallConsent()
    var transfer: ArchiveTransfer?
    private var showingProgress = false
    private var cancelHandoff: (() -> Void)?

    override func showUpdateFound(with item: SUAppcastItem, state: SPUUserUpdateState, reply: @escaping (SPUUserUpdateChoice) -> Void) {
        consent.reset()
        super.showUpdateFound(with: item, state: state) { [weak self] choice in
            guard let self, let transfer = self.transfer else { reply(.dismiss); return }
            guard choice == .install, state.stage == .notDownloaded else {
                self.consent.record(choice); reply(choice); return
            }
            self.beginProgress(length: item.contentLength)
            transfer.begin(item, progress: { [weak self] count in self?.progress(count) }) { [weak self] result in
                guard let self, result == .ready else {
                    reply(.dismiss)
                    if result == .failed { transfer.reportFailure() }
                    return
                }
                self.consent.record(.install)
                reply(.install)
            }
        }
    }
    private func beginProgress(length: UInt64) {
        showingProgress = true
        super.showDownloadInitiated { [weak self] in
            guard let self else { return }
            self.consent.reset()
            let cancel = self.cancelHandoff; self.cancelHandoff = nil
            self.transfer?.cancel(); cancel?()
        }
        super.showDownloadDidReceiveExpectedContentLength(length)
    }
    private func progress(_ bytes: UInt64) { super.showDownloadDidReceiveData(ofLength: bytes) }
    override func showReady(toInstallAndRelaunch reply: @escaping (SPUUserUpdateChoice) -> Void) {
        if consent.consume() { reply(.install) }
        else { super.showReady(toInstallAndRelaunch: reply) }
    }
    override func showDownloadInitiated(cancellation: @escaping () -> Void) {
        guard showingProgress else { cancellation(); return }
        cancelHandoff = cancellation
    }
    override func showDownloadDidReceiveExpectedContentLength(_ length: UInt64) {
        if !showingProgress { super.showDownloadDidReceiveExpectedContentLength(length) }
    }
    override func showDownloadDidReceiveData(ofLength length: UInt64) {
        if !showingProgress { super.showDownloadDidReceiveData(ofLength: length) }
    }
    override func showDownloadDidStartExtractingUpdate() {
        cancelHandoff = nil; showingProgress = false
        super.showDownloadDidStartExtractingUpdate()
    }
    override func dismissUpdateInstallation() {
        consent.reset(); showingProgress = false; cancelHandoff = nil
        transfer?.cancel()
        super.dismissUpdateInstallation()
    }
}

private protocol PublicUpdateController: AnyObject {
    func start() throws
    var automaticallyChecksForUpdates: Bool { get }
    func checkForUpdatesInBackground()
    func checkForUpdates()
}
extension SPUUpdater: PublicUpdateController {}

// All state transitions happen on the main queue. A permission dialog can
// outlive the offer, so validate its build again before posting anything.
private struct NoticeState {
    var sent: UInt64
    var pending: UInt64?
    mutating func begin(_ build: UInt64) -> Bool {
        guard build > sent, pending != build else { return false }
        pending = build
        return true
    }
    mutating func finish(_ build: UInt64, delivered: Bool) -> Bool {
        guard pending == build else { return false }
        pending = nil
        if delivered { sent = build }
        return delivered
    }
}

private final class UpdateReminder: NSObject, UNUserNotificationCenterDelegate {
    private static let identifier = "studio-pdf.update"
    private static let lastBuild = "StudioPDFLastUpdateNotificationBuild"
    private let center = UNUserNotificationCenter.current()
    private var state = NoticeState(sent: UInt64(UserDefaults.standard.string(forKey: lastBuild) ?? "") ?? 0)
    private let showOffer: () -> Void

    init(showOffer: @escaping () -> Void) {
        self.showOffer = showOffer
        super.init()
        center.delegate = self
    }

    func announce(_ build: UInt64, version: String) {
        guard state.begin(build) else { return }
        // macOS prompts only while authorization is undetermined. Subsequent
        // checks honor the user's choice, including changes in System Settings.
        center.requestAuthorization(options: [.alert]) { [weak self] granted, error in
            DispatchQueue.main.async {
                guard let self, self.state.pending == build else { return }
                guard granted, error == nil else { self.state.pending = nil; return }
                let content = UNMutableNotificationContent()
                content.title = UpdateText("È disponibile Studio PDF \(version)", "Studio PDF \(version) is available").current
                content.body = UpdateText("Fai clic per vedere le novità e scegliere quando aggiornare.", "Click to see what’s new and choose when to update.").current
                let request = UNNotificationRequest(identifier: Self.identifier, content: content, trigger: nil)
                self.center.add(request) { [weak self] error in
                    DispatchQueue.main.async {
                        guard let self else { return }
                        if self.state.finish(build, delivered: error == nil) {
                            UserDefaults.standard.set(String(build), forKey: Self.lastBuild)
                        } else if error == nil, self.state.pending == nil, self.state.sent < build {
                            // The user skipped or installed the update during delivery.
                            self.clear()
                        }
                    }
                }
            }
        }
    }
    func clear() {
        state.pending = nil
        center.removeDeliveredNotifications(withIdentifiers: [Self.identifier])
    }
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
        completion(notification.request.identifier == Self.identifier ? [.banner, .list] : [])
    }
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completion: @escaping () -> Void) {
        guard response.notification.request.identifier == Self.identifier,
              response.actionIdentifier == UNNotificationDefaultActionIdentifier else { completion(); return }
        DispatchQueue.main.async { [weak self] in
            self?.showOffer()
            completion()
        }
    }
}

// Keep both variants until display. Changing language also refreshes a
// previously completed update check, without contacting the server again.
private struct UpdateText {
    let italian: String
    let english: String

    init(_ italian: String, _ english: String) {
        self.italian = italian
        self.english = english
    }

    var current: String {
        precondition(Thread.isMainThread)
        return Bridge.shared.useEnglish ? english : italian
    }
}

private final class Bridge: NSObject, SPUUpdaterDelegate {
    var useEnglish = false
    static let shared = Bridge()
    var status = UpdateText("Aggiornamenti pubblici: nessun account o token richiesto.", "Public updates require no account or token.")
    var safeToRelaunch = false
    private var pendingInstall: (() -> Void)?
    private var pendingOnQuit: (() -> Void)?
    private var quitRequested = false
    private var requestQuit: () -> Void = {
        NotificationCenter.default.post(name: Notification.Name("StudioPDFUpdateQuitRequested"), object: nil)
    }
    private var stateChanged: () -> Void = {
        NotificationCenter.default.post(name: Notification.Name("StudioPDFUpdateStateChanged"), object: nil)
    }
    private let metadata: () -> [String: Any]
    private let factory: ((Bridge) -> PublicUpdateController)?
    private let showInformation: (String) -> Void
    private let transfer = ArchiveTransfer()
    private var controller: PublicUpdateController?
    private var reminder: UpdateReminder?
    private var backgroundCheck = false
    private var manual = false
    // Launch and manual checks can race the CDN cache just after publication. Only the
    // fixed public URL may receive this time bucket, shared by every Mac.
    // The pinned plist URL, signed feed checks and archive rules stay unchanged.
    private var feedRefresh: (expires: TimeInterval, bucket: Int64)?
    private func requestFreshFeed(uptime: TimeInterval, time: TimeInterval) {
        feedRefresh = (uptime + 60, Int64(time / 10))
    }
    private func currentFeed(uptime: TimeInterval) -> String {
        let base = PublicUpdatePolicy.feed.absoluteString
        guard let refresh = feedRefresh, uptime < refresh.expires else { return base }
        return base + "?refresh=\(refresh.bucket)"
    }
    private var presentingSettings = false
    private var started = false
    private var terminating = false
    var installPending: Bool { pendingInstall != nil || pendingOnQuit != nil }
    private var hasOffer = false
    var updateAvailable: Bool { hasOffer && !installPending && !terminating }

    init(metadata: @escaping () -> [String: Any] = { Bundle.main.infoDictionary ?? [:] },
         factory: ((Bridge) -> PublicUpdateController)? = nil,
         information: @escaping (String) -> Void = { text in
             let alert = NSAlert()
             alert.messageText = UpdateText("Aggiornamenti pubblici", "Public Updates").current
             alert.informativeText = text
             alert.addButton(withTitle: "OK")
             alert.runModal()
         }) {
        self.metadata = metadata; self.factory = factory; self.showInformation = information
        super.init()
    }

    func start() {
        guard !started, !terminating else { return }
        started = true
        activateController()
    }
    func feedURLString(for updater: SPUUpdater) -> String? {
        currentFeed(uptime: ProcessInfo.processInfo.systemUptime)
    }
    @objc(updaterShouldPromptForPermissionToCheckForUpdates:)
    func updaterShouldPromptForPermissionToCheck(forUpdates updater: SPUUpdater) -> Bool { false }
    private func activateController() {
        guard !terminating, !presentingSettings else { return }
        guard PublicUpdatePolicy.configurationAllowed(metadata()) else {
            status = UpdateText("Canale pubblico non configurato correttamente: verifica delle firme obbligatoria.", "The public update channel is misconfigured. Signature verification is required.")
            manual = false; stateChanged(); return
        }
        if let controller {
            if manual { manual = false; controller.checkForUpdates() }
            return
        }
        let updater: PublicUpdateController
        if let factory { updater = factory(self) }
        else {
            let driver = OneClickUserDriver(hostBundle: .main, delegate: nil)
            transfer.validConfiguration = { [weak self] in
                guard let self, !self.terminating else { return false }
                return PublicUpdatePolicy.configurationAllowed(self.metadata())
            }
            transfer.reportFailure = { [weak self] in
                guard let self, !self.terminating else { return }
                self.status = UpdateText("Aggiornamento interrotto. Download o verifica della firma non riusciti.", "Update interrupted. Download or signature verification failed.")
                self.stateChanged()
            }
            driver.transfer = transfer
            let native = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: driver, delegate: self)
            native.automaticallyDownloadsUpdates = false
            native.sendsSystemProfile = false
            native.httpHeaders = [:]
            updater = native
            if Bundle.main.bundleURL.pathExtension == "app" {
                reminder = UpdateReminder { [weak self, weak native] in
                    // Focus the existing Sparkle session or recheck a deferred
                    // offer. A notification never counts as install consent.
                    guard let self, self.updateAvailable, !self.presentingSettings,
                          native?.canCheckForUpdates == true else { return }
                    NSApp.activate(ignoringOtherApps: true)
                    self.check()
                }
            }
        }
        controller = updater
        do { try updater.start() }
        catch {
            controller = nil; manual = false
            status = UpdateText("Impossibile avviare gli aggiornamenti pubblici firmati.", "Could not start signed public updates.")
            stateChanged(); return
        }
        status = UpdateText("Aggiornamenti pubblici attivi. Nessun account o token richiesto.", "Public updates are enabled. No account or token is required.")
        // Sparkle expects a forced launch check in the same run-loop turn as
        // start(). Its own scheduler continues to cover long-running sessions.
        // A manual first check takes precedence and an opt-out stays respected.
        if manual {
            manual = false
            updater.checkForUpdates()
        } else if updater.automaticallyChecksForUpdates {
            requestFreshFeed(uptime: ProcessInfo.processInfo.systemUptime, time: Date().timeIntervalSince1970)
            updater.checkForUpdatesInBackground()
        }
        stateChanged()
    }
    func check() {
        guard !terminating else { return }
        requestFreshFeed(uptime: ProcessInfo.processInfo.systemUptime, time: Date().timeIntervalSince1970)
        manual = true
        activateController()
    }
    func settings() {
        guard !terminating, !presentingSettings else { return }
        presentingSettings = true
        safeToRelaunch = false; quitRequested = false
        defer { presentingSettings = false; stateChanged() }
        showInformation(UpdateText("Gli aggiornamenti di Studio PDF sono pubblici e firmati. Non occorrono account, token GitHub o autorizzazioni al Portachiavi.\n\nRepository: \(PublicUpdatePolicy.repository)\n\nAll’apertura Studio PDF verifica se ci sono novità. Se rimandi, puoi riaprire l’avviso con il pulsante «!» oppure con Verifica aggiornamenti…", "Studio PDF updates are public and signed. No account, GitHub token or Keychain access is required.\n\nRepository: \(PublicUpdatePolicy.repository)\n\nStudio PDF checks for updates at launch. If you choose to wait, use the “!” button or Check for Updates… to reopen the notification.").current)
    }
    func updater(_ updater: SPUUpdater, shouldDownloadReleaseNotesForUpdate item: SUAppcastItem) -> Bool { false }
    func updater(_ updater: SPUUpdater, mayPerform updateCheck: SPUUpdateCheck) throws {
        backgroundCheck = updateCheck == .updatesInBackground
    }
    func updater(_ updater: SPUUpdater, shouldProceedWithUpdate item: SUAppcastItem, updateCheck: SPUUpdateCheck) throws {
        guard PublicUpdatePolicy.configurationAllowed(metadata()), PublicUpdatePolicy.itemAllowed(item) else {
            throw failure(UpdateText("Aggiornamento rifiutato: servono una release del repository pubblico previsto e una firma Ed25519 valida.", "Update rejected. The release must come from the expected public repository and have a valid Ed25519 signature.").current)
        }
    }
    func updater(_ updater: SPUUpdater, willDownloadUpdate item: SUAppcastItem, with request: NSMutableURLRequest) {
        transfer.redirect(item, request: request)
    }
    func updater(_ updater: SPUUpdater, didDownloadUpdate item: SUAppcastItem) { transfer.cancel() }
    func userDidCancelDownload(_ updater: SPUUpdater) { transfer.cancel() }
    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem, untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        postponeInstallation(installHandler)
        return true
    }
    private func postponeInstallation(_ installHandler: @escaping () -> Void) {
        guard !terminating else { return }
        pendingInstall = installHandler; quitRequested = false
        stateChanged()
        if safeToRelaunch { requestApprovedQuitIfReady() }
        else { status = UpdateText("Aggiornamento pronto: preparazione del ripristino dei documenti e delle modifiche.", "Update ready. Preparing to restore your open documents and edits.") }
    }
    private func requestApprovedQuitIfReady() {
        guard !terminating, !presentingSettings, safeToRelaunch, pendingInstall != nil, !quitRequested else { return }
        quitRequested = true; requestQuit()
    }
    func sync(_ clean: Bool) {
        guard !terminating else { return }
        let effective = clean && !presentingSettings
        if !effective { quitRequested = false }
        safeToRelaunch = effective
        requestApprovedQuitIfReady()
    }
    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem, immediateInstallationBlock installHandler: @escaping () -> Void) -> Bool {
        pendingOnQuit = installHandler; stateChanged(); return true
    }
    func prepareToQuit() -> Bool {
        guard !presentingSettings else { return false }
        if terminating { return true }
        terminating = true
        transfer.cancel()
        let install = pendingInstall
        pendingOnQuit = nil; pendingInstall = nil; quitRequested = false
        install?()
        return true
    }
    func updater(_ updater: SPUUpdater, didAbortWithError error: Error) {
        transfer.cancel()
        guard !terminating else { return }
        // Sparkle also reports a completed check with no offer as SUNoUpdateError.
        let detail = error as NSError
        if detail.domain == SUSparkleErrorDomain, detail.code == SUError.noUpdateError.rawValue {
            noOffer()
            return
        }
        pendingOnQuit = nil; pendingInstall = nil; quitRequested = false
        status = UpdateText("Verifica non riuscita: controlla la connessione o riprova più tardi.", "Update check failed. Check your connection or try again later.")
        stateChanged()
    }
    func updaterDidNotFindUpdate(_ updater: SPUUpdater, error: Error) {
        noOffer()
    }
    private func noOffer() {
        guard !terminating else { return }
        hasOffer = false
        reminder?.clear()
        status = UpdateText("Verifica completata: nessun aggiornamento disponibile.", "You’re up to date."); stateChanged()
    }
    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        considerOffer(item)
    }
    private func considerOffer(_ item: SUAppcastItem) {
        guard !terminating else { return }
        // Only Sparkle's valid-update callback can create a badge. Never infer
        // it from a status message, URL or unverified appcast contents.
        let info = metadata()
        guard PublicUpdatePolicy.configurationAllowed(info), PublicUpdatePolicy.itemAllowed(item),
              let build = info["CFBundleVersion"] as? String, let local = UInt64(build),
              let remote = UInt64(item.versionString), remote > local else {
            noOffer()
            return
        }
        hasOffer = true
        status = UpdateText("È disponibile Studio PDF \(item.displayVersionString).", "Studio PDF \(item.displayVersionString) is available."); stateChanged()
        if backgroundCheck, controller?.automaticallyChecksForUpdates == true, updateAvailable {
            reminder?.announce(remote, version: item.displayVersionString)
        }
    }
    func updater(_ updater: SPUUpdater, userDidMake choice: SPUUserUpdateChoice, forUpdate item: SUAppcastItem, state: SPUUserUpdateState) {
        recordChoice(choice)
    }
    private func recordChoice(_ choice: SPUUserUpdateChoice) {
        // "Remind me later" leaves the in-app shortcut accessible. Respect
        // "Skip this version" and avoid offering a second installation.
        guard !terminating, choice == .install || choice == .skip else { return }
        hasOffer = false
        reminder?.clear()
        status = choice == .skip ? UpdateText("Hai scelto di ignorare questa versione.", "You chose to skip this version.") : UpdateText("Aggiornamento in corso.", "Updating Studio PDF…")
        stateChanged()
    }

    static func policyProbe() -> Bool {
        guard InstallConsent.probe() else { return false }
        // This probe must never initialize the system notification center.
        var noticesState = NoticeState(sent: 27)
        guard !noticesState.begin(27), noticesState.begin(28), !noticesState.begin(28),
              !noticesState.finish(28, delivered: false), noticesState.begin(28),
              noticesState.finish(28, delivered: true), !noticesState.begin(28),
              noticesState.begin(29), noticesState.begin(30),
              !noticesState.finish(29, delivered: true), noticesState.pending == 30 else { return false }
        noticesState.pending = nil
        guard !noticesState.finish(30, delivered: true), noticesState.sent == 28 else { return false }
        let signature = Data(repeating: 0, count: 64).base64EncodedString()
        let key = "9/oWq8876b3qNEA2PChIVZqrcGBg++///ZhRIVV3AIA="
        let alternate = Data(repeating: 1, count: 32).base64EncodedString()
        let info: [String: Any] = ["StudioPDFUpdateChannel": "public", "CFBundleIdentifier": "local.studiopdf.pilot", "CFBundleVersion": "27",
            "SUFeedURL": PublicUpdatePolicy.feed.absoluteString, "SUPublicEDKey": key,
            "SURequireSignedFeed": true, "SUVerifyUpdateBeforeExtraction": true,
            "SURequireFeedBundleIdentifier": true, "SUSignedFeedFailureExpirationInterval": 0]
        guard PublicUpdatePolicy.configurationAllowed(info) else { return false }
        if Bundle.main.infoDictionary?["StudioPDFUpdateChannel"] as? String == "public",
           !PublicUpdatePolicy.configurationAllowed(Bundle.main.infoDictionary ?? [:]) { return false }
        for name in ["StudioPDFUpdateChannel", "CFBundleIdentifier", "SUFeedURL", "SUPublicEDKey", "SURequireSignedFeed", "SUVerifyUpdateBeforeExtraction", "SURequireFeedBundleIdentifier", "SUSignedFeedFailureExpirationInterval"] {
            var missing = info; missing.removeValue(forKey: name)
            if PublicUpdatePolicy.configurationAllowed(missing) { return false }
        }
        for (name, value) in [("StudioPDFUpdateChannel", "private" as Any), ("SUPublicEDKey", "invalid"), ("SUPublicEDKey", alternate), ("SUPublicEDKey", key + "\n"), ("SURequireSignedFeed", false), ("SUVerifyUpdateBeforeExtraction", false), ("SURequireFeedBundleIdentifier", false), ("SUSignedFeedFailureExpirationInterval", 60), ("SUFeedURL", "https://example.org/appcast.xml")] {
            var invalid = info; invalid[name] = value
            if PublicUpdatePolicy.configurationAllowed(invalid) { return false }
        }
        let archive = "https://github.com/\(PublicUpdatePolicy.repository)/releases/download/v0.8.6/Studio-PDF-0.8.6-aggiornamento.zip"
        guard PublicUpdatePolicy.archiveAllowed(URL(string: archive)), PublicUpdatePolicy.archiveAllowed(URL(string: archive.replacingOccurrences(of: "v0.8.6/", with: "v0.8.6-rc.1/"))) else { return false }
        for invalid in [archive + "?token=forbidden", archive + "#fragment", archive.replacingOccurrences(of: "https:", with: "http:"), archive.replacingOccurrences(of: "github.com", with: "github.com.example.org"), archive.replacingOccurrences(of: "github.com/", with: "user@github.com/"), archive.replacingOccurrences(of: "github.com/", with: "github.com:443/"), archive.replacingOccurrences(of: "Studio-PDF-Public", with: "Studio-PDF"), archive.replacingOccurrences(of: "ElusoryLocket5", with: "another"), archive.replacingOccurrences(of: "Studio-PDF-Public", with: "%53tudio-PDF-Public"), archive.replacingOccurrences(of: "/v0.8.6/", with: "/main/"), archive.replacingOccurrences(of: ".zip", with: ".dmg")] {
            if PublicUpdatePolicy.archiveAllowed(URL(string: invalid)) { return false }
        }
        guard !PublicUpdatePolicy.feedAllowed(URL(string: PublicUpdatePolicy.feed.absoluteString + "?ref=other")) else { return false }
        guard PublicUpdatePolicy.itemAllowed(url: URL(string: archive), length: 1, delta: false, signature: signature, installation: "application") else { return false }
        for invalidSignature in [nil, "", "bad", Data(repeating: 0, count: 63).base64EncodedString(), signature + "\n"] {
            if PublicUpdatePolicy.itemAllowed(url: URL(string: archive), length: 1, delta: false, signature: invalidSignature, installation: "application") { return false }
        }
        guard !PublicUpdatePolicy.itemAllowed(url: URL(string: archive), length: 0, delta: false, signature: signature, installation: "application"),
              !PublicUpdatePolicy.itemAllowed(url: URL(string: archive), length: PublicUpdatePolicy.maximumArchive + 1, delta: false, signature: signature, installation: "application"),
              !PublicUpdatePolicy.itemAllowed(url: URL(string: archive), length: 1, delta: true, signature: signature, installation: "application") else { return false }
        // Exercise the real public AppcastItem dictionary shape, without a feed,
        // request or download. Sparkle performs cryptographic verification later.
        guard let item = SUAppcastItem(dictionary: ["enclosure": ["url": archive, "length": "1", "sparkle:version": "28", "sparkle:shortVersionString": "0.8.6", "sparkle:edSignature": signature, "sparkle:installationType": "application"]]), PublicUpdatePolicy.itemAllowed(item) else { return false }
        guard let enclosure = SignedArchive(item), enclosure.verify(Data([0])) == nil else { return false }
        let config = ArchiveFetch.configuration()
        guard config.urlCache == nil, config.urlCredentialStorage == nil, config.httpCookieStorage == nil,
              !config.httpShouldSetCookies, PublicUpdatePolicy.maximumArchive == 128 * 1024 * 1024 else { return false }
        let cdn = "https://release-assets.githubusercontent.com/github-production-release-asset/1/asset"
        guard ArchiveFetch.allowedDestination(URL(string: cdn)!) else { return false }
        for destination in [cdn.replacingOccurrences(of: "https:", with: "http:"),
                            cdn.replacingOccurrences(of: ".com/", with: ".com.invalid/"),
                            cdn.replacingOccurrences(of: "/github-production-release-asset/", with: "/other/"),
                            cdn.replacingOccurrences(of: "https://", with: "https://user@"), archive] {
            if ArchiveFetch.allowedDestination(URL(string: destination)!) { return false }
        }
        let path = "/test/Studio-PDF-1.zip"
        let get = "GET \(path) HTTP/1.1\r\nHost: 127.0.0.1:8000\r\n\r\n"
        guard ArchiveHandoff.validRequest(get, path: path, port: 8000) else { return false }
        for bad in [get + get, get.replacingOccurrences(of: "GET", with: "POST"),
                    get.replacingOccurrences(of: "127.0.0.1", with: "localhost"),
                    get.replacingOccurrences(of: "/test/", with: "/other/"),
                    get.replacingOccurrences(of: "Host:", with: "Origin: invalid\r\nHost:")] {
            if ArchiveHandoff.validRequest(bad, path: path, port: 8000) { return false }
        }
        let request = NSMutableURLRequest(url: URL(string: archive)!)
        let unprepared = ArchiveTransfer()
        unprepared.validConfiguration = { true }
        unprepared.redirect(item, request: request)
        guard request.url?.absoluteString == "about:blank" else { return false }
        unprepared.cancel(); unprepared.cancel()
        for header in ["Authorization", "Proxy-Authorization", "Cookie"] { request.setValue("synthetic-fixture", forHTTPHeaderField: header) }
        PublicUpdatePolicy.stripAuthentication(request)
        guard !request.httpShouldHandleCookies, ["Authorization", "Proxy-Authorization", "Cookie"].allSatisfy({ request.value(forHTTPHeaderField: $0) == nil }) else { return false }
        final class Fake: PublicUpdateController {
            var starts = 0, checks = 0, backgroundChecks = 0
            var automaticallyChecksForUpdates = true
            func start() { starts += 1 }
            func checkForUpdatesInBackground() { backgroundChecks += 1 }
            func checkForUpdates() { checks += 1 }
        }
        let fake = Fake(); var notices = 0, quits = 0, installed = 0, changes = 0
        var bridge: Bridge!
        bridge = Bridge(metadata: { info }, factory: { _ in fake }, information: { _ in
            notices += 1; bridge.sync(true)
            if bridge.safeToRelaunch || bridge.prepareToQuit() { notices = -100 }
        })
        bridge.requestQuit = { quits += 1 }; bridge.stateChanged = { changes += 1 }
        let fixedFeed = PublicUpdatePolicy.feed.absoluteString
        guard bridge.currentFeed(uptime: 0) == fixedFeed else { return false }
        bridge.requestFreshFeed(uptime: 1, time: 123450)
        guard bridge.currentFeed(uptime: 2) == fixedFeed + "?refresh=12345",
              bridge.currentFeed(uptime: 61) == fixedFeed else { return false }
        bridge.start(); bridge.start()
        guard bridge.currentFeed(uptime: ProcessInfo.processInfo.systemUptime).hasPrefix(fixedFeed + "?refresh="),
              fake.starts == 1, fake.backgroundChecks == 1, fake.checks == 0, !bridge.updateAvailable else { return false }
        bridge.considerOffer(item)
        bridge.recordChoice(.dismiss)
        guard bridge.updateAvailable, !bridge.installPending else { return false }
        bridge.recordChoice(.skip)
        guard !bridge.updateAvailable else { return false }
        bridge.considerOffer(item); bridge.noOffer()
        guard !bridge.updateAvailable else { return false }
        bridge.considerOffer(item); bridge.recordChoice(.install)
        guard !bridge.updateAvailable else { return false }
        bridge.check(); bridge.settings(); bridge.sync(false)
        guard bridge.currentFeed(uptime: ProcessInfo.processInfo.systemUptime).hasPrefix(fixedFeed + "?refresh="),
              fake.starts == 1, fake.backgroundChecks == 1, fake.checks == 1, notices == 1, changes > 0, !bridge.safeToRelaunch else { return false }
        bridge.postponeInstallation { installed += 1 }
        bridge.sync(false); guard quits == 0 && installed == 0 else { return false }
        bridge.sync(true); bridge.sync(true)
        guard quits == 1 && installed == 0, bridge.installPending else { return false }
        bridge.sync(false); bridge.sync(true)
        guard quits == 2, bridge.prepareToQuit(), bridge.prepareToQuit(), installed == 1, !bridge.installPending else { return false }
        bridge.check(); guard fake.checks == 1 else { return false }
        let initialCheck = Fake()
        let immediate = Bridge(metadata: { info }, factory: { _ in initialCheck }, information: { _ in })
        immediate.check()
        immediate.start()
        guard initialCheck.starts == 1, initialCheck.checks == 1, initialCheck.backgroundChecks == 0 else { return false }
        let disabled = Fake()
        disabled.automaticallyChecksForUpdates = false
        let optedOut = Bridge(metadata: { info }, factory: { _ in disabled })
        optedOut.start()
        guard disabled.backgroundChecks == 0 else { return false }
        optedOut.check()
        guard disabled.checks == 1 else { return false }
        for build in ["28", "29", "invalid"] {
            var localInfo = info
            localInfo["CFBundleVersion"] = build
            let current = Bridge(metadata: { localInfo }, factory: { _ in Fake() })
            current.considerOffer(item)
            guard !current.updateAvailable else { return false }
        }
        let onQuit = Bridge(metadata: { info }, factory: { _ in Fake() }, information: { _ in })
        onQuit.pendingOnQuit = { installed += 100 }
        onQuit.sync(true)
        guard onQuit.prepareToQuit(), installed == 1 else { return false }
        var swapped = info; swapped["SUPublicEDKey"] = alternate
        for invalidInfo in [[:], ["StudioPDFUpdateChannel": "private"], swapped] as [[String: Any]] {
            let rejected = Fake()
            let bad = Bridge(metadata: { invalidInfo }, factory: { _ in rejected }, information: { _ in })
            bad.start(); bad.check(); bad.sync(true)
            bad.considerOffer(item)
            guard rejected.starts == 0, rejected.checks == 0, rejected.backgroundChecks == 0, !bad.updateAvailable else { return false }
        }
        return bridge.responds(to: NSSelectorFromString("updaterShouldPromptForPermissionToCheckForUpdates:"))
            && bridge.responds(to: #selector(SPUUpdaterDelegate.updater(_:mayPerform:)))
            && bridge.responds(to: NSSelectorFromString("updater:willDownloadUpdate:withRequest:"))
            && bridge.responds(to: NSSelectorFromString("updater:didDownloadUpdate:"))
            && bridge.responds(to: NSSelectorFromString("userDidCancelDownload:"))
            && bridge.responds(to: NSSelectorFromString("updater:didFindValidUpdate:"))
            && bridge.responds(to: NSSelectorFromString("updater:userDidMakeChoice:forUpdate:state:"))
            && bridge.responds(to: NSSelectorFromString("updater:willInstallUpdateOnQuit:immediateInstallationBlock:"))
            && bridge.responds(to: NSSelectorFromString("updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:"))
    }
}

@_cdecl("studio_updater_english") public func studioUpdaterEnglish(_ enabled: Bool) {
    precondition(Thread.isMainThread)
    Bridge.shared.useEnglish = enabled
}
@_cdecl("studio_updater_start") public func studioUpdaterStart() { precondition(Thread.isMainThread); Bridge.shared.start() }
@_cdecl("studio_updater_check") public func studioUpdaterCheck() { precondition(Thread.isMainThread); Bridge.shared.check() }
@_cdecl("studio_updater_settings") public func studioUpdaterSettings() { precondition(Thread.isMainThread); Bridge.shared.settings() }
@_cdecl("studio_updater_sync") public func studioUpdaterSync(_ clean: Bool) { precondition(Thread.isMainThread); Bridge.shared.sync(clean) }
@_cdecl("studio_updater_prepare_to_quit") public func studioUpdaterPrepareToQuit() -> Bool { precondition(Thread.isMainThread); return Bridge.shared.prepareToQuit() }
@_cdecl("studio_updater_install_pending") public func studioUpdaterInstallPending() -> Bool { precondition(Thread.isMainThread); return Bridge.shared.installPending }
@_cdecl("studio_updater_available") public func studioUpdaterAvailable() -> Bool { precondition(Thread.isMainThread); return Bridge.shared.updateAvailable }
@_cdecl("studio_updater_status") public func studioUpdaterStatus(_ output: UnsafeMutablePointer<CChar>?, _ capacity: Int) -> Int {
    precondition(Thread.isMainThread)
    let data = Array(Bridge.shared.status.current.utf8CString)
    if let output, capacity > 0 { for i in 0..<min(data.count, capacity) { output[i] = data[i] }; output[min(data.count - 1, capacity - 1)] = 0 }
    return data.count
}
@_cdecl("studio_updater_policy_probe") public func studioUpdaterPolicyProbe() -> Bool { Bridge.policyProbe() }

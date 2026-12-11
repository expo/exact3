import Foundation
import os  // https://developer.apple.com/documentation/os/osallocatedunfairlock

/// The account origin's C entries as the host calls them: the linked origin's, or a harness's.
struct AccountOriginEntries {
  /// Begins an origin of the plan at `plan` with the app active; its own thread prepares it
  /// and wakes the host.
  var begin: (_ host: ExactAccountHost, _ plan: String) -> UnsafeMutableRawPointer
  var pump: (UnsafeMutableRawPointer) -> Bool
  var mount: (UnsafeMutableRawPointer) -> UInt64
  var view: (UnsafeMutableRawPointer) -> UnsafeMutableRawPointer?
  /// Why the origin could not begin, or nil while it began.
  var refused: (UnsafeMutableRawPointer) -> String?
  var protectedData: (UnsafeMutableRawPointer) -> Void
  var deadline: (UnsafeMutableRawPointer) -> UInt64
  var free: (UnsafeMutableRawPointer) -> Void
  var authorized: (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void
  /// A request's status, its headers as the origin encodes them, and its body.
  var answered: (UnsafeMutableRawPointer?, Int32, Data, Data) -> Void
  /// The most bytes of a response body a request buffers before it is cancelled.
  var bodyCeiling: Int
}

/// Header pairs as they cross to the origin and back: each name and each value as its length,
/// four bytes little-endian, then its bytes, so a value with a newline stays one value.
enum AccountOriginHeaders {
  static func encode(_ headers: [(String, String)]) -> Data {
    var out = Data()
    for field in headers.flatMap({ [$0.0, $0.1] }) {
      let bytes = Data(field.utf8)
      withUnsafeBytes(of: UInt32(bytes.count).littleEndian) { out.append(contentsOf: $0) }
      out.append(bytes)
    }
    return out
  }

  static func decode(_ data: Data) -> [(String, String)]? {
    var fields: [String] = []
    var at = data.startIndex
    while at < data.endIndex {
      guard data.endIndex - at >= 4 else { return nil }
      let length = data[at..<at + 4].enumerated().reduce(0) {
        $0 | Int($1.element) << (8 * $1.offset)
      }
      at += 4
      guard data.endIndex - at >= length else { return nil }
      guard let field = String(data: data[at..<at + length], encoding: .utf8) else { return nil }
      fields.append(field)
      at += length
    }
    guard fields.count % 2 == 0 else { return nil }
    return stride(from: 0, to: fields.count, by: 2).map { (fields[$0], fields[$0 + 1]) }
  }
}

/// The URL session's delegate, which the session owns until it is invalidated: it follows no
/// redirect, so every 3xx reaches the origin as an answer, and cancels a request whose body
/// passes the ceiling. It admits each task under the lock that closing takes, so no task is
/// made once the session is closed, and keeps each in flight by the origin's id until it
/// answers, so the origin can cancel it. It holds no reference to the carrier or the host.
final class AccountOriginTasks: NSObject, URLSessionDataDelegate, @unchecked Sendable {
  private struct Pending {
    /// The request's `done`, by address: the origin owns what it points to.
    var done: UInt
    var id: UInt64
    var response: HTTPURLResponse?
    var body = Data()
    var refusal: String?
  }

  private struct Flight {
    var gone = false
    var pending: [Int: Pending] = [:]
    var tasks: [UInt64: URLSessionTask] = [:]
  }

  private let answered: (UnsafeMutableRawPointer?, Int32, Data, Data) -> Void
  private let ceiling: Int
  private let flight = OSAllocatedUnfairLock(initialState: Flight())

  init(answered: @escaping (UnsafeMutableRawPointer?, Int32, Data, Data) -> Void, ceiling: Int) {
    self.answered = answered
    self.ceiling = ceiling
  }

  /// Makes the task with `make` and keeps it in flight, unless the session is closed: then
  /// nothing is made and nil comes back.
  func admit(
    _ id: UInt64, _ done: UnsafeMutableRawPointer?, make: () -> URLSessionDataTask
  ) -> URLSessionDataTask? {
    flight.withLock { flight in
      guard !flight.gone else { return nil }
      let task = make()
      flight.pending[task.taskIdentifier] = Pending(done: UInt(bitPattern: done), id: id)
      flight.tasks[id] = task
      return task
    }
  }

  /// Cancels the task in flight for `id`, which then answers once as cancelled; one already
  /// answered is left as it is.
  func cancel(_ id: UInt64) {
    flight.withLock { $0.tasks[id] }?.cancel()
  }

  /// Admits no task from now on, and answers every one in flight's cancellation.
  func close() -> [URLSessionTask] {
    flight.withLock { flight in
      flight.gone = true
      return Array(flight.tasks.values)
    }
  }

  // https://developer.apple.com/documentation/foundation/urlsessiontaskdelegate/urlsession(_:task:willperformhttpredirection:newrequest:completionhandler:)
  func urlSession(
    _ session: URLSession, task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
    completionHandler: @escaping (URLRequest?) -> Void
  ) {
    completionHandler(nil)
  }

  func urlSession(
    _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
  ) {
    flight.withLock {
      $0.pending[dataTask.taskIdentifier]?.response = response as? HTTPURLResponse
    }
    completionHandler(.allow)
  }

  func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
    let over = flight.withLock { flight -> Bool in
      guard var task = flight.pending[dataTask.taskIdentifier], task.refusal == nil else {
        return false
      }
      let count = task.body.count + data.count
      if count > ceiling {
        task.refusal = "the answer's body passed \(ceiling) bytes; answer less"
        task.body = Data()
      } else {
        task.body.append(data)
      }
      flight.pending[dataTask.taskIdentifier] = task
      return task.refusal != nil
    }
    if over { dataTask.cancel() }
  }

  func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
    let ended = flight.withLock { flight -> Pending? in
      guard let ended = flight.pending.removeValue(forKey: task.taskIdentifier) else { return nil }
      flight.tasks[ended.id] = nil
      return ended
    }
    guard let ended else { return }
    let done = UnsafeMutableRawPointer(bitPattern: ended.done)
    if let refusal = ended.refusal {
      return answered(done, -3, Data(), Data(refusal.utf8))
    }
    if let response = ended.response, error == nil {
      let headers = response.allHeaderFields.map { ("\($0.key)", "\($0.value)") }
      return answered(
        done, Int32(response.statusCode), AccountOriginHeaders.encode(headers), ended.body)
    }
    let code = (error as? URLError)?.code
    let status: Int32 = code == .timedOut ? -2 : code == .cancelled ? -3 : -1
    answered(done, status, Data(), Data((error?.localizedDescription ?? "no answer").utf8))
  }
}

/// What the origin's callbacks reach, from any thread: the wake, the sheet and the session's
/// URL session. A wake asks the main thread for one pump however many arrive before it runs.
final class AccountOriginCarrier: @unchecked Sendable {
  /// Runs work on the host's thread.
  typealias Hop = (@escaping () -> Void) -> Void

  /// The main thread's hop.
  static let onMain: Hop = { work in DispatchQueue.main.async(execute: work) }

  /// An ephemeral configuration that keeps no cookie, credential or cached answer, so no
  /// authenticated response outlives the request that carried it (LLP 1172.009 E5).
  static func configuration() -> URLSessionConfiguration {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.urlCache = nil
    configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
    configuration.httpCookieStorage = nil
    configuration.httpShouldSetCookies = false
    configuration.urlCredentialStorage = nil
    configuration.timeoutIntervalForRequest = 30
    configuration.timeoutIntervalForResource = 120
    return configuration
  }

  let session: URLSession
  let entries: AccountOriginEntries
  private let tasks: AccountOriginTasks
  private let hop: Hop
  private let queued = OSAllocatedUnfairLock(initialState: false)
  /// Read and written on the host's thread only.
  weak var host: AccountOriginHost?

  init(configuration: URLSessionConfiguration, entries: AccountOriginEntries, hop: @escaping Hop) {
    tasks = AccountOriginTasks(answered: entries.answered, ceiling: entries.bodyCeiling)
    // https://developer.apple.com/documentation/foundation/urlsession/init(configuration:delegate:delegatequeue:)
    session = URLSession(configuration: configuration, delegate: tasks, delegateQueue: nil)
    self.entries = entries
    self.hop = hop
  }

  func wake() {
    let enqueue = queued.withLock { queued -> Bool in
      defer { queued = true }
      return !queued
    }
    guard enqueue else { return }
    hop { [weak self] in
      guard let self else { return }
      self.queued.withLock { $0 = false }
      self.host?.pump()
    }
  }

  func authorize(_ url: String, _ callback: String, _ done: UnsafeMutableRawPointer?) {
    hop { [weak self] in
      guard let self else { return }
      guard let host = self.host else { return self.entries.authorized(done, 2, nil, 0) }
      host.authorize(url, callback) { [entries = self.entries] end, returned in
        guard var returned else { return entries.authorized(done, end, nil, 0) }
        returned.withUTF8 { entries.authorized(done, end, $0.baseAddress, $0.count) }
      }
    }
  }

  /// Sends a request off the main thread; its delegate answers its status, headers and body,
  /// or its failure. Once the host has closed the session nothing is sent, and the request is
  /// refused.
  func send(
    _ method: String, _ url: String, _ headers: Data, _ body: Data, _ id: UInt64,
    _ done: UnsafeMutableRawPointer?
  ) {
    guard let target = URL(string: url), let headers = AccountOriginHeaders.decode(headers) else {
      return entries.answered(done, -3, Data(), Data("the request does not parse".utf8))
    }
    var request = URLRequest(url: target)
    request.httpMethod = method
    request.httpShouldHandleCookies = false
    request.cachePolicy = .reloadIgnoringLocalCacheData
    for (name, value) in headers { request.setValue(value, forHTTPHeaderField: name) }
    if !body.isEmpty { request.httpBody = body }
    guard let task = tasks.admit(id, done, make: { session.dataTask(with: request) }) else {
      return entries.answered(done, -3, Data(), Data("the session closed; send again".utf8))
    }
    task.priority =
      (method == "GET" || method == "HEAD")
      ? 0.7
      : 0.9
    task.resume()
  }

  /// Cancels the request the origin numbered `id`, when it is still in flight.
  func cancel(_ id: UInt64) {
    tasks.cancel(id)
  }

  /// Sends nothing from now on, cancels every request in flight, each answering once, and
  /// invalidates the session.
  func close() {
    tasks.close().forEach { $0.cancel() }
    // https://developer.apple.com/documentation/foundation/urlsession/invalidateandcancel()
    session.invalidateAndCancel()
  }
}

/// The account origin of one session controller (LLP 1172.026.006 §8; P12). It begins the
/// origin once the app is active: while the system prewarms the app (`ActivePrewarm=1`) and
/// the app is not yet active, nothing is begun or read until it becomes active. It observes
/// protected data becoming available, so a launch before first unlock opens the account once
/// the person unlocks, and every activation, so a login another handle changed is followed when
/// the scene returns; pumps the origin on the host's thread after each wake; and tells its
/// controller when another engine is shown, with a fresh view for it, and when the shown one has
/// more to present. Everything it observes or owns hangs off this value and goes with it: its
/// URL session is closed, so a token thread's late send is refused, and its requests are
/// cancelled. The plan's path is asked for only as the origin begins, so a prewarmed launch
/// reads no delivery manifest. Call it from the main thread.
final class AccountOriginHost {
  /// How a sheet ended: `0` with the callback URL, `1` closed by the person, `2` otherwise.
  typealias SheetDone = (Int32, String?) -> Void

  let carrier: AccountOriginCarrier
  let prewarming: Bool
  private let entries: AccountOriginEntries
  /// The path of the plan the origin begins with, asked for once, as it begins.
  private let planPath: () -> String
  private let notifications: NotificationCenter
  private let isActive: () -> Bool
  private var observers: [NSObjectProtocol] = []
  private var origin: UnsafeMutableRawPointer?
  /// Whether the controller asked to begin.
  private var wanted = false
  private var deadline: DispatchWorkItem?
  /// The mount shown now; 0 while none is.
  private(set) var mounted: UInt64 = 0
  /// Why the origin did not begin.
  private(set) var refusal: String?
  /// Shows a new mount's view, or none: the old view is freed before the new one is shown.
  var onMount: (UnsafeMutableRawPointer?) -> Void = { _ in }
  /// Presents what the mounted view's engine has new.
  var onUpdate: () -> Void = {}
  /// Shows why the origin did not begin.
  var onRefusal: (String) -> Void = { _ in }
  /// Shows the sign-in sheet over the view now mounted.
  var onAuthorize: (String, String, @escaping SheetDone) -> Void = { _, _, done in done(2, nil) }

  init(
    entries: AccountOriginEntries,
    planPath: @escaping () -> String,
    environment: [String: String] = ProcessInfo.processInfo.environment,
    isActive: @escaping () -> Bool = { false },
    notifications: NotificationCenter = .default,
    protectedData: Notification.Name,
    becameActive: Notification.Name,
    configuration: URLSessionConfiguration = AccountOriginCarrier.configuration(),
    hop: @escaping AccountOriginCarrier.Hop = AccountOriginCarrier.onMain
  ) {
    self.entries = entries
    self.planPath = planPath
    self.notifications = notifications
    self.isActive = isActive
    // https://developer.apple.com/documentation/uikit/about-the-app-launch-sequence#Prepare-your-app-for-prewarming
    prewarming = environment["ActivePrewarm"] == "1"
    carrier = AccountOriginCarrier(configuration: configuration, entries: entries, hop: hop)
    carrier.host = self
    observers.append(
      notifications.addObserver(forName: protectedData, object: nil, queue: .main) {
        [weak self] _ in self?.protectedDataAvailable()
      })
    observers.append(
      notifications.addObserver(forName: becameActive, object: nil, queue: .main) {
        [weak self] _ in self?.becameActive()
      })
  }

  deinit {
    observers.forEach(notifications.removeObserver)
    deadline?.cancel()
    carrier.host = nil
    carrier.close()
    if let origin { entries.free(origin) }
  }

  /// Begins the origin once the app is active: a prewarmed launch that is not active yet
  /// begins at its activation, and nothing is read before.
  func begin() {
    wanted = true
    guard !prewarming || isActive() else { return }
    start()
  }

  private func start() {
    guard origin == nil else { return }
    let context = Unmanaged.passRetained(carrier).toOpaque()
    let host = ExactAccountHost(
      context: context,
      wake: { Unmanaged<AccountOriginCarrier>.fromOpaque($0!).takeUnretainedValue().wake() },
      authorize: { context, url, urlLength, callback, callbackLength, done in
        let text = { String(decoding: UnsafeBufferPointer(start: $0, count: $1), as: UTF8.self) }
        Unmanaged<AccountOriginCarrier>.fromOpaque(context!).takeUnretainedValue().authorize(
          text(url, urlLength), text(callback, callbackLength), done)
      },
      send: {
        context, method, methodLength, url, urlLength, headers, headersLength, body, length, id,
        done in
        let text = { String(decoding: UnsafeBufferPointer(start: $0, count: $1), as: UTF8.self) }
        let data = { (bytes: UnsafePointer<UInt8>?, count: Int) in
          bytes.map { Data(bytes: $0, count: count) } ?? Data()
        }
        Unmanaged<AccountOriginCarrier>.fromOpaque(context!).takeUnretainedValue().send(
          text(method, methodLength), text(url, urlLength), data(headers, headersLength),
          data(body, length), id, done)
      },
      cancel: { Unmanaged<AccountOriginCarrier>.fromOpaque($0!).takeUnretainedValue().cancel($1) },
      release: { Unmanaged<AccountOriginCarrier>.fromOpaque($0!).release() })
    origin = entries.begin(host, planPath())
    pump()
  }

  /// Pumps the origin; mounts again when it shows another engine than the one mounted (an
  /// activation or an unlock may have shown it before this pump), or presents what the
  /// mounted one has new; and pumps again at its deadline when it waits on one.
  func pump() {
    guard let origin else { return }
    _ = entries.pump(origin)
    if refusal == nil, let why = entries.refused(origin) {
      refusal = why
      onRefusal(why)
    }
    remount(origin)
    deadline?.cancel()
    deadline = nil
    let wait = entries.deadline(origin)
    guard wait != UInt64.max else { return }
    let work = DispatchWorkItem { [weak self] in self?.pump() }
    deadline = work
    DispatchQueue.main.asyncAfter(
      deadline: .now() + .nanoseconds(Int(min(wait, 1 << 40))), execute: work)
  }

  private func remount(_ origin: UnsafeMutableRawPointer) {
    let mount = entries.mount(origin)
    guard mount != mounted else {
      if mount != 0 { onUpdate() }
      return
    }
    mounted = mount
    onMount(mount == 0 ? nil : entries.view(origin))
  }

  func authorize(_ url: String, _ callback: String, done: @escaping SheetDone) {
    onAuthorize(url, callback, done)
  }

  /// Every activation begins a deferred origin, or pumps a begun one so it reads the store
  /// again.
  private func becameActive() {
    guard origin != nil else {
      if wanted { start() }
      return
    }
    pump()
  }

  /// The origin reads the store again on a thread of its own and wakes the host once it has.
  private func protectedDataAvailable() {
    guard let origin else { return }
    entries.protectedData(origin)
  }
}

/// A change of the mounted view, for a scene that keeps its delivery host (LLP 1172.014 E5):
/// the scene lends the host to each mounted view for its first pixel and update check, and the
/// old view hands it back before it is disposed, so a change of login never closes it and its
/// health mark runs out its 30 seconds. The host closes only with the scene.
enum AccountOriginRemount {
  /// The view shown after `old`: `make` makes it, or none, and `lend` lends it the host.
  static func swap<View>(
    _ old: View?, keep: (View) -> Void, dispose: (View) -> Void, make: () -> View?,
    lend: (View) -> Void
  ) -> View? {
    if let old {
      keep(old)
      dispose(old)
    }
    guard let shown = make() else { return nil }
    lend(shown)
    return shown
  }
}

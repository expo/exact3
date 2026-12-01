//! The optional platform units and their recorded operations (LLP 1189 E7, E9).
use crate::BuiltinUnit;

pub const UNITS: u32 = BuiltinUnit::Console as u32
    | BuiltinUnit::Fetch as u32
    | BuiltinUnit::Url as u32
    | BuiltinUnit::TextEncoding as u32
    | BuiltinUnit::Timers as u32
    | BuiltinUnit::WebSocket as u32;

/// Author manifests can additionally grant these independent modules.
pub const AUTHOR_UNITS: u32 = UNITS
    | BuiltinUnit::Intervals as u32
    | BuiltinUnit::Abort as u32
    | BuiltinUnit::Request as u32
    | BuiltinUnit::Streams as u32
    | BuiltinUnit::Base64 as u32
    | BuiltinUnit::Performance as u32
    | BuiltinUnit::Crypto as u32
    | BuiltinUnit::Events as u32
    | BuiltinUnit::Bodies as u32
    | BuiltinUnit::SocketEvents as u32
    | BuiltinUnit::FetchText as u32;

/// The module whose evaluation installs a platform unit's globals. An
/// artifact that requires a unit embeds its module, or compilation refuses.
pub const fn module(unit: BuiltinUnit) -> &'static str {
    match unit {
        BuiltinUnit::Console => "exact:console",
        BuiltinUnit::Fetch => "exact:fetch",
        BuiltinUnit::Url => "exact:url",
        BuiltinUnit::TextEncoding => "exact:text-encoding",
        BuiltinUnit::Timers => "exact:timers",
        BuiltinUnit::WebSocket => "exact:socket",
        BuiltinUnit::Intervals => "exact:intervals",
        BuiltinUnit::Abort => "exact:abort",
        BuiltinUnit::Request => "exact:request",
        BuiltinUnit::Streams => "exact:streams",
        BuiltinUnit::Base64 => "exact:base64",
        BuiltinUnit::Crypto => "exact:crypto",
        BuiltinUnit::Performance => "exact:performance",
        BuiltinUnit::Events => "exact:events",
        BuiltinUnit::Bodies => "exact:bodies",
        BuiltinUnit::SocketEvents => "exact:socket-events",
        BuiltinUnit::FetchText => "exact:fetch-text",
        _ => "",
    }
}

/// Each platform unit with its module, in the order a program's units are
/// evaluated: a unit follows the units whose globals it reads as it starts.
pub const MODULES: [(BuiltinUnit, &str); 17] = [
    (BuiltinUnit::Intervals, module(BuiltinUnit::Intervals)),
    (BuiltinUnit::Streams, module(BuiltinUnit::Streams)),
    (BuiltinUnit::Base64, module(BuiltinUnit::Base64)),
    (BuiltinUnit::Crypto, module(BuiltinUnit::Crypto)),
    (BuiltinUnit::Performance, module(BuiltinUnit::Performance)),
    (BuiltinUnit::Console, module(BuiltinUnit::Console)),
    (BuiltinUnit::Fetch, module(BuiltinUnit::Fetch)),
    (BuiltinUnit::Url, module(BuiltinUnit::Url)),
    (BuiltinUnit::TextEncoding, module(BuiltinUnit::TextEncoding)),
    (BuiltinUnit::Timers, module(BuiltinUnit::Timers)),
    (BuiltinUnit::Events, module(BuiltinUnit::Events)),
    (BuiltinUnit::Abort, module(BuiltinUnit::Abort)),
    (BuiltinUnit::FetchText, module(BuiltinUnit::FetchText)),
    (BuiltinUnit::Bodies, module(BuiltinUnit::Bodies)),
    (BuiltinUnit::Request, module(BuiltinUnit::Request)),
    (BuiltinUnit::WebSocket, module(BuiltinUnit::WebSocket)),
    (BuiltinUnit::SocketEvents, module(BuiltinUnit::SocketEvents)),
];

pub fn unit_for_global(name: &str) -> u32 {
    (match name {
        "console" => BuiltinUnit::Console,
        "fetch" | "Headers" | "Response" => BuiltinUnit::Fetch,
        "URL" | "URLSearchParams" => BuiltinUnit::Url,
        "TextEncoder" | "TextDecoder" => BuiltinUnit::TextEncoding,
        "setTimeout" | "clearTimeout" => BuiltinUnit::Timers,
        "WebSocket" => BuiltinUnit::WebSocket,
        "setInterval" | "clearInterval" => BuiltinUnit::Intervals,
        "AbortController" | "AbortSignal" => BuiltinUnit::Abort,
        "EventTarget" | "Event" | "DOMException" => BuiltinUnit::Events,
        "Request" => BuiltinUnit::Request,
        "ReadableStream" => BuiltinUnit::Streams,
        "atob" | "btoa" => BuiltinUnit::Base64,
        "crypto" => BuiltinUnit::Crypto,
        "performance" => BuiltinUnit::Performance,
        _ => return 0,
    }) as u32
}

/// A web global beside this family that no unit offers, with what a
/// program uses in its place. The build refuses the name with the fix.
pub fn refused_global(name: &str) -> Option<&'static str> {
    Some(match name {
        "FormData" => "Send the fields as a URLSearchParams or as JSON text",
        "Blob" | "File" => "Hold the bytes as a Uint8Array or an ArrayBuffer",
        "WritableStream" | "TransformStream" => {
            "Read a ReadableStream with getReader() or for await and pass each chunk on"
        }
        "XMLHttpRequest" => "Call fetch",
        "EventSource" => "Read the body of a fetch as a stream",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub struct HostEntry<'a> {
    pub module: &'a str,
    pub name: &'a str,
    pub operation: u32,
    pub arguments: u32,
    pub asynchronous: bool,
}

/// The operations a platform module sends its host.
///
/// One completion a request. A request is completed once: the engine
/// refuses a second completion of it as stale and fails the turn. Where an
/// operation says the host completes a request with null, a completion the
/// host had queued for that request and not yet delivered is dropped, and
/// the null is delivered in its place.
///
/// A fetch is over when `FetchCancel` returns and when one of its requests
/// is completed with a failure. A socket is over when its open is completed
/// with a failure, when a receive is completed with the server's close, and
/// when the completion of the program's `SocketClose` is delivered. The
/// host then completes every other request of that fetch or socket still
/// outstanding once, with null, and delivers no further completion for it:
/// whatever else it had queued it drops, and whatever arrives later it
/// does not deliver. A request the module posts before the completion
/// that ends the fetch or socket has been delivered is one of those
/// requests, and is completed with null.
///
/// A completion is any host value. Where it is not what the operation
/// says, the module does what the operation says of such a completion: it
/// settles what waits and never fails the turn. Two values the engine
/// refuses before a module reads them, and the turn fails: bytes that
/// complete a request of a program that does not link `TypedArrays`, and
/// a number in a record that is not finite. A host sends neither.
#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum Operation {
    /// Arguments are the level and a list of formatted strings. Reply undefined.
    ConsoleWrite = 256,
    /// A fetch identity the program chose, the method, the URL, a list of
    /// header pairs, and the request body: null, text, bytes, or true for
    /// a body that follows by `FetchWrite`. The completion is the head of
    /// the response, delivered when the head arrives and before the body:
    /// a record of `status`, a whole number from 200 to 599 (an interim
    /// response is the host's to answer and is not delivered);
    /// `statusText`, any text; and `headers`, a list of pairs of text in
    /// the order received. A name is an HTTP token and a value holds no
    /// NUL, CR or LF, both of code points up to U+00FF. A name may repeat
    /// and the list has no bound of its own: each pair is charged to the
    /// turn that delivers the head. A failure completion is a transfer
    /// that failed before its head: the fetch is rejected with a
    /// `TypeError` and is over. Any other completion (a status outside the
    /// range, a name or a value outside its alphabet, a pair that is not
    /// two texts, a value that is no such record, null with no cancel
    /// before it) is no head: the module sends `FetchCancel` and rejects
    /// the fetch with a `TypeError` that names the fault.
    Fetch = 257,
    /// Arguments are a timer identity and a delay in milliseconds. The
    /// host answers true when due or false after a recorded cancellation.
    TimerSchedule = 258,
    /// An identity of a scheduled timer. The host acknowledges with undefined.
    TimerCancel = 259,
    /// A socket identity and URL. The completion signals that it opened,
    /// whatever its value; a failure completion, or null with no close
    /// before it, is a connection that was not made, and the socket is over.
    SocketOpen = 260,
    /// A socket identity and a frame, text or bytes, sent synchronously.
    /// Reply undefined.
    SocketSend = 261,
    /// A socket identity, close code (1005 for none) and reason. On an
    /// open socket the host starts the closing handshake and the
    /// completion signals closure, by a value or by a failure: the socket
    /// is over. On a socket whose open has not been delivered the host
    /// abandons the attempt, the socket is over, and this request is
    /// completed with null as the open is. The module also sends it, with
    /// code 1002, for a socket whose receive the host completed with what
    /// is no frame.
    SocketClose = 262,
    /// A socket identity. The completion is the next frame the server
    /// sent on that socket: text, or bytes for a binary frame, either of
    /// any length; a record of a numeric `code` and a `reason` when the
    /// server closed it; or null once the socket is over. One receive is
    /// outstanding at a time, and a frame that arrives with none
    /// outstanding waits for the next. Null retires the request and tells
    /// the program nothing: the host sends it after the program's close,
    /// or for a socket it ends with nothing more to deliver to the session
    /// about it, and the module stops listening. A host that has lost a
    /// connection says so with a failure completion: the program is told
    /// of an error and an unclean close. Any other value is no frame: the
    /// module sends `SocketClose` with code 1002 and tells the program
    /// the same.
    SocketReceive = 263,
    /// A fetch identity and a mode, sent after the head was delivered.
    /// Mode 0: the completion is every byte of the response body that has
    /// arrived and not been read, delivered once at least one has, or
    /// null at its end. Mode 1: the rest of the body as text, decoded as
    /// UTF-8 with a leading byte order mark dropped. Mode 2: the rest of
    /// the body as bytes. An empty body is the empty text or no bytes,
    /// never null. One read is outstanding at a time. A failure
    /// completion is a transfer that failed mid-body: the read is
    /// rejected with a `TypeError` and the fetch is over. No bytes in mode
    /// 0 is read as an empty chunk, and a host that answers each read at
    /// once that way makes the program spin. Any other completion (text
    /// where bytes are asked or bytes where text is, null in mode 1 or 2,
    /// any other value) is no answer: the module sends `FetchCancel` and
    /// rejects the read with a `TypeError` that names the fault.
    FetchRead = 264,
    /// A fetch identity and the next chunk of a streamed request body as
    /// bytes, or null at its end. The completion is the host's demand for
    /// the chunk after it: undefined, and a module reads no other value
    /// differently. One write is outstanding at a time, and the module
    /// sends the next only after that completion. A failure completion is
    /// a request body the host could not send: the fetch is over, the
    /// module sends no further chunk and no cancel, cancels the program's
    /// stream, rejects the fetch with a `TypeError` if its head has not
    /// been delivered, and fails the body of its response if it has. A
    /// write whose fetch ended by another request's failure is completed
    /// with null, and the module sends none after it.
    FetchWrite = 265,
    /// A fetch identity, sent synchronously when the program abandons the
    /// fetch: its signal aborts, its body is cancelled, or a completion
    /// was not what its operation says. The host stops the transfer and
    /// drops what it holds of the body, and the fetch is over: each of
    /// its requests still outstanding (the head, a read, a write) is
    /// completed once, with null, in place of any completion queued for
    /// it. The reply is undefined, or the failure as text when the
    /// transfer had already failed and no read had been answered with
    /// it; any other reply is read as undefined. The module sends it at
    /// most once a fetch and not for a fetch that is over, and a host
    /// answers a second as the first. The host keeps a transfer until the
    /// end of its body has been delivered to a read, a failure of it has
    /// been delivered, or it is cancelled: a cancel can arrive at any
    /// time before that, also after the last byte has arrived, and a
    /// body the program neither reads to its end nor cancels stays with
    /// the host for the session.
    FetchCancel = 266,
}

/// A shaped operation. The linker derives the shell's arity from the same
/// parameter list the door uses to convert JavaScript values.
#[derive(Clone, Copy)]
pub struct DeclaredHostEntry<'a> {
    pub module: &'a str,
    pub name: &'a str,
    pub operation: u32,
    pub asynchronous: bool,
    pub parameters: &'a [(&'a str, crate::Shape)],
}
impl<'a> DeclaredHostEntry<'a> {
    pub fn binding(self) -> HostEntry<'a> {
        HostEntry {
            module: self.module,
            name: self.name,
            operation: self.operation,
            arguments: self.parameters.len() as u32,
            asynchronous: self.asynchronous,
        }
    }
}

const WEBSOCKET_ENTRIES: &[HostEntry<'static>] = &[
    HostEntry {
        module: module(BuiltinUnit::WebSocket),
        name: "open",
        operation: Operation::SocketOpen as u32,
        arguments: 2,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::WebSocket),
        name: "send",
        operation: Operation::SocketSend as u32,
        arguments: 2,
        asynchronous: false,
    },
    HostEntry {
        module: module(BuiltinUnit::WebSocket),
        name: "close",
        operation: Operation::SocketClose as u32,
        arguments: 3,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::WebSocket),
        name: "receive",
        operation: Operation::SocketReceive as u32,
        arguments: 1,
        asynchronous: true,
    },
];

const TIMERS_ENTRIES: &[HostEntry<'static>] = &[
    HostEntry {
        module: module(BuiltinUnit::Timers),
        name: "schedule",
        operation: Operation::TimerSchedule as u32,
        arguments: 2,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::Timers),
        name: "cancel",
        operation: Operation::TimerCancel as u32,
        arguments: 1,
        asynchronous: false,
    },
];

const CONSOLE_ENTRIES: &[HostEntry<'static>] = &[HostEntry {
    module: module(BuiltinUnit::Console),
    name: "write",
    operation: Operation::ConsoleWrite as u32,
    arguments: 2,
    asynchronous: false,
}];

const FETCH_ENTRIES: &[HostEntry<'static>] = &[
    HostEntry {
        module: module(BuiltinUnit::Fetch),
        name: "request",
        operation: Operation::Fetch as u32,
        arguments: 5,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::Fetch),
        name: "read",
        operation: Operation::FetchRead as u32,
        arguments: 2,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::Fetch),
        name: "write",
        operation: Operation::FetchWrite as u32,
        arguments: 2,
        asynchronous: true,
    },
    HostEntry {
        module: module(BuiltinUnit::Fetch),
        name: "cancel",
        operation: Operation::FetchCancel as u32,
        arguments: 1,
        asynchronous: false,
    },
];

/// Host operations available to a verified program selecting this unit.
pub const fn entries(unit: BuiltinUnit) -> &'static [HostEntry<'static>] {
    match unit {
        BuiltinUnit::Fetch => FETCH_ENTRIES,
        BuiltinUnit::Console => CONSOLE_ENTRIES,
        BuiltinUnit::Timers => TIMERS_ENTRIES,
        BuiltinUnit::WebSocket => WEBSOCKET_ENTRIES,
        _ => &[],
    }
}

/// Platform modules an adapter imports, with the modules those import.
pub const fn requires(unit: BuiltinUnit) -> u32 {
    match unit {
        BuiltinUnit::Intervals => BuiltinUnit::Timers as u32,
        BuiltinUnit::Abort => BuiltinUnit::Events as u32,
        BuiltinUnit::WebSocket => BuiltinUnit::Url as u32,
        BuiltinUnit::Streams => BuiltinUnit::TextEncoding as u32,
        BuiltinUnit::FetchText | BuiltinUnit::Bodies => {
            BuiltinUnit::Fetch as u32 | BuiltinUnit::Url as u32
        }
        BuiltinUnit::SocketEvents => {
            BuiltinUnit::WebSocket as u32 | BuiltinUnit::Url as u32 | BuiltinUnit::Events as u32
        }
        BuiltinUnit::Request => {
            BuiltinUnit::Bodies as u32
                | BuiltinUnit::Fetch as u32
                | BuiltinUnit::Url as u32
                | BuiltinUnit::Abort as u32
                | BuiltinUnit::Events as u32
        }
        _ => 0,
    }
}

/// The units no program names, which the build chooses for it.
pub const CHOSEN: u32 =
    BuiltinUnit::FetchText as u32 | BuiltinUnit::Bodies as u32 | BuiltinUnit::SocketEvents as u32;

/// The units a program links beside the ones it names. `exact:fetch` is the
/// operations of a fetch and its headers; what fetches is one of two units
/// over it. A program that links abort signals or streams can hand `fetch`
/// a signal or a stream, and links `exact:bodies`, which sends and reads a
/// body in every form. Any other links `exact:fetch-text`, a fetch that
/// sends text and is read whole as text. `exact:socket` is a socket of text
/// frames with handler attributes alone. A program that also links events
/// can add a listener to one, and links `exact:socket-events`, whose
/// `WebSocket` takes its place.
const fn joined(mask: u32) -> u32 {
    let more = BuiltinUnit::Abort as u32 | BuiltinUnit::Streams as u32;
    let fetch = mask & BuiltinUnit::Fetch as u32 != 0;
    let bodies = mask & BuiltinUnit::Bodies as u32 != 0 || fetch && mask & more != 0;
    let sockets =
        mask & BuiltinUnit::WebSocket as u32 != 0 && mask & BuiltinUnit::Events as u32 != 0;
    mask | if bodies {
        BuiltinUnit::Bodies as u32
    } else if fetch {
        BuiltinUnit::FetchText as u32
    } else {
        0
    } | if sockets {
        BuiltinUnit::SocketEvents as u32
    } else {
        0
    }
}

/// `mask` with the units its units import and the units the build chooses.
pub fn with_dependencies(mut mask: u32) -> u32 {
    loop {
        let next = joined(
            MODULES
                .iter()
                .filter(|(unit, _)| mask & *unit as u32 != 0)
                .fold(mask, |mask, (unit, _)| mask | requires(*unit)),
        );
        if next == mask {
            return mask;
        }
        mask = next;
    }
}

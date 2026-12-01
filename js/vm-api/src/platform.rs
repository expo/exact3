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
    | BuiltinUnit::Crypto as u32;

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
        _ => "",
    }
}

/// Each platform unit with its module.
pub const MODULES: [(BuiltinUnit, &str); 13] = [
    (BuiltinUnit::Intervals, module(BuiltinUnit::Intervals)),
    (BuiltinUnit::Abort, module(BuiltinUnit::Abort)),
    (BuiltinUnit::Streams, module(BuiltinUnit::Streams)),
    (BuiltinUnit::Request, module(BuiltinUnit::Request)),
    (BuiltinUnit::Base64, module(BuiltinUnit::Base64)),
    (BuiltinUnit::Crypto, module(BuiltinUnit::Crypto)),
    (BuiltinUnit::Performance, module(BuiltinUnit::Performance)),
    (BuiltinUnit::Console, module(BuiltinUnit::Console)),
    (BuiltinUnit::Fetch, module(BuiltinUnit::Fetch)),
    (BuiltinUnit::Url, module(BuiltinUnit::Url)),
    (BuiltinUnit::TextEncoding, module(BuiltinUnit::TextEncoding)),
    (BuiltinUnit::Timers, module(BuiltinUnit::Timers)),
    (BuiltinUnit::WebSocket, module(BuiltinUnit::WebSocket)),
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
        "AbortController" | "AbortSignal" | "EventTarget" | "Event" | "DOMException" => {
            BuiltinUnit::Abort
        }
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

#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum Operation {
    /// Arguments are the level and a list of formatted strings. Reply undefined.
    ConsoleWrite = 256,
    /// A fetch identity the program chose, the method, the URL, a list of
    /// header pairs, and the request body: null, text, bytes, or true for
    /// a body that follows by `FetchWrite`. The completion is the head of
    /// the response as a record of status, statusText and headers (a list
    /// of pairs), delivered when the head arrives and before the body. A
    /// failure completion is a transfer that failed before its head.
    Fetch = 257,
    /// Arguments are a timer identity and a delay in milliseconds. The
    /// host answers true when due or false after a recorded cancellation.
    TimerSchedule = 258,
    /// An identity of a scheduled timer. The host acknowledges with undefined.
    TimerCancel = 259,
    /// A socket identity and URL. The completion signals that it opened;
    /// a failure completion is a connection that was not made.
    SocketOpen = 260,
    /// A socket identity and a frame, text or bytes, sent synchronously.
    /// Reply undefined.
    SocketSend = 261,
    /// A socket identity, close code (1005 for none) and reason. On an
    /// open socket the host starts the closing handshake and the
    /// completion signals closure. On a socket still connecting the host
    /// abandons the attempt and completes this and the open with null.
    SocketClose = 262,
    /// A socket identity. The completion is the next frame the server
    /// sent on that socket: text, or bytes for a binary frame; a record of
    /// code and reason when the server closed it; or null once a close
    /// the program began has finished. One receive is outstanding at a time.
    SocketReceive = 263,
    /// A fetch identity and a mode. Mode 0: the completion is every byte of
    /// the response body that has arrived and not been read, or null at its
    /// end. Mode 1: the rest of the body as text, decoded as UTF-8 with a
    /// leading byte order mark dropped. Mode 2: the rest of the body as
    /// bytes. A failure completion is a transfer that failed mid-body. One
    /// read is outstanding at a time.
    FetchRead = 264,
    /// A fetch identity and the next chunk of a streamed request body as
    /// bytes, or null at its end. The completion is the host's demand for
    /// the chunk after it.
    FetchWrite = 265,
    /// A fetch identity, sent synchronously when the program abandons the
    /// fetch. The host stops the transfer, drops what it holds of the body,
    /// and completes each request of that fetch still outstanding (the
    /// head, a read, a write) once, with null. The reply is undefined, or
    /// the failure as text when the transfer had already failed and no
    /// read had been answered with it.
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
        BuiltinUnit::Intervals | BuiltinUnit::Abort => BuiltinUnit::Timers as u32,
        BuiltinUnit::Fetch => BuiltinUnit::Url as u32,
        BuiltinUnit::Streams => BuiltinUnit::TextEncoding as u32,
        BuiltinUnit::WebSocket => {
            BuiltinUnit::Url as u32 | BuiltinUnit::Abort as u32 | BuiltinUnit::Timers as u32
        }
        BuiltinUnit::Request => {
            BuiltinUnit::Fetch as u32
                | BuiltinUnit::Url as u32
                | BuiltinUnit::Abort as u32
                | BuiltinUnit::Timers as u32
        }
        _ => 0,
    }
}

pub fn with_dependencies(mask: u32) -> u32 {
    MODULES
        .iter()
        .filter(|(unit, _)| mask & *unit as u32 != 0)
        .fold(mask, |mask, (unit, _)| mask | requires(*unit))
}

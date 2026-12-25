//! OBEX for Object Push, both sides, without any Bluetooth. Written from the
//! OBEX (IrOBEX 1.5) and Object Push Profile specifications.

use serde_json::{Value, json};

use crate::inbox::{Inbox, IncomingFile};

mod code {
    pub const CONNECT: u8 = 0x80;
    pub const DISCONNECT: u8 = 0x81;
    pub const PUT: u8 = 0x02;
    pub const ABORT: u8 = 0xFF;
    pub const FINAL: u8 = 0x80;
    pub const CONTINUE: u8 = 0x90;
    pub const SUCCESS: u8 = 0xA0;
    pub const BAD_REQUEST: u8 = 0xC0;
    pub const FORBIDDEN: u8 = 0xC3;
    pub const TOO_LARGE: u8 = 0xCD;
    pub const INTERNAL_ERROR: u8 = 0xD0;
    pub const NOT_IMPLEMENTED: u8 = 0xD1;
}

fn code_name(code: u8) -> &'static str {
    match code {
        code::CONTINUE => "Continue",
        code::SUCCESS => "Success",
        code::BAD_REQUEST => "Bad Request",
        0xC1 => "Unauthorized",
        code::FORBIDDEN => "Forbidden",
        0xC4 => "Not Found",
        0xC6 => "Not Acceptable",
        0xCB => "Length Required",
        code::TOO_LARGE => "Requested Entity Too Large",
        0xCF => "Unsupported Media Type",
        code::INTERNAL_ERROR => "Internal Server Error",
        code::NOT_IMPLEMENTED => "Not Implemented",
        0xD3 => "Service Unavailable",
        _ => "unknown",
    }
}

mod header {
    pub const NAME: u8 = 0x01;
    pub const TYPE: u8 = 0x42;
    pub const LENGTH: u8 = 0xC3;
    pub const BODY: u8 = 0x48;
    pub const END_OF_BODY: u8 = 0x49;
}

const VERSION: u8 = 0x10;
/// Every device takes this much
pub const MIN_PACKET: usize = 255;
pub const DEFAULT_MAX_PACKET: usize = 0x2000;

fn with_length(first: u8, content: &[u8]) -> Vec<u8> {
    let length = (content.len() as u16 + 3).to_be_bytes();
    [&[first], &length[..], content].concat()
}

fn text_header(id: u8, text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    if !bytes.is_empty() {
        bytes.extend([0, 0]);
    }
    with_length(id, &bytes)
}

fn number_header(id: u8, number: u32) -> Vec<u8> {
    [&[id], &number.to_be_bytes()[..]].concat()
}

/// A header's value; its two top bits say how it is written
#[derive(Debug, Clone, PartialEq, Eq)]
enum Field {
    Text(String),
    Bytes(Vec<u8>),
    Number(u32),
}

fn read_headers(mut data: &[u8]) -> Result<Vec<(u8, Field)>, String> {
    let mut headers = Vec::new();
    while let Some((&id, rest)) = data.split_first() {
        let kind = id >> 6;
        let (value, after) = if kind >= 2 {
            let (number, after) =
                rest.split_at_checked(if kind == 2 { 1 } else { 4 }).ok_or("a header is cut short")?;
            (Field::Number(number.iter().fold(0, |n, b| n << 8 | u32::from(*b))), after)
        } else {
            let length = rest.first_chunk().map_or(0, |l| usize::from(u16::from_be_bytes(*l)));
            let wrong = "a header has a wrong length";
            let content = length.checked_sub(3).ok_or(wrong)?;
            let (bytes, after) = rest[2..].split_at_checked(content).ok_or(wrong)?;
            let value = if kind == 0 {
                let (units, odd) = bytes.as_chunks::<2>();
                let units: Vec<u16> = units.iter().map(|u| u16::from_be_bytes(*u)).take_while(|u| *u != 0).collect();
                let text = String::from_utf16(&units).ok().filter(|_| odd.is_empty());
                Field::Text(text.ok_or("a text header is not UTF-16")?)
            } else {
                Field::Bytes(bytes.to_vec())
            };
            (value, after)
        };
        headers.push((id, value));
        data = after;
    }
    Ok(headers)
}

/// Cuts a stream into packets
struct PacketReader {
    max_packet: usize,
    buffer: Vec<u8>,
}

impl PacketReader {
    /// The next complete packet
    fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(&[_, high, low]) = self.buffer.first_chunk() else { return Ok(None) };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if !(3..=self.max_packet).contains(&length) {
            return Err(format!("a packet of {length} bytes, expected 3 to {}", self.max_packet));
        }
        if self.buffer.len() < length {
            return Ok(None);
        }
        let after = self.buffer.split_off(length);
        Ok(Some(std::mem::replace(&mut self.buffer, after)))
    }
}

/// What the receiving side wants done after some bytes came in
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Send(Vec<u8>),
    /// file_received, file_refused, file_aborted or obex_error, with fields
    Event(&'static str, Value),
}

/// One connection of the receiving side
pub struct ObexServer {
    max_packet: usize,
    reader: PacketReader,
    connected: bool,
    /// The sender broke the protocol, or the connection is gone
    pub closed: bool,
    incoming: Option<IncomingFile>,
    output: Vec<Output>,
}

impl ObexServer {
    pub fn new(max_packet: usize) -> ObexServer {
        ObexServer {
            max_packet,
            reader: PacketReader { max_packet, buffer: Vec::new() },
            connected: false,
            closed: false,
            incoming: None,
            output: Vec::new(),
        }
    }

    pub fn feed(&mut self, data: &[u8], inbox: &mut Inbox) -> Vec<Output> {
        if !self.closed {
            self.reader.buffer.extend_from_slice(data);
        }
        while !self.closed {
            let result = match self.reader.next() {
                Ok(None) => break,
                Ok(Some(packet)) => self.on_request(&packet, inbox),
                Err(e) => Err(Problem::Protocol(e)),
            };
            match result {
                Ok(()) => {}
                Err(Problem::Protocol(error)) => {
                    self.answer(code::BAD_REQUEST);
                    self.closed = true;
                    self.give_up("obex_error", json!({"error": error}));
                }
                Err(Problem::File(e)) => {
                    self.answer(code::INTERNAL_ERROR);
                    self.give_up("obex_error", json!({"error": format!("the file could not be written ({e})")}));
                }
            }
        }
        std::mem::take(&mut self.output)
    }

    /// The connection went down
    pub fn close(&mut self) -> Vec<Output> {
        self.closed = true;
        if self.incoming.is_some() {
            self.give_up("file_aborted", json!({"reason": "the connection closed"}));
        }
        std::mem::take(&mut self.output)
    }

    fn answer(&mut self, code: u8) {
        self.output.push(Output::Send(with_length(code, &[])));
    }

    /// Forgets the file under way, if any
    fn give_up(&mut self, kind: &'static str, mut fields: Value) {
        if let Some(file) = self.incoming.take() {
            fields["name"] = file.name.clone().into();
            fields["size"] = file.size.into();
            file.discard();
        }
        self.output.push(Output::Event(kind, fields));
    }

    fn refuse(&mut self, code: u8, reason: &str) {
        self.answer(code);
        self.give_up("file_refused", json!({"reason": reason, "code": code_name(code)}));
    }

    fn on_request(&mut self, packet: &[u8], inbox: &mut Inbox) -> Result<(), Problem> {
        match packet[0] {
            code::CONNECT => {
                let headers = packet.get(7..).ok_or("the Connect request is cut short")?;
                read_headers(headers)?;
                self.connected = true;
                let [high, low] = (self.max_packet as u16).to_be_bytes();
                self.output.push(Output::Send(with_length(code::SUCCESS, &[VERSION, 0, high, low])));
            }
            code::DISCONNECT => {
                self.connected = false;
                self.answer(code::SUCCESS);
            }
            code::ABORT => {
                self.answer(code::SUCCESS);
                if self.incoming.is_some() {
                    self.give_up("file_aborted", json!({"reason": "the sender aborted"}));
                }
            }
            put if put & !code::FINAL == code::PUT => {
                let headers = read_headers(&packet[3..])?;
                self.put(headers, put & code::FINAL != 0, inbox)?;
            }
            _ => self.answer(code::NOT_IMPLEMENTED),
        }
        Ok(())
    }

    fn put(&mut self, headers: Vec<(u8, Field)>, last: bool, inbox: &mut Inbox) -> Result<(), Problem> {
        if !self.connected {
            self.refuse(code::BAD_REQUEST, "Put without Connect");
            return Ok(());
        }
        let has_body = headers.iter().any(|(id, _)| matches!(*id, header::BODY | header::END_OF_BODY));
        let file = match &mut self.incoming {
            Some(file) => file,
            None if last && !has_body => {
                // A Put without a body asks to delete the file
                self.refuse(code::FORBIDDEN, "a request to delete a file");
                return Ok(());
            }
            none => none.insert(inbox.open()?),
        };
        let mut body = Vec::new();
        for (id, value) in headers {
            match (id, value) {
                (header::NAME, Field::Text(name)) if file.sent_name.is_empty() => file.set_name(name),
                (header::TYPE, Field::Bytes(kind)) => {
                    let kind = kind.split(|b| *b == 0).next().unwrap_or_default();
                    file.kind = Some(String::from_utf8_lossy(kind).into_owned());
                }
                (header::LENGTH, Field::Number(length)) => file.announced = Some(length.into()),
                (header::BODY | header::END_OF_BODY, Field::Bytes(part)) => body.extend(part),
                _ => {}
            }
        }
        if file.announced.unwrap_or(0).max(file.size + body.len() as u64) > inbox.max_size {
            self.refuse(code::TOO_LARGE, &format!("larger than {} bytes", inbox.max_size));
            return Ok(());
        }
        file.write(&body)?;
        if !last {
            self.answer(code::CONTINUE);
        } else if let Some(file) = self.incoming.take() {
            let about = inbox.place(file)?;
            self.answer(code::SUCCESS);
            self.output.push(Output::Event("file_received", about));
        }
        Ok(())
    }
}

enum Problem {
    Protocol(String),
    File(std::io::Error),
}

impl From<String> for Problem {
    fn from(why: String) -> Problem {
        Problem::Protocol(why)
    }
}

impl From<&str> for Problem {
    fn from(why: &str) -> Problem {
        Problem::Protocol(why.into())
    }
}

impl From<std::io::Error> for Problem {
    fn from(why: std::io::Error) -> Problem {
        Problem::File(why)
    }
}

/// The bytes that came for a sending side
#[derive(Default)]
pub struct Answers {
    buffer: Vec<u8>,
    pub closed: bool,
}

impl Answers {
    pub fn feed(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    /// The next answer, once it is complete
    pub fn next(&mut self, max_packet: usize) -> Option<Result<Vec<u8>, String>> {
        let mut reader = PacketReader { max_packet, buffer: std::mem::take(&mut self.buffer) };
        let found = reader.next().transpose();
        self.buffer = reader.buffer;
        found.or_else(|| self.closed.then(|| Err("the connection closed".into())))
    }
}

/// The way of a sending side to the receiver
pub trait Connection {
    /// Sends a request and waits for the whole answer
    fn ask(&mut self, request: Vec<u8>, max_packet: usize) -> Result<Vec<u8>, String>;
}

/// The sending side
pub struct ObexClient<C> {
    connection: C,
    max_packet: usize,
    /// The packets both sides take, once connected
    packet_size: usize,
}

impl<C: Connection> ObexClient<C> {
    pub fn new(connection: C, max_packet: usize) -> ObexClient<C> {
        ObexClient { connection, max_packet, packet_size: MIN_PACKET }
    }

    fn ask(&mut self, request: Vec<u8>, expected: u8) -> Result<Vec<u8>, String> {
        let answer = self.connection.ask(request, self.max_packet)?;
        let code = answer[0];
        if code == expected {
            Ok(answer)
        } else {
            Err(format!("the receiver answered {} (0x{code:02X})", code_name(code)))
        }
    }

    /// Returns the packet size to use: the smaller of both sides'
    pub fn connect(&mut self) -> Result<usize, String> {
        let [high, low] = (self.max_packet as u16).to_be_bytes();
        let answer = self.ask(with_length(code::CONNECT, &[VERSION, 0, high, low]), code::SUCCESS)?;
        let theirs = answer.get(5..7).ok_or("the Connect answer is cut short")?;
        let theirs = usize::from(u16::from_be_bytes([theirs[0], theirs[1]]));
        self.packet_size = theirs.min(self.max_packet).max(MIN_PACKET);
        Ok(self.packet_size)
    }

    /// Sends one file; returns the number of Put requests. With
    /// `abort_after`, sends Abort once that many bytes are out.
    pub fn put(
        &mut self,
        name: &str,
        data: &[u8],
        kind: Option<&str>,
        abort_after: Option<usize>,
    ) -> Result<usize, String> {
        let kind = kind.map(|k| with_length(header::TYPE, &[k.as_bytes(), &[0]].concat()));
        let length = number_header(header::LENGTH, data.len() as u32);
        let mut pending: Vec<Vec<u8>> =
            [Some(text_header(header::NAME, name)), kind, Some(length)].into_iter().flatten().collect();
        let room = self.packet_size - 3;
        if pending.iter().any(|h| h.len() > room) {
            return Err("the name or type does not fit into one packet".into());
        }
        let (mut left, mut requests) = (data, 0);
        loop {
            let mut headers = Vec::new();
            while pending.first().is_some_and(|h| headers.len() + h.len() <= room) {
                headers.extend(pending.remove(0));
            }
            let mut last = false;
            // The length of the body's own header
            if let Some(space) = (room - headers.len()).checked_sub(3).filter(|_| pending.is_empty()) {
                let (part, after) = left.split_at(left.len().min(space));
                left = after;
                last = left.is_empty();
                if last || !part.is_empty() {
                    headers.extend(with_length(if last { header::END_OF_BODY } else { header::BODY }, part));
                }
            }
            requests += 1;
            if abort_after.is_some_and(|after| last || data.len() - left.len() >= after) {
                // The last packet is held back: it would complete the file
                if !last {
                    self.ask(with_length(code::PUT, &headers), code::CONTINUE)?;
                }
                self.ask(with_length(code::ABORT, &[]), code::SUCCESS)?;
                return Ok(requests);
            }
            if last {
                self.ask(with_length(code::PUT | code::FINAL, &headers), code::SUCCESS)?;
                return Ok(requests);
            }
            self.ask(with_length(code::PUT, &headers), code::CONTINUE)?;
        }
    }

    pub fn disconnect(&mut self) -> Result<(), String> {
        self.ask(with_length(code::DISCONNECT, &[]), code::SUCCESS).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A receiving side in a directory of its own
    struct Receiver {
        folder: PathBuf,
        inbox: Inbox,
        server: ObexServer,
        events: Vec<(&'static str, Value)>,
        /// The bytes that arrive at once
        piece: usize,
    }

    impl Receiver {
        fn new(max_size: u64, max_packet: usize) -> Receiver {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let folder = std::env::temp_dir().join(format!("bluecaster-emu-peer-obex-{}-{number}", std::process::id()));
            let inbox = Inbox::new(folder.clone(), max_size).unwrap();
            Receiver { folder, inbox, server: ObexServer::new(max_packet), events: Vec::new(), piece: 100 }
        }

        /// The answers to some bytes
        fn feed(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
            let output: Vec<Output> =
                data.chunks(self.piece).flat_map(|part| self.server.feed(part, &mut self.inbox)).collect();
            self.sort(output)
        }

        fn sort(&mut self, output: Vec<Output>) -> Vec<Vec<u8>> {
            let mut answers = Vec::new();
            for output in output {
                match output {
                    Output::Send(answer) => answers.push(answer),
                    Output::Event(kind, fields) => self.events.push((kind, fields)),
                }
            }
            answers
        }

        fn connect(&mut self) {
            self.feed(&with_length(code::CONNECT, &[VERSION, 0, 4, 0]));
        }

        fn files(&self) -> usize {
            std::fs::read_dir(&self.folder).unwrap().count()
        }
    }

    impl Drop for Receiver {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Connection for &mut Receiver {
        fn ask(&mut self, request: Vec<u8>, max_packet: usize) -> Result<Vec<u8>, String> {
            let mut answers = Answers::default();
            for answer in self.feed(&request) {
                answers.feed(&answer);
            }
            answers.closed = true;
            answers.next(max_packet).expect("an answer or the end")
        }
    }

    fn send(receiver: &mut Receiver, name: &str, data: &[u8], max_packet: usize, abort: Option<usize>) -> usize {
        let mut client = ObexClient::new(receiver, max_packet);
        let agreed = client.connect().unwrap();
        client.put(name, data, Some("text/plain"), abort).unwrap();
        client.disconnect().unwrap();
        agreed
    }

    #[test]
    fn sizes_around_the_packet_size() {
        for size in [0, 1, 180, 199, 200, 201, 252, 255, 5000] {
            let mut receiver = Receiver::new(1 << 20, 255);
            let data: Vec<u8> = (0..size).map(|i| (i * 7) as u8).collect();
            assert_eq!(send(&mut receiver, "a.bin", &data, 1024, None), 255);
            assert_eq!(std::fs::read(receiver.folder.join("a.bin")).unwrap(), data, "{size}");
            assert_eq!(receiver.events[0].1["type"], "text/plain");
        }
    }

    #[test]
    fn a_long_name_takes_a_packet_of_its_own() {
        let mut receiver = Receiver::new(1 << 20, 1024);
        let name = "n".repeat(118) + ".txt";
        send(&mut receiver, &name, b"abc", 255, None);
        assert_eq!(receiver.events[0].1["sent_name"], json!(name));
        let mut client = ObexClient::new(&mut receiver, 255);
        client.connect().unwrap();
        assert!(client.put(&"n".repeat(130), b"", None, None).is_err());
    }

    #[test]
    fn an_abort_leaves_no_file() {
        let mut receiver = Receiver::new(1 << 20, 1024);
        send(&mut receiver, "a.bin", &[0; 5000], 1024, Some(2000));
        assert_eq!(receiver.events.last().unwrap().0, "file_aborted");
        assert_eq!(receiver.files(), 0);
    }

    #[test]
    fn a_lost_connection_leaves_no_file() {
        let mut receiver = Receiver::new(1 << 20, 1024);
        receiver.connect();
        let headers = [text_header(header::NAME, "x"), with_length(header::BODY, b"12")].concat();
        receiver.feed(&with_length(code::PUT, &headers));
        assert_eq!(receiver.files(), 1);
        let output = receiver.server.close();
        receiver.sort(output);
        assert_eq!(receiver.events[0].0, "file_aborted");
        assert_eq!(receiver.files(), 0);
    }

    #[test]
    fn the_size_limit_holds_without_a_length() {
        let mut receiver = Receiver::new(10, 1024);
        receiver.connect();
        let part = with_length(code::PUT, &with_length(header::BODY, b"12345678"));
        assert_eq!(receiver.feed(&part)[0][0], code::CONTINUE);
        assert_eq!(receiver.feed(&part)[0][0], code::TOO_LARGE);
        assert_eq!(receiver.files(), 0);
    }

    /// Packets written out by hand from the specification
    #[test]
    fn known_bytes() {
        let mut receiver = Receiver::new(1 << 20, 1024);
        assert_eq!(receiver.feed(&[0x80, 0, 7, 0x10, 0, 0x20, 0]), [[0xA0, 0, 7, 0x10, 0, 4, 0]]);
        let put = b"\x82\0\x17\x01\0\x09\0a\0b\0\0\xC3\0\0\0\x01\x49\0\x06zzz";
        assert_eq!(receiver.feed(put), [[0xA0, 0, 3]]);
        let (_, file) = &receiver.events[0];
        assert_eq!((&file["name"], &file["size"], &file["announced_size"]), (&json!("ab"), &json!(3), &json!(1)));
        assert_eq!(receiver.feed(&[0x81, 0, 3]), [[0xA0, 0, 3]]);
    }

    #[test]
    fn what_is_refused() {
        let mut receiver = Receiver::new(1 << 20, 1024);
        let body = with_length(header::END_OF_BODY, b"x");
        assert_eq!(receiver.feed(&with_length(0x82, &body))[0][0], code::BAD_REQUEST, "no Connect");
        receiver.connect();
        assert_eq!(receiver.feed(&with_length(0x82, &text_header(1, "x")))[0][0], code::FORBIDDEN, "delete");
        assert_eq!(receiver.feed(&with_length(0x83, &[]))[0][0], code::NOT_IMPLEMENTED, "Get");
        let broken: [&[u8]; 6] = [
            &[0x80, 0, 2],
            &[0x82, 0xFF, 0xFF],
            &with_length(code::PUT, &[1, 0, 2]),
            &with_length(code::PUT, &[0x48, 0, 9, b'a']),
            &with_length(code::PUT, &[0xC3, 0]),
            &with_length(code::PUT, &[1, 0]),
        ];
        for broken in broken {
            let mut receiver = Receiver::new(1 << 20, 1024);
            receiver.connect();
            assert_eq!(receiver.feed(broken)[0][0], code::BAD_REQUEST);
            assert!(receiver.server.closed, "{broken:?}");
            assert_eq!(receiver.files(), 0);
        }
    }
}

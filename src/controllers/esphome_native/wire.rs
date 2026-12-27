//! ESPHome's native protocol, as much of it as watering needs.
//!
//! A message is a number and a protobuf payload. Without a key it travels as
//! `0x00, size, number, payload` with both counts as varints. With one, every
//! frame is `0x01, length (u16)`, and what is inside goes through a Noise
//! handshake (`Noise_NNpsk0_25519_ChaChaPoly_SHA256`, the node's key as the
//! shared secret) and is encrypted from then on.
//!
//! The numbers and fields are those of `api.proto` in ESPHome 2026.12. A field
//! this file does not know is skipped, as protobuf asks for, so a newer node
//! is read the same way.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(test)]
use super::tests::network;
use crate::failure::{Failure, FailureCode};

pub(super) type WireResult<T> = Result<T, Box<Failure>>;

/// The message numbers used here.
pub(super) mod id {
    pub const HELLO_REQUEST: u16 = 1;
    pub const HELLO_RESPONSE: u16 = 2;
    pub const AUTH_REQUEST: u16 = 3;
    pub const AUTH_RESPONSE: u16 = 4;
    pub const DISCONNECT_REQUEST: u16 = 5;
    pub const DISCONNECT_RESPONSE: u16 = 6;
    pub const PING_REQUEST: u16 = 7;
    pub const PING_RESPONSE: u16 = 8;
    pub const DEVICE_INFO_REQUEST: u16 = 9;
    pub const DEVICE_INFO_RESPONSE: u16 = 10;
    pub const LIST_ENTITIES_REQUEST: u16 = 11;
    pub const LIST_SWITCH: u16 = 17;
    pub const LIST_DONE: u16 = 19;
    /// Nothing a node sends.
    #[cfg(test)]
    pub const TEST_PANIC: u16 = u16::MAX;
    pub const SUBSCRIBE_STATES: u16 = 20;
    pub const SWITCH_STATE: u16 = 26;
    pub const SWITCH_COMMAND: u16 = 33;
    pub const LIST_VALVE: u16 = 109;
    pub const VALVE_STATE: u16 = 110;
    pub const VALVE_COMMAND: u16 = 111;
}

/// No node sends more than this in one message: its own limit is 32 KiB.
const FRAME_MAX: usize = 65_535;
/// How long one write may take. A node on the local network that takes no bytes
/// for this long is not reading any more.
const WRITE_WAIT: Duration = Duration::from_secs(5);
const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
/// The protocol's name and the length of the client's hello, which is empty.
pub(super) const PROLOGUE: &[u8] = b"NoiseAPIInit\0\0";
/// What Noise adds to a message.
const TAG: usize = 16;

pub(super) const OPERATION: &str = "ESPHome connection";

fn fail(code: FailureCode) -> Box<Failure> {
    Box::new(Failure::new(code, OPERATION))
}

fn malformed(kind: &'static str) -> Box<Failure> {
    let mut failure = Failure::new(FailureCode::StreamProtocol, OPERATION);
    failure.error_kind = Some(kind);
    Box::new(failure)
}

fn io(error: &std::io::Error) -> Box<Failure> {
    Box::new(Failure::from_io(FailureCode::Connection, OPERATION, error))
}

// ----- protobuf -----

/// A payload being written. Fields go in by number; a value that is the
/// protobuf default is written too, which every reader accepts.
#[derive(Default)]
pub(super) struct Payload(pub Vec<u8>);

impl Payload {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    pub fn uint(mut self, field: u32, value: u64) -> Self {
        self.varint(u64::from(field) << 3);
        self.varint(value);
        self
    }

    pub fn flag(self, field: u32, value: bool) -> Self {
        self.uint(field, u64::from(value))
    }

    pub fn fixed32(mut self, field: u32, value: u32) -> Self {
        self.varint(u64::from(field) << 3 | 5);
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn float(self, field: u32, value: f32) -> Self {
        self.fixed32(field, value.to_bits())
    }

    pub fn text(mut self, field: u32, value: &str) -> Self {
        self.varint(u64::from(field) << 3 | 2);
        self.varint(value.len() as u64);
        self.0.extend_from_slice(value.as_bytes());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Value<'a> {
    Varint(u64),
    Fixed32(u32),
    Bytes(&'a [u8]),
}

/// A payload read into its fields. The last one of a number wins, as in
/// protobuf.
pub(super) struct Fields<'a>(Vec<(u32, Value<'a>)>);

fn take_varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    if bytes.len() < count {
        return None;
    }
    let (head, rest) = bytes.split_at(count);
    *bytes = rest;
    Some(head)
}

/// One field off the front. A field of a kind that nothing here reads comes back
/// without its value.
fn take_field<'a>(bytes: &mut &'a [u8]) -> Option<(u32, Option<Value<'a>>)> {
    let tag = take_varint(bytes)?;
    let number = u32::try_from(tag >> 3).ok()?;
    let value = match tag & 7 {
        0 => Some(Value::Varint(take_varint(bytes)?)),
        1 => {
            take(bytes, 8)?;
            None
        }
        2 => {
            let count = usize::try_from(take_varint(bytes)?).ok()?;
            Some(Value::Bytes(take(bytes, count)?))
        }
        5 => {
            let raw = take(bytes, 4)?.try_into().ok()?;
            Some(Value::Fixed32(u32::from_le_bytes(raw)))
        }
        _ => return None,
    };
    Some((number, value))
}

impl<'a> Fields<'a> {
    pub fn read(mut bytes: &'a [u8]) -> WireResult<Self> {
        let mut fields = Vec::new();
        while !bytes.is_empty() {
            match take_field(&mut bytes) {
                Some((number, Some(value))) => fields.push((number, value)),
                Some((_, None)) => {}
                None => return Err(malformed("unreadable_message")),
            }
        }
        Ok(Self(fields))
    }

    fn get(&self, field: u32) -> Option<Value<'a>> {
        let found = self.0.iter().rev().find(|(number, _)| *number == field);
        found.map(|(_, value)| *value)
    }

    pub fn uint(&self, field: u32) -> u64 {
        match self.get(field) {
            Some(Value::Varint(value)) => value,
            _ => 0,
        }
    }

    pub fn flag(&self, field: u32) -> bool {
        self.uint(field) != 0
    }

    pub fn fixed32(&self, field: u32) -> u32 {
        match self.get(field) {
            Some(Value::Fixed32(value)) => value,
            _ => 0,
        }
    }

    pub fn float(&self, field: u32) -> f32 {
        f32::from_bits(self.fixed32(field))
    }

    pub fn text(&self, field: u32) -> String {
        match self.get(field) {
            Some(Value::Bytes(value)) => String::from_utf8_lossy(value).into_owned(),
            _ => String::new(),
        }
    }
}

// ----- frames -----

pub(super) struct Message {
    pub id: u16,
    pub payload: Vec<u8>,
}

/// One encrypted frame around a body.
pub(super) fn noise_frame(body: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x01];
    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
    frame.extend_from_slice(body);
    frame
}

/// Take one encrypted frame's body off the front of what has arrived.
/// `None`: it is not all there yet.
fn take_noise_frame(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let length = usize::from(u16::from_be_bytes([*buffer.get(1)?, *buffer.get(2)?]));
    if buffer.len() < 3 + length {
        return None;
    }
    let body = buffer[3..3 + length].to_vec();
    buffer.drain(..3 + length);
    Some(body)
}

fn take_plain_message(buffer: &mut Vec<u8>) -> WireResult<Option<Message>> {
    // The indicator byte was looked at before.
    let mut rest = &buffer[1..];
    let (Some(size), Some(number)) = (take_varint(&mut rest), take_varint(&mut rest)) else {
        // Two numbers of a few bytes each: more than that is not the protocol.
        if buffer.len() > 12 {
            return Err(malformed("unreadable_frame"));
        }
        return Ok(None);
    };
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    if size > FRAME_MAX {
        return Err(malformed("oversized_frame"));
    }
    let id = u16::try_from(number).map_err(|_| malformed("unreadable_frame"))?;
    let Some(payload) = take(&mut rest, size) else {
        return Ok(None);
    };
    let payload = payload.to_vec();
    let used = buffer.len() - rest.len();
    buffer.drain(..used);
    Ok(Some(Message { id, payload }))
}

/// The way to a node. The unit tests have a network in memory in its place.
#[cfg(not(test))]
mod network {
    pub type Stream = tokio::net::TcpStream;

    pub async fn connect(address: std::net::SocketAddr) -> std::io::Result<Stream> {
        let stream = Stream::connect(address).await?;
        // A command is a few bytes that must not wait for more.
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }
}

/// An open connection to a node: messages in, messages out.
pub(super) struct Link {
    stream: network::Stream,
    buffer: Vec<u8>,
    noise: Option<snow::TransportState>,
}

impl Link {
    /// Connect, and with a key go through the handshake.
    pub async fn open(host: &str, port: u16, key: Option<&[u8; 32]>) -> WireResult<Self> {
        let addresses = tokio::net::lookup_host((host, port))
            .await
            .map_err(|error| Box::new(Failure::from_io(FailureCode::Dns, OPERATION, &error)))?;
        let mut last = fail(FailureCode::Dns);
        for address in addresses {
            match network::connect(address).await {
                Ok(stream) => {
                    let mut link = Self::over(stream);
                    if let Some(key) = key {
                        link.encrypt(key).await?;
                    }
                    return Ok(link);
                }
                Err(error) => last = io(&error),
            }
        }
        Err(last)
    }

    pub fn over(stream: network::Stream) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            noise: None,
        }
    }

    async fn encrypt(&mut self, key: &[u8; 32]) -> WireResult<()> {
        let mut handshake = NOISE
            .parse()
            .map(snow::Builder::new)
            .and_then(|builder| builder.psk(0, key))
            .and_then(|builder| builder.prologue(PROLOGUE))
            .and_then(|builder| builder.build_initiator())
            .map_err(|_| malformed("noise_setup"))?;
        // An empty hello, and the handshake with its "no error" byte.
        let mut first = [0u8; 1 + 32 + TAG];
        let length = handshake
            .write_message(&[], &mut first[1..])
            .map_err(|_| malformed("noise_setup"))?;
        let mut opening = noise_frame(&[]);
        opening.extend(noise_frame(&first[..1 + length]));
        self.write(&opening).await?;

        let hello = self.noise_body().await?;
        if hello.first() != Some(&1) {
            return Err(malformed("unknown_encryption"));
        }
        let answer = self.noise_body().await?;
        match answer.split_first() {
            Some((0, message)) => {
                let mut nothing = vec![0u8; message.len()];
                // The node proves that it has the same key here.
                handshake
                    .read_message(message, &mut nothing)
                    .map_err(|_| fail(FailureCode::EsphomeKey))?;
            }
            // The node could not read our half: another key. It says why in a
            // few words, which are not repeated: they are the node's text.
            Some((_, reason)) if reason.starts_with(b"Handshake MAC failure") => {
                return Err(fail(FailureCode::EsphomeKey))
            }
            _ => return Err(malformed("handshake_refused")),
        }
        self.noise = Some(
            handshake
                .into_transport_mode()
                .map_err(|_| malformed("noise_setup"))?,
        );
        Ok(())
    }

    /// The next encrypted frame's body, while the handshake is going on.
    async fn noise_body(&mut self) -> WireResult<Vec<u8>> {
        loop {
            match self.buffer.first() {
                Some(0x01) => {
                    if let Some(body) = take_noise_frame(&mut self.buffer) {
                        return Ok(body);
                    }
                }
                Some(0x00) => return Err(fail(FailureCode::EsphomePlaintext)),
                Some(_) => return Err(malformed("not_esphome")),
                None => {}
            }
            self.fill().await?;
        }
    }

    async fn fill(&mut self) -> WireResult<()> {
        match self.stream.read_buf(&mut self.buffer).await {
            Ok(0) => Err(fail(FailureCode::StreamClosed)),
            Ok(_) => Ok(()),
            Err(error) => Err(io(&error)),
        }
    }

    /// The next message. What has arrived so far stays in the buffer, so a
    /// caller may stop waiting at any time and ask again.
    pub async fn receive(&mut self) -> WireResult<Message> {
        loop {
            if let Some(message) = self.take_message()? {
                return Ok(message);
            }
            self.fill().await?;
        }
    }

    fn take_message(&mut self) -> WireResult<Option<Message>> {
        let Some(&indicator) = self.buffer.first() else {
            return Ok(None);
        };
        let Some(noise) = &mut self.noise else {
            return match indicator {
                0x00 => take_plain_message(&mut self.buffer),
                0x01 => Err(fail(FailureCode::EsphomeKeyMissing)),
                _ => Err(malformed("not_esphome")),
            };
        };
        if indicator != 0x01 {
            return Err(malformed("unreadable_frame"));
        }
        let Some(body) = take_noise_frame(&mut self.buffer) else {
            return Ok(None);
        };
        let mut plain = vec![0u8; body.len()];
        let length = noise
            .read_message(&body, &mut plain)
            .map_err(|_| malformed("undecryptable_frame"))?;
        plain.truncate(length);
        if plain.len() < 4 {
            return Err(malformed("unreadable_frame"));
        }
        let payload = plain.split_off(4);
        let size = usize::from(u16::from_be_bytes([plain[2], plain[3]]));
        if size > payload.len() {
            return Err(malformed("unreadable_frame"));
        }
        Ok(Some(Message {
            id: u16::from_be_bytes([plain[0], plain[1]]),
            payload: payload[..size].to_vec(),
        }))
    }

    /// Send messages together, in order.
    pub async fn send(&mut self, messages: &[(u16, Payload)]) -> WireResult<()> {
        let mut bytes = Vec::new();
        for (id, payload) in messages {
            let payload = &payload.0;
            match &mut self.noise {
                None => {
                    let mut head = Payload(vec![0x00]);
                    head.varint(payload.len() as u64);
                    head.varint(u64::from(*id));
                    bytes.extend(head.0);
                    bytes.extend_from_slice(payload);
                }
                Some(noise) => {
                    let mut plain = id.to_be_bytes().to_vec();
                    plain.extend_from_slice(&(payload.len() as u16).to_be_bytes());
                    plain.extend_from_slice(payload);
                    let mut body = vec![0u8; plain.len() + TAG];
                    let length = noise
                        .write_message(&plain, &mut body)
                        .map_err(|_| malformed("oversized_frame"))?;
                    bytes.extend(noise_frame(&body[..length]));
                }
            }
        }
        self.write(&bytes).await
    }

    async fn write(&mut self, bytes: &[u8]) -> WireResult<()> {
        match tokio::time::timeout(WRITE_WAIT, self.stream.write_all(bytes)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(io(&error)),
            Err(_) => Err(fail(FailureCode::Timeout)),
        }
    }
}

/// The node's half of the protocol, for a node that exists only in the tests.
#[cfg(test)]
impl Link {
    pub async fn accept(stream: network::Stream, key: Option<&[u8; 32]>) -> WireResult<Self> {
        let mut link = Self::over(stream);
        let Some(key) = key else {
            link.fill().await?;
            // What a node without encryption answers to a client with a key.
            if link.buffer.first() == Some(&0x01) {
                link.write(b"\x00Bad indicator byte").await?;
                return Err(fail(FailureCode::EsphomePlaintext));
            }
            return Ok(link);
        };
        match link.noise_body().await {
            Ok(hello) => assert!(hello.is_empty(), "the client's hello"),
            // What a node with encryption answers to a client without a key.
            Err(failure) => {
                link.write(&noise_frame(b"\x01Bad indicator byte")).await?;
                return Err(failure);
            }
        }
        link.write(&noise_frame(b"\x01node\x00063569abf679\x00"))
            .await?;
        let mut handshake = snow::Builder::new(NOISE.parse().unwrap())
            .psk(0, key)
            .unwrap()
            .prologue(PROLOGUE)
            .unwrap()
            .build_responder()
            .unwrap();
        let opening = link.noise_body().await?;
        assert_eq!(opening[0], 0);
        let mut plain = [0u8; 128];
        if handshake.read_message(&opening[1..], &mut plain).is_err() {
            link.write(&noise_frame(b"\x01Handshake MAC failure"))
                .await?;
            return Err(fail(FailureCode::EsphomeKey));
        }
        let mut answer = [0u8; 129];
        let length = handshake.write_message(&[], &mut answer[1..]).unwrap();
        link.write(&noise_frame(&answer[..1 + length])).await?;
        link.noise = Some(handshake.into_transport_mode().unwrap());
        Ok(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_payload_reads_back_and_an_unknown_field_is_skipped() {
        let mut written = Payload::default()
            .text(1, "sprinkler")
            .fixed32(2, 0xdead_beef)
            .flag(3, true)
            .uint(4, 300)
            .float(5, 0.5)
            .0;
        // A 64-bit field, which nothing here reads.
        written.extend([0x31, 1, 2, 3, 4, 5, 6, 7, 8]);
        let read = Fields::read(&written).unwrap();
        assert_eq!(read.text(1), "sprinkler");
        assert_eq!(read.fixed32(2), 0xdead_beef);
        assert!(read.flag(3));
        assert_eq!(read.uint(4), 300);
        assert_eq!(read.float(5), 0.5);
        // Absent is the default, as protobuf says.
        assert_eq!(read.uint(9), 0);
        assert!(!read.flag(9));
        assert_eq!(read.text(9), "");
    }

    #[test]
    fn a_broken_payload_is_an_error_and_never_a_panic() {
        for broken in [
            &[0x0a, 5, b'a'][..],
            &[0x15, 1, 2],
            &[0x08],
            &[0x0b],
            &[0xff; 12],
        ] {
            assert!(Fields::read(broken).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn a_plain_message_waits_until_it_is_whole() {
        let mut whole = vec![0x00, 0x85, 0x01, 0x1a];
        whole.extend([7u8; 0x85]);
        for cut in 1..whole.len() {
            let mut part = whole[..cut].to_vec();
            assert!(take_plain_message(&mut part).unwrap().is_none(), "{cut}");
            assert_eq!(part.len(), cut, "nothing is taken off early");
        }
        let mut two = whole.clone();
        two.extend(&whole);
        for _ in 0..2 {
            let message = take_plain_message(&mut two).unwrap().unwrap();
            assert_eq!((message.id, message.payload.len()), (26, 0x85));
        }
        assert!(two.is_empty());
    }

    #[test]
    fn a_size_no_node_sends_is_refused() {
        let mut frame = vec![0x00, 0xff, 0xff, 0xff, 0x7f, 0x01];
        assert!(take_plain_message(&mut frame).is_err());
        let mut endless = vec![0x00];
        endless.extend([0xff; 12]);
        assert!(take_plain_message(&mut endless).is_err());
    }
}

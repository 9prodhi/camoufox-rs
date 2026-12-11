//! Unix domain socket (`AF_UNIX` `SOCK_STREAM`) transport for the Juggler wire
//! protocol.
//!
//! Communicates with the Chromium `--control-socket=<path>` browser process
//! over a local filesystem Unix domain socket using the same NUL-delimited
//! (`\0`) UTF-8 JSON framing ([`NulJsonCodec`]) as [`crate::transport::pipe`].
//!
//! Unlike the fd 3/4 pipe transport (which uses two unidirectional descriptors),
//! a `UnixStream` is full-duplex; [`UnixSocketTransport::split`] duplicates the
//! socket via [`UnixStream::try_clone`] so the writer thread and reader thread
//! operate concurrently without lock contention.

use std::collections::VecDeque;
use std::io::{BufReader, BufWriter, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::codec::nul_json::NulJsonCodec;
use crate::protocol::types::RawMessage;
use crate::transport::errors::TransportError;
use crate::transport::{Transport, TransportReader, TransportWriter};

/// Default read buffer size (64 KiB), matching the pipe transport.
const READ_BUF_SIZE: usize = 65_536;

/// Full-duplex Unix domain socket transport for the Juggler protocol.
pub struct UnixSocketTransport {
    writer: BufWriter<UnixStream>,
    reader: BufReader<UnixStream>,
    codec: NulJsonCodec,
    closed: bool,
    pending_messages: VecDeque<RawMessage>,
}

impl UnixSocketTransport {
    /// Connect to a listening browser control socket at `path`.
    pub fn connect(path: impl AsRef<Path>) -> Result<Self, TransportError> {
        let stream = UnixStream::connect(path.as_ref()).map_err(TransportError::Io)?;
        Self::from_stream(stream)
    }

    /// Connect to a listening browser control socket at `path`, retrying brief
    /// startup races (`ENOENT` / `ECONNREFUSED`) up to `timeout`.
    pub fn connect_with_retry(
        path: impl AsRef<Path>,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        let path = path.as_ref();
        let deadline = Instant::now() + timeout;
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => return Self::from_stream(stream),
                Err(e)
                    if Instant::now() < deadline
                        && matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                        ) =>
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(TransportError::Io(e)),
            }
        }
    }

    /// Wrap an already-connected [`UnixStream`].
    pub fn from_stream(stream: UnixStream) -> Result<Self, TransportError> {
        let reader_stream = stream.try_clone().map_err(TransportError::Io)?;
        Ok(Self {
            writer: BufWriter::new(stream),
            reader: BufReader::new(reader_stream),
            codec: NulJsonCodec::new(),
            closed: false,
            pending_messages: VecDeque::new(),
        })
    }

    /// Whether the transport has been marked closed.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Split into independent write and read halves for concurrent I/O.
    pub fn split(self) -> (UnixSocketWriter, UnixSocketReader) {
        (
            UnixSocketWriter {
                writer: self.writer,
                codec: NulJsonCodec::new(),
                closed: self.closed,
            },
            UnixSocketReader {
                reader: self.reader,
                codec: self.codec,
                closed: self.closed,
                pending_messages: self.pending_messages,
            },
        )
    }
}

/// Write half of [`UnixSocketTransport`].
pub struct UnixSocketWriter {
    writer: BufWriter<UnixStream>,
    codec: NulJsonCodec,
    closed: bool,
}

impl TransportWriter for UnixSocketWriter {
    fn send(&mut self, message: &serde_json::Value) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        let chunks = self.codec.encode_chunks(message);
        for chunk in &chunks {
            self.writer.write_all(chunk).map_err(|e| {
                self.closed = true;
                TransportError::Io(e)
            })?;
        }
        self.writer.flush().map_err(|e| {
            self.closed = true;
            TransportError::Io(e)
        })?;
        Ok(())
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let _ = self.writer.flush();
        // Shut down the write half so the peer observes EOF immediately even
        // while the reader half still holds its cloned descriptor.
        let _ = self.writer.get_ref().shutdown(Shutdown::Write);
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}

/// Read half of [`UnixSocketTransport`].
pub struct UnixSocketReader {
    reader: BufReader<UnixStream>,
    codec: NulJsonCodec,
    closed: bool,
    pending_messages: VecDeque<RawMessage>,
}

impl UnixSocketReader {
    /// Drain the next pending message, if any were buffered from a prior read.
    pub fn drain_pending(&mut self) -> Option<RawMessage> {
        self.pending_messages.pop_front()
    }

    /// Mark the reader as closed.
    pub fn close(&mut self) {
        self.closed = true;
        let _ = self.reader.get_ref().shutdown(Shutdown::Read);
    }
}

impl TransportReader for UnixSocketReader {
    fn receive(&mut self) -> Result<RawMessage, TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if let Some(msg) = self.pending_messages.pop_front() {
            return Ok(msg);
        }
        let mut buf = [0u8; READ_BUF_SIZE];
        loop {
            let n = match self.reader.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.closed = true;
                    return Err(TransportError::Io(e));
                }
            };
            if n == 0 {
                self.closed = true;
                return Err(TransportError::Closed);
            }
            let results = self.codec.feed(&buf[..n]);
            for result in results {
                match result {
                    Ok(value) => match serde_json::from_value::<RawMessage>(value) {
                        Ok(msg) => self.pending_messages.push_back(msg),
                        Err(e) => {
                            log::warn!(
                                "UnixSocketReader: schema-mismatched JSON frame, skipping: {e}"
                            );
                        }
                    },
                    Err(e) => {
                        log::warn!("UnixSocketReader: invalid JSON frame, skipping: {e}");
                    }
                }
            }
            if let Some(msg) = self.pending_messages.pop_front() {
                return Ok(msg);
            }
        }
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}

impl Transport for UnixSocketTransport {
    fn into_split(self: Box<Self>) -> (Box<dyn TransportWriter>, Box<dyn TransportReader>) {
        let (writer, reader) = (*self).split();
        (Box::new(writer), Box::new(reader))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::net::UnixListener;

    #[test]
    fn roundtrip_over_unix_listener() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind");

        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("accept");
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = peer.read(&mut tmp).expect("read");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                while let Some(pos) = buf.iter().position(|&b| b == 0) {
                    let frame = buf.drain(..=pos).collect::<Vec<u8>>();
                    let req: serde_json::Value =
                        serde_json::from_slice(&frame[..frame.len() - 1]).expect("json");
                    let resp = json!({
                        "id": req["id"],
                        "result": { "echo": req["method"] }
                    });
                    let mut out = serde_json::to_vec(&resp).unwrap();
                    out.push(0);
                    peer.write_all(&out).expect("write");
                }
            }
        });

        let transport = UnixSocketTransport::connect(&sock_path).expect("connect");
        let (mut writer, mut reader) = Box::new(transport).into_split();

        writer
            .send(&json!({"id": 1, "method": "Browser.enable", "params": {}}))
            .expect("send 1");
        let msg1 = reader.receive().expect("recv 1");
        assert_eq!(msg1.id, Some(1));
        assert_eq!(msg1.result.unwrap()["echo"], "Browser.enable");

        // Large payload (> 64 KiB chunk boundary).
        let big = "x".repeat(200_000);
        writer
            .send(&json!({"id": 2, "method": "Runtime.evaluate", "params": {"expression": big}}))
            .expect("send 2");
        let msg2 = reader.receive().expect("recv 2");
        assert_eq!(msg2.id, Some(2));
        assert_eq!(msg2.result.unwrap()["echo"], "Runtime.evaluate");

        writer.close().expect("close");
        assert!(writer.is_closed());
        assert!(matches!(reader.receive(), Err(TransportError::Closed)));
        server.join().expect("server join");
    }

    #[test]
    fn coalesced_multi_message_read() {
        let (mut peer, client) = UnixStream::pair().expect("pair");
        let transport = UnixSocketTransport::from_stream(client).expect("from_stream");
        let (_writer, mut reader) = transport.split();

        let payload = b"{\"method\":\"Page.ready\",\"params\":{},\"sessionId\":\"s1\"}\0{\"id\":7,\"result\":{}}\0";
        peer.write_all(payload).expect("write");
        drop(peer);

        let m1 = reader.receive().expect("m1");
        assert_eq!(m1.method.as_deref(), Some("Page.ready"));
        assert_eq!(m1.session_id.as_deref(), Some("s1"));

        let m2 = reader.receive().expect("m2");
        assert_eq!(m2.id, Some(7));

        assert!(matches!(reader.receive(), Err(TransportError::Closed)));
    }
}

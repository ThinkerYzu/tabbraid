use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub struct FetchChannel {
    stream: BufReader<UnixStream>,
}

impl FetchChannel {
    pub fn connect(grant: &str) -> io::Result<Self> {
        let reply: serde_json::Value = serde_json::from_str(grant)?;
        let scope = &reply["ok"];
        let (Some(path), Some(token)) = (scope["socket"].as_str(), scope["token"].as_str()) else {
            return Err(io::Error::other(
                reply["err"]
                    .as_str()
                    .unwrap_or("missing fetch grant")
                    .to_owned(),
            ));
        };
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        writeln!(stream, "{token}")?;
        Ok(Self {
            stream: BufReader::new(stream),
        })
    }

    pub fn request(&mut self, req: &str) -> io::Result<(String, String)> {
        writeln!(self.stream.get_mut(), "{req}")?;
        let mut report = String::new();
        let mut reply = String::new();
        if self.stream.read_line(&mut report)? == 0 || self.stream.read_line(&mut reply)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "API process closed the fetch channel",
            ));
        }
        Ok((report, reply))
    }
}

/// A navigation's document that the API process holds for this runtime (MRT_DIRECT_DOCUMENT,
/// task b8ab4): its response bytes, taken once over a connection made with `grant` (the
/// launcher's `directFetchGrant` reply, with the socket path). An error means the runtime cannot
/// show the document: the launcher keeps the old one.
pub fn take_held_document(grant: &str, id: &str) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut channel = FetchChannel::connect(grant)?;
    let request = serde_json::json!({"op": "document", "call": "take", "id": id}).to_string();
    let (_, reply) = channel.request(&request)?;
    let reply: serde_json::Value = serde_json::from_str(&reply)?;
    let Some(length) = reply["ok"]["length"].as_u64() else {
        return Err(io::Error::other(
            reply["err"]
                .as_str()
                .unwrap_or("bad held document reply")
                .to_owned(),
        ));
    };
    let mut bytes = vec![0; usize::try_from(length).map_err(io::Error::other)?];
    channel.stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

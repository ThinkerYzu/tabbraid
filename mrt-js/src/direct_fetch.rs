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

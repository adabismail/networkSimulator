// A cut-down FTP: one connection, plain text commands, file data inline.
//   GET <name>            -> "150 <name> <size>\n" + bytes, or "550 ..."
//   PUT <name> <size>\n + bytes -> "226 stored <name>\n"

use std::collections::HashMap;

use super::{Action, App, FileStore, LineBuf, Notice};
use crate::datalink::crc::crc32;

pub const FTP_PORT: u16 = 21;

#[derive(Default)]
struct Session {
    buf: LineBuf,
    upload: Option<(String, usize)>,
}

pub struct FtpServer {
    files: FileStore,
    sessions: HashMap<usize, Session>,
}

impl FtpServer {
    pub fn new(files: FileStore) -> FtpServer {
        FtpServer { files, sessions: HashMap::new() }
    }
}

impl App for FtpServer {
    fn notify(&mut self, me: &str, conn: usize, notice: Notice, out: &mut Vec<(usize, Action)>) {
        let data = match notice {
            Notice::Connected => {
                log!(App, me, "ftp: client connected");
                self.sessions.insert(conn, Session::default());
                return;
            }
            Notice::Closed | Notice::Failed => {
                if self.sessions.remove(&conn).is_some() {
                    log!(App, me, "ftp: client gone");
                }
                return;
            }
            Notice::Data(d) => d,
        };
        let Some(s) = self.sessions.get_mut(&conn) else { return };
        s.buf.push(&data);
        loop {
            if let Some((name, size)) = s.upload.clone() {
                let Some(body) = s.buf.take(size) else { break };
                log!(App, me, "ftp: stored {name}, {size} bytes, crc32 {:08x}", crc32(&body));
                self.files.borrow_mut().insert(name.clone(), body);
                s.upload = None;
                out.push((conn, Action::Send(format!("226 stored {name}\n").into_bytes())));
                continue;
            }
            let Some(line) = s.buf.line() else { break };
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["GET", name] => {
                    let files = self.files.borrow();
                    match files.get(*name) {
                        Some(body) => {
                            log!(App, me, "ftp: GET {name}, sending {} bytes (crc32 {:08x})", body.len(), crc32(body));
                            let mut msg = format!("150 {name} {}\n", body.len()).into_bytes();
                            msg.extend_from_slice(body);
                            out.push((conn, Action::Send(msg)));
                        }
                        None => {
                            log!(App, me, "ftp: GET {name}, no such file");
                            out.push((conn, Action::Send(b"550 no such file\n".to_vec())));
                        }
                    }
                }
                ["PUT", name, size] => match size.parse::<usize>() {
                    Ok(n) => {
                        log!(App, me, "ftp: PUT {name}, expecting {n} bytes");
                        s.upload = Some((name.to_string(), n));
                    }
                    Err(_) => out.push((conn, Action::Send(b"501 bad size\n".to_vec()))),
                },
                _ => {
                    log!(App, me, "ftp: don't understand \"{line}\"");
                    out.push((conn, Action::Send(b"500 unknown command\n".to_vec())));
                }
            }
        }
    }
}

enum Job {
    Get { name: String, files: FileStore },
    Put { name: String, body: Vec<u8> },
}

pub struct FtpClient {
    job: Job,
    buf: LineBuf,
    expect: Option<(String, usize)>,
}

impl FtpClient {
    pub fn get(name: &str, files: FileStore) -> FtpClient {
        FtpClient { job: Job::Get { name: name.to_string(), files }, buf: LineBuf::default(), expect: None }
    }

    pub fn put(name: &str, body: Vec<u8>) -> FtpClient {
        FtpClient { job: Job::Put { name: name.to_string(), body }, buf: LineBuf::default(), expect: None }
    }
}

impl App for FtpClient {
    fn notify(&mut self, me: &str, conn: usize, notice: Notice, out: &mut Vec<(usize, Action)>) {
        let data = match notice {
            Notice::Connected => {
                match &self.job {
                    Job::Get { name, .. } => {
                        log!(App, me, "ftp: asking for {name}");
                        out.push((conn, Action::Send(format!("GET {name}\n").into_bytes())));
                    }
                    Job::Put { name, body } => {
                        log!(App, me, "ftp: uploading {name}, {} bytes (crc32 {:08x})", body.len(), crc32(body));
                        let mut msg = format!("PUT {name} {}\n", body.len()).into_bytes();
                        msg.extend_from_slice(body);
                        out.push((conn, Action::Send(msg)));
                    }
                }
                return;
            }
            Notice::Closed => {
                log!(App, me, "ftp: connection closed");
                return;
            }
            Notice::Failed => {
                log!(App, me, "ftp: transfer failed");
                return;
            }
            Notice::Data(d) => d,
        };
        self.buf.push(&data);
        loop {
            if let Some((name, size)) = &self.expect {
                let Some(body) = self.buf.take(*size) else { break };
                log!(App, me, "ftp: {name} arrived complete, {} bytes, crc32 {:08x}", body.len(), crc32(&body));
                if let Ok(text) = std::str::from_utf8(&body) {
                    let head: String = text.chars().take(50).collect();
                    log!(App, me, "ftp: it starts with \"{}\"", head.replace('\n', " | "));
                }
                if let Job::Get { files, .. } = &self.job {
                    files.borrow_mut().insert(name.clone(), body);
                }
                self.expect = None;
                out.push((conn, Action::Close));
                break;
            }
            let Some(line) = self.buf.line() else { break };
            log!(App, me, "ftp: server replied \"{line}\"");
            if let Some(rest) = line.strip_prefix("150 ") {
                let mut it = rest.split_whitespace();
                if let (Some(name), Some(size)) = (it.next(), it.next().and_then(|s| s.parse().ok())) {
                    self.expect = Some((name.to_string(), size));
                    continue;
                }
            }
            out.push((conn, Action::Close));
            break;
        }
    }
}

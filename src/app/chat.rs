use std::collections::{HashMap, VecDeque};

use super::{Action, App, LineBuf, Notice};

pub const CHAT_PORT: u16 = 194;

pub struct ChatServer {
    replies: Vec<String>,
    clients: HashMap<usize, (LineBuf, usize)>,
}

impl ChatServer {
    pub fn new(replies: Vec<String>) -> ChatServer {
        ChatServer { replies, clients: HashMap::new() }
    }
}

impl App for ChatServer {
    fn notify(&mut self, me: &str, conn: usize, notice: Notice, out: &mut Vec<(usize, Action)>) {
        match notice {
            Notice::Connected => {
                log!(App, me, "chat: a client joined");
                self.clients.insert(conn, (LineBuf::default(), 0));
                out.push((conn, Action::Send(format!("welcome to the chat on {me}\n").into_bytes())));
            }
            Notice::Data(d) => {
                let Some((buf, said)) = self.clients.get_mut(&conn) else { return };
                buf.push(&d);
                while let Some(line) = buf.line() {
                    log!(App, me, "chat <<< \"{line}\"");
                    let reply = self.replies.get(*said).cloned().unwrap_or_else(|| format!("noted: {line}"));
                    *said += 1;
                    log!(App, me, "chat >>> \"{reply}\"");
                    out.push((conn, Action::Send(format!("{reply}\n").into_bytes())));
                }
            }
            Notice::Closed => {
                log!(App, me, "chat: client left");
                self.clients.remove(&conn);
            }
            Notice::Failed => {
                self.clients.remove(&conn);
            }
        }
    }
}

pub struct ChatClient {
    lines: VecDeque<String>,
    buf: LineBuf,
}

impl ChatClient {
    pub fn new(lines: Vec<String>) -> ChatClient {
        ChatClient { lines: lines.into(), buf: LineBuf::default() }
    }
}

impl App for ChatClient {
    fn notify(&mut self, me: &str, conn: usize, notice: Notice, out: &mut Vec<(usize, Action)>) {
        match notice {
            Notice::Connected => log!(App, me, "chat: connected, waiting for the greeting"),
            Notice::Data(d) => {
                self.buf.push(&d);
                while let Some(line) = self.buf.line() {
                    log!(App, me, "chat <<< \"{line}\"");
                    match self.lines.pop_front() {
                        Some(next) => {
                            log!(App, me, "chat >>> \"{next}\"");
                            out.push((conn, Action::Send(format!("{next}\n").into_bytes())));
                        }
                        None => {
                            log!(App, me, "chat: nothing left to say, hanging up");
                            out.push((conn, Action::Close));
                        }
                    }
                }
            }
            Notice::Closed => log!(App, me, "chat: session over"),
            Notice::Failed => log!(App, me, "chat: could not reach the server"),
        }
    }
}

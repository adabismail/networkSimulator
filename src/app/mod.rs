pub mod chat;
pub mod ftp;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

pub type FileStore = Rc<RefCell<BTreeMap<String, Vec<u8>>>>;

#[derive(Debug)]
pub enum Notice {
    Connected,
    Data(Vec<u8>),
    Closed,
    Failed,
}

pub enum Action {
    Send(Vec<u8>),
    Close,
}

pub trait App {
    fn notify(&mut self, me: &str, conn: usize, notice: Notice, out: &mut Vec<(usize, Action)>);
}

// TCP hands over a byte stream; both services frame their messages with
// newlines, plus a length for file contents.
#[derive(Default)]
pub struct LineBuf(Vec<u8>);

impl LineBuf {
    pub fn push(&mut self, data: &[u8]) {
        self.0.extend_from_slice(data);
    }

    pub fn line(&mut self) -> Option<String> {
        let i = self.0.iter().position(|&b| b == b'\n')?;
        let raw: Vec<u8> = self.0.drain(..=i).collect();
        Some(String::from_utf8_lossy(&raw[..i]).trim_end_matches('\r').to_string())
    }

    pub fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        (self.0.len() >= n).then(|| self.0.drain(..n).collect())
    }
}

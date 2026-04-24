use std::net::{Ipv4Addr, SocketAddrV4};

use super::Node;
use crate::app::chat::{ChatClient, ChatServer, CHAT_PORT};
use crate::app::ftp::{FtpClient, FtpServer, FTP_PORT};
use crate::app::{Action, App};
use crate::net::ipv4::Ipv4Packet;
use crate::sim::ctx::Ctx;
use crate::transport::ports;
use crate::transport::tcp::{ConnOpts, Io};

impl Node {
    pub fn serve(&mut self, service: &str, replies: Vec<String>) -> Result<(), String> {
        let (port, app): (u16, Box<dyn App>) = match service {
            "chat" => (CHAT_PORT, Box::new(ChatServer::new(replies))),
            "ftp" => (FTP_PORT, Box::new(FtpServer::new(self.files.clone()))),
            other => return Err(format!("unknown service '{other}' (try chat or ftp)")),
        };
        self.apps.push(app);
        self.tcp.listen(port, self.apps.len() - 1).map_err(|e| format!("{}: {e}", self.name))?;
        log!(App, self.name, "{service} server listening on tcp/{port} ({})", ports::range(port));
        Ok(())
    }

    pub fn open_chat(
        &mut self,
        dst: Ipv4Addr,
        lines: Vec<String>,
        opts: ConnOpts,
        ctx: &mut Ctx,
    ) -> Result<(), String> {
        self.open(Box::new(ChatClient::new(lines)), SocketAddrV4::new(dst, CHAT_PORT), opts, ctx)
    }

    pub fn open_ftp(
        &mut self,
        dst: Ipv4Addr,
        put: bool,
        file: &str,
        opts: ConnOpts,
        ctx: &mut Ctx,
    ) -> Result<(), String> {
        let client = if put {
            let body = self.files.borrow().get(file).cloned();
            let body = body.ok_or_else(|| format!("{} has no file called {file}", self.name))?;
            FtpClient::put(file, body)
        } else {
            FtpClient::get(file, self.files.clone())
        };
        self.open(Box::new(client), SocketAddrV4::new(dst, FTP_PORT), opts, ctx)
    }

    fn open(&mut self, app: Box<dyn App>, remote: SocketAddrV4, opts: ConnOpts, ctx: &mut Ctx) -> Result<(), String> {
        let route =
            self.routes.lookup(*remote.ip()).ok_or_else(|| format!("{} has no route to {}", self.name, remote.ip()))?;
        let local = self.ifaces[route.iface].ip.map(|c| c.addr).ok_or("outgoing interface has no address")?;
        self.apps.push(app);
        let app = self.apps.len() - 1;
        let mut io = Io::default();
        self.tcp.connect(&self.name, local, remote, app, opts, ctx, &mut io);
        self.flush(io, ctx);
        Ok(())
    }

    pub(super) fn tcp_input(&mut self, pkt: &Ipv4Packet, ctx: &mut Ctx) {
        let mut io = Io::default();
        self.tcp.input(&self.name, pkt, ctx, &mut io);
        self.flush(io, ctx);
    }

    pub(super) fn tcp_timer(&mut self, conn: usize, key: u32, gen: u64, ctx: &mut Ctx) {
        let mut io = Io::default();
        self.tcp.timer(&self.name, conn, key, gen, ctx, &mut io);
        self.flush(io, ctx);
    }

    // Hand segments to IP and notices to the applications until both run dry;
    // an application reacting to data can produce more segments.
    fn flush(&mut self, mut io: Io, ctx: &mut Ctx) {
        loop {
            for (pkt, damaged) in std::mem::take(&mut io.packets) {
                self.send_ip(pkt, damaged, ctx);
            }
            let Some((app, conn, notice)) = io.notes.pop_front() else { break };
            let mut actions = Vec::new();
            self.apps[app].notify(&self.name, conn, notice, &mut actions);
            for (c, action) in actions {
                match action {
                    Action::Send(data) => self.tcp.send(&self.name, c, &data, ctx, &mut io),
                    Action::Close => self.tcp.close(&self.name, c, ctx, &mut io),
                }
            }
        }
    }
}

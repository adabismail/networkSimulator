use super::Node;
use crate::arq::Mode;
use crate::datalink::frame::{Frame, ETH_ARQ, ETH_RAW};
use crate::datalink::llc::Outgoing;
use crate::datalink::mac::MacAddr;
use crate::sim::ctx::Ctx;
use crate::sim::event::PortId;

impl Node {
    pub fn send_raw(&mut self, dst: MacAddr, text: &str, ctx: &mut Ctx) {
        let mut payload = (text.len() as u16).to_be_bytes().to_vec();
        payload.extend_from_slice(text.as_bytes());
        if dst.is_broadcast() {
            log!(Mac, self.name, "broadcasting \"{text}\"");
        } else {
            log!(Mac, self.name, "sending \"{text}\" to {dst}");
        }
        self.frame_out(0, dst, ETH_RAW, payload, false, ctx);
    }

    pub(super) fn raw_input(&mut self, port: PortId, frame: &Frame) {
        let p = &frame.payload;
        if p.len() < 2 {
            return;
        }
        let n = (u16::from_be_bytes([p[0], p[1]]) as usize).min(p.len() - 2);
        let text = String::from_utf8_lossy(&p[2..2 + n]);
        log!(Mac, self.name, "{}: data from {}: \"{text}\"", self.ifaces[port].name, frame.src);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_arq(
        &mut self,
        peer: MacAddr,
        mode: Mode,
        window: u32,
        frames: u32,
        size: usize,
        lose: Vec<u32>,
        ctx: &mut Ctx,
    ) {
        let out = self.llc.start(&self.name, peer, mode, window, frames, size, lose, ctx);
        self.llc_out(out, ctx);
    }

    pub(super) fn arq_input(&mut self, from: MacAddr, payload: &[u8], ctx: &mut Ctx) {
        let out = self.llc.input(&self.name, from, payload, ctx);
        self.llc_out(out, ctx);
    }

    pub(super) fn arq_timer(&mut self, session: usize, key: u32, gen: u64, ctx: &mut Ctx) {
        let out = self.llc.timer(&self.name, session, key, gen, ctx);
        self.llc_out(out, ctx);
    }

    fn llc_out(&mut self, out: Outgoing, ctx: &mut Ctx) {
        for (dst, pdu, damaged) in out {
            self.frame_out(0, dst, ETH_ARQ, pdu, damaged, ctx);
        }
    }
}

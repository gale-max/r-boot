use crate::{drivers::eth::Nic, hw::ms, range, say, Res};
use smoltcp::{
    iface::{Config, Interface, SocketSet},
    socket::{dhcpv4, tcp, udp},
    time::Instant,
    wire::*,
};
fn now() -> Instant {
    Instant::from_millis(ms())
}
fn store(p: usize, data: &[u8]) -> Res {
    range(p, data.len())?;
    unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, data.len()) };
    Ok(())
}
pub struct Network {
    pub(crate) ip: Ipv4Cidr,
    pub(crate) gateway: Option<Ipv4Address>,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            ip: Ipv4Cidr::new(Ipv4Address::from(crate::bsp::DEFAULT_IP), 24),
            gateway: Some(Ipv4Address::from(crate::bsp::GATEWAY)),
        }
    }
}
impl Network {
    pub fn get(
        &mut self,
        mut nic: Nic,
        op: &str,
        dst: usize,
        url: &str,
    ) -> core::result::Result<usize, &'static str> {
        range(dst, 1)?;

        let mut cfg = Config::new(EthernetAddress(nic.mac()).into());
        cfg.random_seed = ms() as u64;
        let mut iface = Interface::new(cfg, &mut nic, now());
        let mut slots = [Default::default()];
        let mut set = SocketSet::new(&mut slots[..]);
        let end = ms() + 120000;
        if op == "dhcp" {
            let h = set.add(dhcpv4::Socket::new());
            while ms() < end {
                iface.poll(now(), &mut nic, &mut set);
                if let Some(dhcpv4::Event::Configured(c)) = set.get_mut::<dhcpv4::Socket>(h).poll()
                {
                    self.ip = c.address;
                    self.gateway = c.router;
                    say!("lease {} router {:?}", c.address, c.router);
                    return Ok(0);
                }
            }
            return Err("DHCP timeout");
        }
        iface.update_ip_addrs(|v| v.push(self.ip.into()).unwrap());
        if let Some(router) = self.gateway {
            iface
                .routes_mut()
                .add_default_ipv4_route(router)
                .map_err(|_| "route")?;
        }
        let port = 49152 + (ms() % 16384) as u16;
        let mut total = 0;
        if op == "tftp" {
            let (ip, path) = url.split_once(':').unwrap_or(("10.0.2.2", url));
            if path.is_empty() || path.len() > 291 {
                return Err("network path length");
            }
            let ip = ip.parse::<Ipv4Address>().map_err(|_| "IPv4")?;
            let mut peer = IpEndpoint::new(ip.into(), 69);
            let mut meta = [udp::PacketMetadata::EMPTY; 4];
            let mut data = [0; 4096];
            let mut tm = [udp::PacketMetadata::EMPTY; 2];
            let mut td = [0; 1024];
            let h = set.add(udp::Socket::new(
                udp::PacketBuffer::new(&mut meta[..], &mut data[..]),
                udp::PacketBuffer::new(&mut tm[..], &mut td[..]),
            ));
            set.get_mut::<udp::Socket>(h)
                .bind(port)
                .map_err(|_| "bind")?;
            let mut pkt = [0u8; 300];
            pkt[1] = 1;
            pkt[2..2 + path.len()].copy_from_slice(path.as_bytes());
            pkt[3 + path.len()..8 + path.len()].copy_from_slice(b"octet");
            let mut n = 9 + path.len();
            let mut retry = 0;
            let mut block = 1u16;
            let mut done = false;
            loop {
                if ms() > end {
                    return Err("TFTP timeout");
                }
                iface.poll(now(), &mut nic, &mut set);
                let sock = set.get_mut::<udp::Socket>(h);
                if done && sock.send_queue() == 0 {
                    break;
                }
                if let Ok((p, m)) = sock.recv() {
                    if p.len() < 4
                        || m.endpoint.addr != peer.addr
                        || (total > 0 && m.endpoint != peer)
                    {
                        continue;
                    }
                    if p[1] == 5 {
                        return Err("TFTP server error");
                    }
                    if p[..2] != [0, 3] || p.len() > 516 {
                        continue;
                    }
                    let id = u16::from_be_bytes([p[2], p[3]]);
                    if id == block {
                        peer = m.endpoint;
                        store(dst + total, &p[4..])?;
                        total += p.len() - 4;
                        pkt[..4].copy_from_slice(&p[..4]);
                        pkt[1] = 4;
                        n = 4;
                        block = block.wrapping_add(1);
                        done = p.len() < 516;
                        retry = 0
                    } else if total > 0 && id == block.wrapping_sub(1) {
                        retry = 0
                    }
                }
                if ms() >= retry && sock.can_send() {
                    sock.send_slice(&pkt[..n], peer).map_err(|_| "send")?;
                    retry = ms() + 800
                }
            }
        } else {
            let (host, path) = url
                .strip_prefix("http://")
                .unwrap_or(url)
                .split_once('/')
                .ok_or("http://IPv4:port/path")?;
            let (ip, remote) = host.split_once(':').unwrap_or((host, "80"));
            if path.is_empty() || path.len() > 291 {
                return Err("network path length");
            }
            let ip = ip.parse::<Ipv4Address>().map_err(|_| "IPv4")?;
            let mut rx = crate::memory::HEAP.alloc(32768)?;
            let mut tx = crate::memory::HEAP.alloc(2048)?;
            let h = set.add(tcp::Socket::new(
                tcp::SocketBuffer::new(rx.slice()),
                tcp::SocketBuffer::new(tx.slice()),
            ));
            let sock = set.get_mut::<tcp::Socket>(h);
            sock.connect(
                iface.context(),
                (ip, remote.parse::<u16>().map_err(|_| "port")?),
                port,
            )
            .map_err(|_| "connect")?;
            let mut sent = false;
            let mut len = None;
            let mut hdr = [0; 4096];
            let mut used = 0;
            loop {
                if ms() > end {
                    return Err("HTTP timeout");
                }
                iface.poll(now(), &mut nic, &mut set);
                let sock = set.get_mut::<tcp::Socket>(h);
                if sock.can_send() && !sent {
                    for part in [
                        "GET /",
                        path,
                        " HTTP/1.0\r\nHost: ",
                        host,
                        "\r\nConnection: close\r\n\r\n",
                    ] {
                        sock.send_slice(part.as_bytes()).map_err(|_| "request")?;
                    }
                    sent = true
                }
                if sock.can_recv() {
                    let mut buf = [0; 1536];
                    let n = sock.recv_slice(&mut buf).map_err(|_| "receive")?;
                    let mut i = 0;
                    while len.is_none() && i < n {
                        if used == hdr.len() {
                            return Err("headers too long");
                        }
                        hdr[used] = buf[i];
                        used += 1;
                        i += 1;
                        if hdr[..used].ends_with(b"\r\n\r\n") {
                            let s = core::str::from_utf8(&hdr[..used]).map_err(|_| "header")?;
                            if s.split_whitespace().nth(1) != Some("200") {
                                return Err("HTTP status");
                            }
                            for line in s.lines() {
                                if let Some((key, val)) = line.split_once(':') {
                                    if key.eq_ignore_ascii_case("Transfer-Encoding") {
                                        return Err("encoding");
                                    }
                                    if key.eq_ignore_ascii_case("Content-Length") {
                                        if len.is_some() {
                                            return Err("duplicate Content-Length");
                                        }
                                        len = Some(
                                            val.trim()
                                                .parse::<usize>()
                                                .map_err(|_| "invalid Content-Length")?,
                                        )
                                    }
                                }
                            }
                            range(dst, len.ok_or("Content-Length required")?)?;
                        }
                    }
                    if len.is_some_and(|l| total + n - i > l) {
                        return Err("excess HTTP data");
                    }
                    store(dst + total, &buf[i..n])?;
                    total += n - i;
                    if len == Some(total) {
                        sock.close();
                        iface.poll(now(), &mut nic, &mut set);
                        break;
                    }
                } else if !sock.is_open() || sent && !sock.may_recv() {
                    return Err("HTTP closed");
                }
            }
        }
        say!("{} {} bytes at {:x}", op, total, dst);
        Ok(total)
    }
}

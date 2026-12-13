//! Foreground recovery service, single connection, bounded HTTP messages.
//! QEMU forwards a loopback-only TCP port to the guest's e1000.
use crate::{
    bsp,
    dm::Model,
    hw::*,
    net::Network,
    say, system,
    update::{State, LIMIT},
    Res,
};
use alloc::{format, string::String, vec::Vec};
use smoltcp::{
    iface::{Config, Interface, SocketSet},
    socket::tcp,
    time::Instant,
    wire::EthernetAddress,
};
const PAGE: &str = include_str!("recovery.html");
const MAX_HEAD: usize = 4096;
fn parse(head: &[u8]) -> Result<(&str, usize), &'static str> {
    let mut lines = core::str::from_utf8(head)
        .map_err(|_| "HTTP header")?
        .split("\r\n");
    let mut req = lines.next().ok_or("request")?.split_ascii_whitespace();
    let method = req.next().ok_or("method")?;
    let path = req.next().ok_or("path")?;
    let mut length = None;
    let mut permit = false;
    let mut host = None;
    let mut origin = None;
    for line in lines.take_while(|s| !s.is_empty()) {
        let (k, v) = line.split_once(':').ok_or("header")?;
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("duplicate length");
            }
            length = Some(v.parse::<usize>().map_err(|_| "length")?)
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            return Err("encoding");
        } else if k.eq_ignore_ascii_case("x-rboot") {
            permit = v == "recovery"
        } else if k.eq_ignore_ascii_case("host") {
            host = Some(v)
        } else if k.eq_ignore_ascii_case("origin") {
            origin = Some(v)
        }
    }
    let host = host.ok_or("host")?;
    if !matches!(host.split(':').next(), Some("127.0.0.1" | "localhost")) {
        return Err("use loopback");
    }
    if method == "GET" && matches!(path, "/" | "/status" | "/versions") {
        return Ok((path, 0));
    }
    if method != "POST"
        || !permit
        || origin.is_some_and(|s| s.strip_prefix("http://") != Some(host))
    {
        return Err("request denied");
    }
    let n = length.ok_or("length required")?;
    match path {
        "/os/upgrade" if (64..=system::LIMIT).contains(&n) => Ok((path, n)),
        "/firmware/rollback" | "/os/rollback" if (1..=10).contains(&n) => Ok((path, n)),
        "/os/boot" | "/os/cancel" if n == 0 => Ok((path, n)),
        "/upgrade" if (64..=LIMIT).contains(&n) => Ok((path, n)),
        "/confirm" | "/reset" | "/rollback" if n == 0 => Ok((path, 0)),
        _ => Err("unsupported request or invalid size"),
    }
}
fn dispatch(
    dm: &mut Model,
    state: &mut State,
    path: &str,
    body: &[u8],
) -> Result<String, &'static str> {
    match path {
        "/" => {
            return Ok(PAGE.replace(
                "@@STATE@@",
                &format!("{} {}", state.status(), system::status(dm)),
            ))
        }
        "/versions" => return Ok(system::versions(dm, state)),
        "/os/upgrade" => system::install(dm, body)?,
        "/firmware/rollback" => state.rollback_version(
            dm,
            core::str::from_utf8(body)
                .ok()
                .and_then(|v| v.parse().ok())
                .ok_or("target version")?,
        )?,
        "/os/rollback" => system::rollback(
            dm,
            core::str::from_utf8(body)
                .ok()
                .and_then(|v| v.parse().ok())
                .ok_or("target version")?,
        )?,
        "/os/cancel" => system::cancel(dm)?,
        "/os/boot" => {
            if state.pending < 2 {
                return Err("finish firmware trial first");
            }
            system::schedule(dm)?
        }
        "/status" => {}
        "/upgrade" => state.install(dm, body)?,
        "/confirm" => state.confirm(dm)?,
        "/rollback" => state.rollback(dm)?,
        "/reset" => {}
        _ => return Err("path"),
    }
    Ok(format!("{} {}", state.status(), system::status(dm)))
}
fn response(result: Result<String, &'static str>, html: bool) -> String {
    let (code, body) = match result {
        Ok(v) => ("200 OK", v),
        Err(e) => ("400 Bad Request", String::from(e)),
    };
    let mime = if html {
        "text/html"
    } else if body.starts_with('{') {
        "application/json"
    } else {
        "text/plain"
    };
    format!("HTTP/1.1 {code}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",body.len())
}
pub fn serve(dm: &mut Model, state: &mut State, network: &Network) -> Res {
    let mut nic = dm.nic(0)?;
    let mut cfg = Config::new(EthernetAddress(nic.mac()).into());
    cfg.random_seed = ms() as u64;
    let mut iface = Interface::new(cfg, &mut nic, Instant::from_millis(ms()));
    iface.update_ip_addrs(|v| v.push(network.ip.into()).unwrap());
    if let Some(g) = network.gateway {
        iface
            .routes_mut()
            .add_default_ipv4_route(g)
            .map_err(|_| "route")?;
    }
    // Keep listeners available while the previous response drains or a browser
    // holds a speculative connection. Only one request can change flash at once.
    let mut slots = core::array::from_fn::<_, 3, _>(|_| Default::default());
    let mut rx = crate::memory::HEAP.alloc(3 * 65536)?;
    let mut tx = crate::memory::HEAP.alloc(3 * 16384)?;
    let mut set = SocketSet::new(&mut slots[..]);
    let mut handles = Vec::new();
    for (input, output) in rx
        .slice()
        .chunks_mut(65536)
        .zip(tx.slice().chunks_mut(16384))
    {
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(input),
            tcp::SocketBuffer::new(output),
        );
        socket.set_timeout(Some(smoltcp::time::Duration::from_secs(180)));
        handles.push(set.add(socket));
    }
    let mut request = Vec::with_capacity(LIMIT + MAX_HEAD);
    say!("recovery HTTP {} port 8080, Ctrl-C to exit", network.ip);
    loop {
        let h = loop {
            for &id in &handles {
                let s = set.get_mut::<tcp::Socket>(id);
                if !s.is_open() || (s.state() == tcp::State::CloseWait && !s.can_recv()) {
                    s.abort();
                    s.listen(8080).map_err(|_| "listen")?;
                }
            }
            iface.poll(now(), &mut nic, &mut set);
            if rx_ready() && receive() == 3 {
                return Ok(());
            }
            if let Some(&id) = handles
                .iter()
                .find(|&&id| set.get::<tcp::Socket>(id).can_recv())
            {
                break id;
            }
        };
        request.clear();
        let mut header = None;
        let mut upload: Option<&mut [u8]> = None;
        let mut received = 0;
        let mut reply = None;
        let mut sent = 0;
        let mut reset = false;
        let mut until = ms() + 5000;
        loop {
            iface.poll(now(), &mut nic, &mut set);
            if rx_ready() && receive() == 3 {
                return Ok(());
            }
            let sock = set.get_mut::<tcp::Socket>(h);
            if !sock.is_open() || ms() > until {
                break;
            }
            if let Some(text) = &reply {
                let text: &String = text;
                if sock.can_send() && sent < text.len() {
                    sent += sock
                        .send_slice(&text.as_bytes()[sent..])
                        .map_err(|_| "send")?;
                }
                if sent == text.len() && sock.send_queue() == 0 {
                    sock.close();
                    iface.poll(now(), &mut nic, &mut set);
                    break;
                }
                continue;
            }
            if !sock.can_recv() {
                if !sock.may_recv() {
                    break;
                }
                continue;
            }
            let mut buf = [0; 4096];
            let n = sock.recv_slice(&mut buf).map_err(|_| "receive")?;
            until = ms() + 15000;
            if let Some(body) = upload.as_mut() {
                if received + n > body.len() {
                    reply = Some(response(Err("excess data"), false));
                    continue;
                }
                body[received..received + n].copy_from_slice(&buf[..n]);
                received += n;
                if received == body.len() {
                    reply = Some(response(dispatch(dm, state, "/os/upgrade", body), false));
                    until = ms() + 5000;
                }
                continue;
            }
            if request.len() + n > MAX_HEAD + LIMIT {
                reply = Some(response(Err("too large"), false));
                continue;
            }
            request.extend_from_slice(&buf[..n]);
            if header.is_none() {
                if let Some(off) = request.windows(4).position(|v| v == b"\r\n\r\n") {
                    if off + 4 > MAX_HEAD {
                        reply = Some(response(Err("header too long"), false));
                        continue;
                    }
                    match parse(&request[..off + 4]) {
                        Ok(("/os/upgrade", len)) => {
                            let Ok(p) =
                                crate::memory::lmb::find(len, 4096, bsp::LOAD, bsp::memory_end())
                            else {
                                reply = Some(response(Err("upload RAM"), false));
                                continue;
                            };
                            let body =
                                unsafe { core::slice::from_raw_parts_mut(p as *mut u8, len) };
                            received = request.len() - off - 4;
                            if received > len {
                                reply = Some(response(Err("excess data"), false));
                                continue;
                            }
                            body[..received].copy_from_slice(&request[off + 4..]);
                            if received == len {
                                reply =
                                    Some(response(dispatch(dm, state, "/os/upgrade", body), false))
                            } else {
                                upload = Some(body)
                            }
                            continue;
                        }
                        Ok((path, len)) => header = Some((String::from(path), off + 4, len)),
                        Err(e) => {
                            reply = Some(response(Err(e), false));
                            continue;
                        }
                    }
                } else if request.len() >= MAX_HEAD {
                    reply = Some(response(Err("header too long"), false))
                }
            }
            if let Some((path, start, len)) = &header {
                if request.len() >= start + len {
                    let result = if request.len() != start + len {
                        Err("excess data")
                    } else {
                        dispatch(dm, state, path, &request[*start..])
                    };
                    reset = (path == "/reset" || path == "/os/boot") && result.is_ok();
                    reply = Some(response(result, path == "/"));
                    until = ms() + 5000;
                }
            }
        }
        set.get_mut::<tcp::Socket>(h).abort();
        if reset {
            let end = ms() + 200;
            while ms() < end {
                iface.poll(now(), &mut nic, &mut set);
            }
            bsp::reset()
        }
    }
}
fn now() -> Instant {
    Instant::from_millis(ms())
}

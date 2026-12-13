//! Small persistent environment. Boot entries are an ordered fallback list.
use crate::{dm::Model, hw::*, persist, say, Res};
use alloc::{format, string::String};
const CAP: usize = 2036;
pub struct Env([u8; CAP]);
impl Env {
    pub fn load(dm: &mut Model) -> Self {
        let mut env = Self([0; CAP]);
        if persist::exists(dm)
            && persist::load(persist::ENV, &mut env.0)
            && env.0.contains(&0)
            && core::str::from_utf8(&env.0).is_ok()
        {
            return env;
        }
        let mut env = Self([0; CAP]);
        env.set("bootdelay", "2").unwrap();
        env
    }
    fn lines(&self) -> impl Iterator<Item = (&str, &str)> {
        core::str::from_utf8(&self.0)
            .unwrap()
            .split('\0')
            .take_while(|v| !v.is_empty())
            .filter_map(|v| v.split_once('='))
    }
    pub fn bootargs(&self) -> Option<&str> {
        let args = self.get("bootargs");
        (!args.is_empty()).then_some(args)
    }
    pub fn get(&self, k: &str) -> &str {
        self.lines()
            .find(|(key, _)| *key == k)
            .map_or("", |(_, v)| v)
    }
    pub fn print(&self, key: Option<&str>) {
        for (k, v) in self.lines() {
            if key.is_none_or(|x| x == k) {
                say!("{}={}", k, v)
            }
        }
    }
    pub fn set(&mut self, k: &str, v: &str) -> Res {
        if k.is_empty()
            || !k
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || b"_-.".contains(&x))
        {
            return Err("environment key");
        }
        if k == "bootdelay" && !v.is_empty() && !matches!(v.parse::<i32>(), Ok(-1..=60)) {
            return Err("bootdelay -1..60");
        }
        if k == "bootcmd" && !v.is_empty() {
            for line in v.split(';') {
                if !matches!(
                    line.split_ascii_whitespace().next(),
                    Some("diskboot" | "booti" | "bootm" | "bootflow" | "bootefi" | "run")
                ) {
                    return Err("bootcmd expects boot entries");
                }
            }
        }
        let mut data = String::new();
        for (key, val) in self.lines() {
            if k != key {
                data.push_str(&format!("{key}={val}\0"))
            }
        }
        if !v.is_empty() {
            data.push_str(&format!("{k}={v}\0"))
        }
        if data.len() >= CAP {
            return Err("environment full");
        }
        self.0.fill(0);
        self.0[..data.len()].copy_from_slice(data.as_bytes());
        Ok(())
    }
    pub fn loaded(&mut self, addr: usize, len: usize) -> Res {
        let mut next = Self(self.0);
        next.set("fileaddr", &format!("{addr:x}"))?;
        next.set("filesize", &format!("{len:x}"))?;
        *self = next;
        Ok(())
    }
    pub fn expand(&self, text: &str) -> Result<String, &'static str> {
        let mut out = String::new();
        let mut rest = text;
        while let Some((prefix, tail)) = rest.split_once("${") {
            let (key, end) = tail.split_once('}').ok_or("unterminated variable")?;
            let value = self.get(key);
            if value.is_empty() && key != "bootargs" {
                return Err("unknown variable");
            }
            out.push_str(prefix);
            out.push_str(value);
            if out.len() > 2047 {
                return Err("expanded line too long");
            }
            rest = end;
        }
        out.push_str(rest);
        if out.len() > 2047 {
            return Err("expanded line too long");
        }
        Ok(out)
    }
    pub fn save(&self, dm: &mut Model) -> Res {
        if !persist::exists(dm) {
            return Err("environment flash");
        }
        persist::save(dm, persist::ENV, &self.0)?;
        say!("environment saved");
        Ok(())
    }
    pub fn autoboot(&self) -> bool {
        let delay = self.get("bootdelay").parse::<i64>().unwrap_or(2);
        if self.get("bootcmd").is_empty() || !(0..=60).contains(&delay) {
            return false;
        }
        say!("autoboot in {}s, press any key to cancel", delay);
        let end = ms() + 1000 * delay;
        while ms() < end {
            if rx_ready() {
                receive();
                return false;
            }
        }
        true
    }
}

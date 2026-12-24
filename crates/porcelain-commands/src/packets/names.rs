//! The names behind the addresses, from systemd-resolved: those it knows already, and every
//! lookup from now on. Nothing is looked up for this.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use serde_json::{Value, json};

use super::plain;

const SOCKET: &str = "/run/systemd/resolve/io.systemd.Resolve.Monitor";
const CNAME: u64 = 5;

pub struct Names(Arc<Mutex<HashMap<IpAddr, String>>>);

impl Names {
    pub fn none() -> Self {
        Self(Arc::default())
    }

    /// Follows the lookups for as long as the program runs. Without the service, addresses stay
    /// addresses.
    pub fn watch() -> Self {
        let names = Self::none();
        // First, so that nothing falls between the two.
        if let Ok(replies) = call("SubscribeQueryResults", true) {
            let known = Arc::clone(&names.0);
            thread::spawn(move || {
                for reply in replies {
                    let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
                    known.extend(answers(&reply));
                }
            });
        }
        if let Some(reply) = call("DumpCache", false)
            .ok()
            .and_then(|mut replies| replies.next())
        {
            let mut known = names.0.lock().unwrap_or_else(PoisonError::into_inner);
            for (address, name) in cached(&reply) {
                known.entry(address).or_insert(name);
            }
        }
        names
    }

    pub fn of(&self, address: IpAddr) -> Option<String> {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.get(&address).cloned()
    }
}

/// Varlink: JSON messages, each ending with a zero.
fn call(method: &str, more: bool) -> std::io::Result<impl Iterator<Item = Value>> {
    let mut stream = UnixStream::connect(SOCKET)?;
    let method = format!("io.systemd.Resolve.Monitor.{method}");
    let mut message = json!({ "method": method, "parameters": {} });
    if more {
        message["more"] = true.into();
    }
    stream.write_all(format!("{message}\0").as_bytes())?;
    let replies = BufReader::new(stream).split(0).map_while(Result::ok);
    Ok(replies.filter_map(|reply| {
        let mut reply: Value = serde_json::from_slice(&reply).ok()?;
        Some(reply["parameters"].take())
    }))
}

/// The addresses in one lookup's answer, with the name that was asked for.
fn answers(reply: &Value) -> Vec<(IpAddr, String)> {
    // Where the first name leads to another one, the first is in "collectedQuestions".
    let name = ["collectedQuestions", "question"]
        .iter()
        .find_map(|key| reply[key][0]["name"].as_str());
    let Some(name) = name.map(plain) else {
        return Vec::new();
    };
    let records = reply["answer"].as_array().into_iter().flatten();
    records
        .filter_map(|record| Some((address(&record["rr"])?, name.clone())))
        .collect()
}

fn cached(reply: &Value) -> Vec<(IpAddr, String)> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let records: Vec<Value> = list(&reply["dump"])
        .iter()
        .flat_map(|scope| list(&scope["cache"]))
        .flat_map(|entry| list(&entry["rrs"]))
        .map(|mut record| record["rr"].take())
        .collect();
    // From the name with the addresses back to the one that was asked for.
    let mut asked: HashMap<&str, &str> = HashMap::new();
    for record in records
        .iter()
        .filter(|record| record["key"]["type"] == CNAME)
    {
        if let (Some(to), Some(from)) = (record["name"].as_str(), record["key"]["name"].as_str()) {
            asked.insert(to, from);
        }
    }
    let first = |mut name| {
        // Names can lead in a circle.
        for _ in 0..asked.len() {
            name = asked.get(name).copied().unwrap_or(name);
        }
        plain(name)
    };
    records
        .iter()
        .filter_map(|record| Some((address(record)?, first(record["key"]["name"].as_str()?))))
        .collect()
}

fn address(record: &Value) -> Option<IpAddr> {
    let bytes = record["address"].as_array()?.iter();
    let bytes: Option<Vec<u8>> = bytes.map(|byte| byte.as_u64()?.try_into().ok()).collect();
    let bytes = bytes?;
    if let Ok(four) = <[u8; 4]>::try_from(bytes.as_slice()) {
        return Some(Ipv4Addr::from(four).into());
    }
    let sixteen = <[u8; 16]>::try_from(bytes).ok()?;
    Some(Ipv6Addr::from(sixteen).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_that_was_asked_for() {
        let ip: IpAddr = "140.82.121.4".parse().unwrap();
        let expected = vec![(ip, "www.github.com".to_owned())];
        let alias = json!({"key":{"type":5,"name":"www.github.com"},"name":"github.com"});
        let host = json!({"key":{"type":1,"name":"github.com"},"address":[140,82,121,4]});
        let reply = json!({
            "question": [{"type":1,"name":"github.com"}],
            "collectedQuestions": [{"type":1,"name":"www.github.com"}],
            "answer": [{ "rr": host }],
        });
        assert_eq!(answers(&reply), expected);
        let reply = json!({ "dump": [{ "cache": [
            { "rrs": [{ "rr": alias }] },
            { "rrs": [{ "rr": host }] },
        ] }] });
        assert_eq!(cached(&reply), expected);
        assert!(answers(&json!({"ready":true})).is_empty());
    }
}

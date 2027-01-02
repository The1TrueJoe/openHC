//! Shared MQTT plumbing for openHC daemons.
//!
//! Every board runs mosquitto; every daemon (iod, sysmond, audiod) is a
//! client of it and publishes its OWN topics under one tree, `<prefix>/<host>/`.
//! This crate is the part they must agree on, so it lives in one place:
//!
//! * the topic base — iod's MQTT settings decide it (`prefix`, `client_id`,
//!   defaulting to `openhc` / the hostname), and every daemon reads the same
//!   file so a renamed tree moves all of them together;
//! * the connection — each daemon is its own client (`<client_id>-<service>`)
//!   with a retained last will on `<base>/status/<service>`, so an integration
//!   can tell which part of the box went away;
//! * the payload rules — scalars bare (`ON`/`OFF`, numbers, plain strings, for
//!   shell scripts and Home Assistant), anything structured as JSON;
//! * retained state — published only when it changes, and all of it again on
//!   every (re)connect, because the broker keeps retained state in RAM.
use rumqttc::{AsyncClient, LastWill, MqttOptions, QoS};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

/// `<prefix>/<client_id>` — the root every topic hangs off.
#[derive(Clone, Debug)]
pub struct Base {
    pub prefix: String,
    pub client_id: String,
}

#[derive(serde::Deserialize, Default)]
struct IodSettings {
    #[serde(default)]
    mqtt: IodMqtt,
}
#[derive(serde::Deserialize, Default)]
struct IodMqtt {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    client_id: String,
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "openhc".into())
}

impl Base {
    /// The same answer iod gives: its settings file (`IOD_SETTINGS`, else
    /// `/data/ohc/iod.json` or `/etc/openhc/iod.json`, whichever exists), then
    /// the environment (`IOD_MQTT_PREFIX`, `IOD_MQTT_CLIENT_ID`), then
    /// `openhc` / the hostname.
    pub fn resolve() -> Base {
        let path = std::env::var("IOD_SETTINGS").ok().unwrap_or_else(|| {
            ["/data/ohc/iod.json", "/etc/openhc/iod.json"]
                .into_iter()
                .find(|p| std::path::Path::new(p).exists())
                .unwrap_or("/etc/openhc/iod.json")
                .to_string()
        });
        let s: IodSettings = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let pick = |env: &str, file: String, dflt: String| {
            std::env::var(env).ok().filter(|v| !v.is_empty())
                .or(Some(file).filter(|v| !v.is_empty()))
                .unwrap_or(dflt)
        };
        Base {
            prefix: pick("IOD_MQTT_PREFIX", s.mqtt.prefix, "openhc".into()),
            client_id: pick("IOD_MQTT_CLIENT_ID", s.mqtt.client_id, hostname()),
        }
    }

    pub fn root(&self) -> String {
        format!("{}/{}", self.prefix, self.client_id)
    }
    /// `<base>/state/<path>` — retained state.
    pub fn state(&self, path: &str) -> String {
        format!("{}/state/{path}", self.root())
    }
    /// `<base>/cmd/<path>` — commands (subscribe with `cmd("audio/#")`).
    pub fn cmd(&self, path: &str) -> String {
        format!("{}/cmd/{path}", self.root())
    }
}

/// The box's broker: `OHC_MQTT_BROKER` (`host:port`), default loopback 1883.
pub fn broker() -> (String, u16) {
    let s = std::env::var("OHC_MQTT_BROKER").unwrap_or_else(|_| "127.0.0.1:1883".into());
    match s.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(1883)),
        None => (s, 1883),
    }
}

/// Packet ceiling (bytes) in both directions. `rumqttc`'s default is 10 KiB,
/// which `sysmond`'s six-hour `state/health/history` (~30-45 KiB at 360 minute
/// points; >10 KiB after ~2 h) exceeds, making `EventLoop::poll` fail with
/// `OutgoingPacketTooLarge` and reconnect every 3 s on `Retained::republish`.
pub const MAX_PACKET_SIZE: usize = 256 * 1024;

/// Connection options for `service`: its own client id, a 30 s keepalive, and a
/// retained `offline` last will on `<base>/status/<service>`.
pub fn options(service: &str, base: &Base) -> MqttOptions {
    let (host, port) = broker();
    options_at(service, base, &host, port)
}

fn options_at(service: &str, base: &Base, host: &str, port: u16) -> MqttOptions {
    let mut o = MqttOptions::new(format!("{}-{service}", base.client_id), host, port);
    o.set_keep_alive(Duration::from_secs(30));
    o.set_max_packet_size(MAX_PACKET_SIZE, MAX_PACKET_SIZE);
    o.set_last_will(LastWill::new(status_topic(service, base), "offline", QoS::AtLeastOnce, true));
    o
}

pub fn status_topic(service: &str, base: &Base) -> String {
    format!("{}/status/{service}", base.root())
}

/// Scalars bare, everything structured as JSON — the rule iod has always used,
/// and the one the web UI's decoder undoes.
pub fn payload(v: &Value) -> String {
    match v {
        Value::Bool(b) => (if *b { "ON" } else { "OFF" }).into(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Retained state for one daemon: publishes a path only when its payload
/// changed, remembers everything, and republishes it all after a reconnect.
#[derive(Default)]
pub struct Retained {
    last: HashMap<String, String>,
}

impl Retained {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set `<base>/state/<path>`. Returns whether anything was sent.
    pub async fn set(&mut self, client: &AsyncClient, base: &Base, path: &str, v: &Value) -> bool {
        let body = payload(v);
        if self.last.get(path) == Some(&body) {
            return false;
        }
        let topic = base.state(path);
        let pkt_len = qos1_publish_len(&topic, body.len());
        if pkt_len > MAX_PACKET_SIZE {
            eprintln!("ohcmqtt: {topic}: {pkt_len} B exceeds {MAX_PACKET_SIZE} B limit; dropping");
            return false;
        }
        let ok = client.publish(topic, QoS::AtLeastOnce, true, body.clone()).await.is_ok();
        if ok {
            self.last.insert(path.to_string(), body);
        }
        ok
    }

    /// Everything again — call on every ConnAck (the broker keeps retained
    /// state in RAM, and a restarted broker has none).
    pub async fn republish(&self, client: &AsyncClient, base: &Base) {
        for (path, body) in &self.last {
            let _ = client.publish(base.state(path), QoS::AtLeastOnce, true, body.clone()).await;
        }
    }
}

/// Wire byte length of an MQTT v3.1.1 QoS-1 PUBLISH packet.
fn qos1_publish_len(topic: &str, body_len: usize) -> usize {
    let rem = 2 + topic.len() + 2 + body_len;
    let mut r = rem;
    let mut vlen = 0;
    loop {
        r /= 128;
        vlen += 1;
        if r == 0 {
            break;
        }
    }
    1 + vlen + rem
}

/// Announce `<base>/status/<service>` = online (retained); pair with the last
/// will from [`options`].
pub async fn online(client: &AsyncClient, service: &str, base: &Base) {
    let _ = client.publish(status_topic(service, base), QoS::AtLeastOnce, true, "online").await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn payload_rules() {
        assert_eq!(payload(&serde_json::json!(true)), "ON");
        assert_eq!(payload(&serde_json::json!(42)), "42");
        assert_eq!(payload(&serde_json::json!("x y")), "x y");
        assert_eq!(payload(&serde_json::json!([1, 2])), "[1,2]");
    }
    #[test]
    fn topics() {
        let b = Base { prefix: "openhc".into(), client_id: "box".into() };
        assert_eq!(b.state("audio/map"), "openhc/box/state/audio/map");
        assert_eq!(b.cmd("audio/#"), "openhc/box/cmd/audio/#");
        assert_eq!(status_topic("audiod", &b), "openhc/box/status/audiod");
        assert_eq!(options("sysmond", &b).max_packet_size(), MAX_PACKET_SIZE);
    }

    async fn read_mqtt_packet(sock: &mut tokio::net::TcpStream) -> Vec<u8> {
        use tokio::io::AsyncReadExt;
        let mut hdr = [0u8; 1];
        sock.read_exact(&mut hdr).await.unwrap();
        let mut pkt = vec![hdr[0]];
        let (mut rem, mut mul) = (0usize, 1usize);
        for _ in 0..4 {
            let mut b = [0u8; 1];
            sock.read_exact(&mut b).await.unwrap();
            pkt.push(b[0]);
            rem += ((b[0] & 0x7f) as usize) * mul;
            if b[0] & 0x80 == 0 {
                break;
            }
            mul *= 128;
        }
        let start = pkt.len();
        pkt.resize(start + rem, 0);
        sock.read_exact(&mut pkt[start..]).await.unwrap();
        pkt
    }

    #[tokio::test]
    async fn transfers_packets_above_rumqttc_default_10k_cap_both_ways() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let broker = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let conn = read_mqtt_packet(&mut sock).await;
            assert_eq!(conn[0] >> 4, 1, "expected MQTT CONNECT");
            sock.write_all(&[0x20, 0x02, 0x00, 0x00]).await.unwrap(); // CONNACK

            let pub_pkt = read_mqtt_packet(&mut sock).await;
            assert_eq!(pub_pkt[0] >> 4, 3, "expected MQTT PUBLISH");
            assert!(pub_pkt.len() > 34 * 1024);

            // Send an incoming >32 KiB QoS-0 PUBLISH back to verify max_incoming_packet_size too.
            let topic = b"openhc/openea5/cmd/ir";
            let body = vec![b'y'; 34 * 1024];
            let mut rem = 2 + topic.len() + body.len();
            let mut pkt = vec![0x30];
            loop {
                let mut b = (rem % 128) as u8;
                rem /= 128;
                if rem > 0 {
                    b |= 0x80;
                }
                pkt.push(b);
                if rem == 0 {
                    break;
                }
            }
            pkt.extend_from_slice(&(topic.len() as u16).to_be_bytes());
            pkt.extend_from_slice(topic);
            pkt.extend_from_slice(&body);
            sock.write_all(&pkt).await.unwrap();

            // Keep socket open until client finishes reading the incoming packet.
            let mut eof = [0u8; 16];
            let _ = sock.read(&mut eof).await;
        });

        let b = Base { prefix: "openhc".into(), client_id: "openea5".into() };
        let (client, mut events) = AsyncClient::new(options_at("sysmond", &b, "127.0.0.1", port), 16);
        let mut retained = Retained::new();

        // An oversized (>256 KiB) value is rejected up front and never cached in `last`.
        let huge = serde_json::json!({ "samples": "z".repeat(MAX_PACKET_SIZE) });
        assert!(!retained.set(&client, &b, "health/history", &huge).await);
        assert!(retained.last.is_empty());

        let big = serde_json::json!({ "samples": "x".repeat(34 * 1024) });
        assert!(retained.set(&client, &b, "health/history", &big).await);

        tokio::time::timeout(Duration::from_secs(10), async move {
            loop {
                let ev = events.poll().await.expect("EventLoop::poll must not fail on >10 KiB packet");
                if let rumqttc::Event::Incoming(rumqttc::Incoming::Publish(p)) = ev {
                    assert_eq!(p.payload.len(), 34 * 1024);
                    break;
                }
            }
            drop(client);
            drop(events);
            broker.await.unwrap();
        })
        .await
        .unwrap();
    }
}

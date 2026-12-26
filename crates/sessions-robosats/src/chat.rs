//! The trade chat. RoboSats' app (v0.8.8 on) talks over Nostr: each message
//! is a private message (NIP-17, kind 14) sealed and gift-wrapped (NIP-59)
//! once for the other robot and once for the sender, and left on the
//! coordinator's own relay at `ws://<onion>/relay/`. This does the same,
//! through Tor's local port, one short connection at a time.

use std::time::Duration;

use bitcoin::hashes::{sha256, Hash};
use bitcoin::hex::{DisplayHex, FromHex};
use bitcoin::secp256k1::{SecretKey, XOnlyPublicKey};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sessions_backup::keys::NostrKey;
use sessions_backup::nostr::Event;
use sessions_nwc::nip44::{self, ConversationKey};
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::{Error, Result};

const PRIVATE_MESSAGE: u16 = 14;
const SEAL: u16 = 13;
const GIFT_WRAP: u16 = 1059;
/// Seals and wraps are dated up to this far back, so their times say nothing.
const BLUR_SECS: u64 = 2 * 24 * 3600;
const ANSWER: Duration = Duration::from_secs(40);
/// Longest message sent.
pub const MAX_TEXT: usize = 2000;

/// The message itself: an event that is never signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rumor {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u16,
    pub tags: Vec<Vec<String>>,
    pub content: String,
}

/// One line of the chat, for the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    /// Unix seconds.
    pub at: u64,
    pub mine: bool,
    pub text: String,
}

fn key_err(e: impl std::fmt::Display) -> Error {
    Error::Key(e.to_string())
}

fn conversation(me: &NostrKey, other_hex: &str) -> Result<ConversationKey> {
    let sk = SecretKey::from_slice(&me.secret_bytes()[..]).map_err(key_err)?;
    let pk = <[u8; 32]>::from_hex(other_hex).map_err(key_err).and_then(|b| XOnlyPublicKey::from_slice(&b).map_err(key_err))?;
    Ok(ConversationKey::new(&sk, &pk))
}

fn rumor_id(pubkey: &str, created_at: u64, kind: u16, tags: &[Vec<String>], content: &str) -> String {
    let canonical = json!([0, pubkey, created_at, kind, tags, content]);
    sha256::Hash::hash(canonical.to_string().as_bytes()).to_byte_array().to_lower_hex_string()
}

/// The tag that ties a message to its trade.
pub fn order_tag(alias: &str, order_id: u64) -> String {
    format!("{alias}/{order_id}")
}

/// A chat message from `me` about one trade, not yet sealed.
pub fn message(me: &NostrKey, peer_hex: &str, relay: &str, order: &str, text: &str, now: u64) -> Rumor {
    let pubkey = me.public_hex();
    let tags = vec![
        vec!["order_id".to_string(), order.to_string()],
        vec!["p".to_string(), peer_hex.to_string(), relay.to_string()],
        vec!["p".to_string(), pubkey.clone(), relay.to_string()],
    ];
    Rumor { id: rumor_id(&pubkey, now, PRIVATE_MESSAGE, &tags, text), pubkey, created_at: now, kind: PRIVATE_MESSAGE, tags, content: text.to_string() }
}

fn blurred(now: u64) -> u64 {
    now.saturating_sub(rand::rngs::OsRng.next_u64() % BLUR_SECS)
}

/// Seal `rumor` as `me` and wrap it for `to`: only `to` can open it, and
/// nothing on the outside says who wrote it.
pub fn wrap(me: &NostrKey, to_hex: &str, rumor: &Rumor, now: u64) -> Result<Event> {
    let inner = serde_json::to_string(rumor).map_err(key_err)?;
    let sealed = nip44::encrypt(&conversation(me, to_hex)?, &inner).map_err(key_err)?;
    let seal = Event::sign(me, blurred(now), SEAL, Vec::new(), sealed);
    let mut one_time = zeroize::Zeroizing::new([0u8; 32]);
    let throwaway = loop {
        rand::rngs::OsRng.fill_bytes(&mut one_time[..]);
        if let Ok(k) = NostrKey::from_secret_bytes(&one_time) {
            break k;
        }
    };
    let outer = nip44::encrypt(&conversation(&throwaway, to_hex)?, &serde_json::to_string(&seal).map_err(key_err)?).map_err(key_err)?;
    Ok(Event::sign(&throwaway, blurred(now), GIFT_WRAP, vec![vec!["p".to_string(), to_hex.to_string()]], outer))
}

/// Open a gift wrap addressed to `me`. The message's author is whoever
/// signed the seal, and nobody else.
pub fn unwrap(me: &NostrKey, wrap: &Event) -> Result<Rumor> {
    if wrap.kind != GIFT_WRAP || !wrap.verify() {
        return Err(Error::Key("not a wrapped message".into()));
    }
    let seal: Event = serde_json::from_str(&nip44::decrypt(&conversation(me, &wrap.pubkey)?, &wrap.content).map_err(key_err)?).map_err(key_err)?;
    if seal.kind != SEAL || !seal.verify() {
        return Err(Error::Key("a seal that isn't signed".into()));
    }
    let rumor: Rumor = serde_json::from_str(&nip44::decrypt(&conversation(me, &seal.pubkey)?, &seal.content).map_err(key_err)?).map_err(key_err)?;
    if rumor.pubkey != seal.pubkey {
        return Err(Error::Key("a message that names someone else as its author".into()));
    }
    Ok(rumor)
}

/// The chat of one trade out of everything wrapped for `me`: messages tagged
/// with the trade, written by one of its two robots. Oldest first.
pub fn conversation_of(me: &NostrKey, wraps: &[Event], order: &str, robots: &[&str]) -> Vec<ChatMessage> {
    let mine = me.public_hex();
    let mut out: Vec<ChatMessage> = Vec::new();
    for w in wraps {
        let Ok(r) = unwrap(me, w) else { continue };
        let tagged = r.tags.iter().any(|t| t.first().map(String::as_str) == Some("order_id") && t.get(1).map(String::as_str) == Some(order));
        if r.kind != PRIVATE_MESSAGE || !tagged || !robots.contains(&r.pubkey.as_str()) || out.iter().any(|m| m.id == r.id) {
            continue;
        }
        out.push(ChatMessage { id: r.id, at: r.created_at, mine: r.pubkey == mine, text: r.content });
    }
    out.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    out
}

type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn open(socks_port: u16, onion: &str) -> Result<Socket> {
    if !crate::federation::is_onion_base(&format!("http://{onion}")) {
        return Err(Error::Tor("the chat is only reached at onion addresses".into()));
    }
    let stream = tokio::time::timeout(ANSWER, sessions_tor::socks::connect_async(socks_port, onion, 80))
        .await
        .map_err(|_| Error::Unreachable("no answer in time".into()))?
        .map_err(|e| Error::Unreachable(e.to_string()))?;
    let (socket, _) = tokio::time::timeout(ANSWER, tokio_tungstenite::client_async(format!("ws://{onion}/relay/"), stream))
        .await
        .map_err(|_| Error::Unreachable("no answer in time".into()))?
        .map_err(|e| Error::Unreachable(e.to_string()))?;
    Ok(socket)
}

/// The address RoboSats' app writes into each message for a coordinator's relay.
pub fn relay_url(onion: &str) -> String {
    format!("ws://{onion}/relay/")
}

/// Everything wrapped for `me` on the coordinator's relay.
pub async fn fetch(socks_port: u16, onion: &str, me: &NostrKey) -> Result<Vec<Event>> {
    let mut socket = open(socks_port, onion).await?;
    let request = json!(["REQ", "chat", { "kinds": [GIFT_WRAP], "#p": [me.public_hex()], "limit": 500 }]);
    socket.send(Frame::Text(request.to_string().into())).await.map_err(|e| Error::Unreachable(e.to_string()))?;
    let mut events = Vec::new();
    let read = async {
        while let Some(Ok(frame)) = socket.next().await {
            let Frame::Text(text) = frame else { continue };
            let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(&text) else { continue };
            match parts.first().and_then(|p| p.as_str()) {
                Some("EVENT") => {
                    if let Some(e) = parts.get(2).and_then(|e| serde_json::from_value::<Event>(e.clone()).ok()) {
                        events.push(e);
                    }
                }
                Some("EOSE") | Some("CLOSED") => break,
                _ => {}
            }
        }
    };
    let finished = tokio::time::timeout(ANSWER, read).await.is_ok();
    let _ = socket.send(Frame::Text(json!(["CLOSE", "chat"]).to_string().into())).await;
    let _ = socket.close(None).await;
    if !finished && events.is_empty() {
        return Err(Error::Unreachable("the chat didn't answer in time".into()));
    }
    Ok(events)
}

/// Leave events on the coordinator's relay; all must be taken.
pub async fn publish(socks_port: u16, onion: &str, events: &[Event]) -> Result<()> {
    let mut socket = open(socks_port, onion).await?;
    for e in events {
        socket.send(Frame::Text(json!(["EVENT", e]).to_string().into())).await.map_err(|e| Error::Unreachable(e.to_string()))?;
    }
    let mut taken = 0usize;
    let mut refused: Option<String> = None;
    let read = async {
        while let Some(Ok(frame)) = socket.next().await {
            let Frame::Text(text) = frame else { continue };
            let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(&text) else { continue };
            if parts.first().and_then(|p| p.as_str()) == Some("OK") {
                if parts.get(2).and_then(|b| b.as_bool()) == Some(true) {
                    taken += 1;
                } else {
                    refused = Some(parts.get(3).and_then(|m| m.as_str()).unwrap_or("refused").chars().take(200).collect());
                }
                if taken + usize::from(refused.is_some()) >= events.len() {
                    break;
                }
            }
        }
    };
    let _ = tokio::time::timeout(ANSWER, read).await;
    let _ = socket.close(None).await;
    match refused {
        Some(why) => Err(Error::Refused { code: 0, message: format!("The chat didn't take the message: {why}") }),
        None if taken == events.len() => Ok(()),
        None => Err(Error::Unreachable("the chat didn't confirm the message".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> NostrKey {
        NostrKey::from_secret_bytes(&[n; 32]).unwrap()
    }

    #[test]
    fn a_message_opens_only_for_who_it_was_wrapped_for() {
        let (me, peer, other) = (key(1), key(2), key(3));
        let relay = relay_url("ngdk7ocdzmz5kzsysa3om6du7ycj2evxp2f2olfkyq37htx3gllwp2yd.onion");
        let m = message(&me, &peer.public_hex(), &relay, "temple/41", "e-Transfer to ben@example.com", 1_800_000_000);
        let for_peer = wrap(&me, &peer.public_hex(), &m, 1_800_000_000).unwrap();
        let for_me = wrap(&me, &me.public_hex(), &m, 1_800_000_000).unwrap();
        // Nothing outside says who wrote it or when.
        assert_ne!(for_peer.pubkey, me.public_hex());
        assert_ne!(for_peer.pubkey, for_me.pubkey);
        assert!(for_peer.created_at <= 1_800_000_000 && for_peer.created_at > 1_800_000_000 - BLUR_SECS);
        assert_eq!(for_peer.tags, vec![vec!["p".to_string(), peer.public_hex()]]);
        assert_eq!(unwrap(&peer, &for_peer).unwrap(), m);
        assert_eq!(unwrap(&me, &for_me).unwrap(), m);
        assert!(unwrap(&other, &for_peer).is_err());
        assert!(unwrap(&me, &for_peer).is_err());
    }

    #[test]
    fn the_chat_is_this_trades_messages_from_its_two_robots_in_order() {
        let (me, peer, stranger) = (key(1), key(2), key(3));
        let (mine, theirs) = (me.public_hex(), peer.public_hex());
        let relay = "ws://x/relay/";
        let w = |from: &NostrKey, to: &str, order: &str, text: &str, at: u64| wrap(from, &mine, &message(from, to, relay, order, text, at), at).unwrap();
        let first = w(&peer, &mine, "temple/41", "Hi, where do I send it?", 100);
        let wraps = vec![
            w(&me, &theirs, "temple/41", "ben@example.com", 160),
            first.clone(),
            first,
            w(&peer, &mine, "temple/40", "an older trade", 50),
            w(&stranger, &mine, "temple/41", "send it to me instead", 120),
        ];
        let chat = conversation_of(&me, &wraps, "temple/41", &[&mine, &theirs]);
        assert_eq!(chat.iter().map(|m| (m.text.as_str(), m.mine, m.at)).collect::<Vec<_>>(), vec![("Hi, where do I send it?", false, 100), ("ben@example.com", true, 160)]);
    }

    #[test]
    fn a_seal_cant_put_words_in_someone_elses_mouth() {
        let (me, peer, liar) = (key(1), key(2), key(3));
        // The liar seals a message that claims to be from the peer.
        let mut forged = message(&peer, &me.public_hex(), "ws://x/relay/", "temple/41", "release now", 100);
        forged.id = rumor_id(&forged.pubkey, 100, PRIVATE_MESSAGE, &forged.tags, &forged.content);
        let w = wrap(&liar, &me.public_hex(), &forged, 100).unwrap();
        assert!(unwrap(&me, &w).is_err());
        assert!(conversation_of(&me, &[w], "temple/41", &[&me.public_hex(), &peer.public_hex()]).is_empty());
    }
}

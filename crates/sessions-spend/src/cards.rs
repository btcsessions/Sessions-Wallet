//! Saved gift cards.
//!
//! A card's code is as good as money, so every card is sealed on its own
//! with a key from the wallet's seed. What sits on disk (`cards.json`) and
//! what travels in the wallet backup is the same list of
//! `{ "id": …, "v": <sealed> }` records: readable only with the seed, and
//! merged between linked devices record by record (see
//! `sessions_backup::merge`, which matches records by `id`).
//!
//! A deleted card that came from Bitrefill stays as an empty record (its
//! `deleted` flag set), so importing the account's orders again doesn't bring
//! it back.

use std::collections::BTreeMap;
use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use bitcoin::hashes::{sha256, Hash};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sessions_backup::crypto;
use zeroize::Zeroizing;

use crate::{Result, SpendError};

/// Enough for a few hundred cards without filling the wallet backup
/// (sealed text doesn't compress).
pub const MAX_CARDS: usize = 300;
/// Longest text kept for any one field.
const MAX_FIELD: usize = 600;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    /// `"bitrefill"` or `"manual"`.
    pub source: String,
    /// Bitrefill's ids, to find the order again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<String>,
    /// The shop ("Amazon.ca Canada").
    pub name: String,
    /// What it was bought for ("50"), with its currency ("CAD").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// The shop's own page for the card, when it's redeemed there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The barcode the shop's own page shows for this card, read from a
    /// picture of it. (Shops often put more in it than the card's number.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barcode: Option<Barcode>,
    /// Anything else Bitrefill sent with the card (serial number, expiry…).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
    /// Unix seconds.
    pub added_at: u64,
    #[serde(default)]
    pub archived: bool,
    /// Archived or restored here, and Bitrefill hasn't been told yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archive_unsent: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// A barcode, as what it is and what it says, so it can be drawn again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Barcode {
    /// One of [`BARCODE_KINDS`].
    pub kind: String,
    pub text: String,
}

/// The kinds of barcode a card can keep (the names the screen draws by).
pub const BARCODE_KINDS: [&str; 12] =
    ["code128", "code39", "code93", "ean13", "ean8", "upca", "upce", "interleaved2of5", "qrcode", "pdf417", "datamatrix", "azteccode"];

impl Barcode {
    /// A barcode worth keeping: a known kind, and printable text of a
    /// sensible length.
    pub fn checked(kind: &str, text: &str) -> Result<Self> {
        let ok = BARCODE_KINDS.contains(&kind)
            && (1..=600).contains(&text.chars().count())
            && text.chars().all(|c| !c.is_control() || c == '\n' || c == '\r' || c == '\t' || c == '\u{1d}');
        if !ok {
            return Err(SpendError::Invalid("That barcode can't be kept".into()));
        }
        Ok(Self { kind: kind.into(), text: text.into() })
    }
}

impl Card {
    /// The id of the card for a Bitrefill order: the same on every device,
    /// so the same order never becomes two cards.
    pub fn bitrefill_id(order_id: &str) -> String {
        let safe: String = order_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(48)
            .collect();
        format!("bf-{safe}")
    }

    /// Bitrefill calls a card's main number its "pin" when there is only
    /// one, and puts a real PIN, if any, among the extras ("PIN Code").
    /// Here the number to hand over is always the code. Cards saved before
    /// this was known are put right as they're read.
    pub fn settled(mut self) -> Self {
        if self.source == "bitrefill" && self.code.is_none() && self.pin.is_some() {
            self.code = self.pin.take();
            let key = self
                .extra
                .keys()
                .find(|k| matches!(k.to_lowercase().replace(['_', '-'], " ").trim(), "pin" | "pin code" | "pin number" | "security code"))
                .cloned();
            self.pin = key.and_then(|k| self.extra.remove(&k));
        }
        self
    }

    pub fn manual_id() -> String {
        let n: u64 = rand::random();
        format!("m-{n:016x}")
    }

    /// Trim what a person typed or a server sent to sane sizes.
    pub fn tidy(mut self) -> Self {
        fn clip(s: &mut String) {
            let tidy: String = s.trim().chars().take(MAX_FIELD).collect();
            if tidy != *s {
                *s = tidy;
            }
        }
        fn clip_opt(o: &mut Option<String>) {
            if let Some(s) = o {
                clip(s);
                if s.is_empty() {
                    *o = None;
                }
            }
        }
        clip(&mut self.name);
        for field in [
            &mut self.value,
            &mut self.currency,
            &mut self.code,
            &mut self.pin,
            &mut self.link,
            &mut self.instructions,
        ] {
            clip_opt(field);
        }
        self.extra.retain(|k, v| !k.is_empty() && !v.trim().is_empty());
        while self.extra.len() > 12 {
            self.extra.pop_last();
        }
        for v in self.extra.values_mut() {
            clip(v);
        }
        self
    }

    /// What's left of a deleted Bitrefill card: enough to not import it again.
    fn tombstone(&self) -> Card {
        Card {
            id: self.id.clone(),
            source: self.source.clone(),
            order_id: self.order_id.clone(),
            added_at: self.added_at,
            deleted: true,
            ..Card::default()
        }
    }
}

/// The key cards are sealed with, from a secret only the seed gives.
pub struct CardKey(Zeroizing<[u8; 32]>);

impl CardKey {
    pub fn derive(secret: &str) -> Self {
        let mut input = Zeroizing::new(Vec::with_capacity(secret.len() + 32));
        input.extend_from_slice(b"sessions-wallet/spend/cards/v1\n");
        input.extend_from_slice(secret.as_bytes());
        CardKey(Zeroizing::new(sha256::Hash::hash(&input).to_byte_array()))
    }

    /// A second key from the same secret, for what stays on this device
    /// (the Bitrefill sign-in).
    pub fn derive_local(secret: &str) -> Self {
        let mut input = Zeroizing::new(Vec::with_capacity(secret.len() + 32));
        input.extend_from_slice(b"sessions-wallet/spend/local/v1\n");
        input.extend_from_slice(secret.as_bytes());
        CardKey(Zeroizing::new(sha256::Hash::hash(&input).to_byte_array()))
    }

    pub fn seal(&self, label: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
        crypto::seal(&self.0, label, plain).map_err(|e| SpendError::Invalid(e.to_string()))
    }

    pub fn open(&self, label: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        crypto::open(&self.0, label, sealed).map_err(|_| SpendError::Invalid("That doesn't open with this wallet's key".into()))
    }
}

/// One card as stored and backed up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    pub id: String,
    /// The card, sealed (base64). The id is bound in, so a record can't be
    /// passed off under another id.
    pub v: String,
}

pub fn seal(key: &CardKey, card: &Card) -> Result<Sealed> {
    let json = Zeroizing::new(serde_json::to_vec(card).map_err(|e| SpendError::Invalid(e.to_string()))?);
    Ok(Sealed {
        id: card.id.clone(),
        v: B64.encode(key.seal(card.id.as_bytes(), &json)?),
    })
}

pub fn open(key: &CardKey, sealed: &Sealed) -> Result<Card> {
    let bytes = B64
        .decode(&sealed.v)
        .map_err(|_| SpendError::Invalid("A saved card is damaged".into()))?;
    let plain = key.open(sealed.id.as_bytes(), &bytes)?;
    let card: Card = serde_json::from_slice(&plain).map_err(|_| SpendError::Invalid("A saved card is damaged".into()))?;
    if card.id != sealed.id {
        return Err(SpendError::Invalid("A saved card is damaged".into()));
    }
    Ok(card)
}

/// The saved cards, sealed, in the order they're kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardBox {
    pub records: Vec<Sealed>,
}

impl CardBox {
    /// Read `cards.json`. A missing file is an empty box.
    pub fn load(path: &Path) -> Result<CardBox> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| SpendError::Invalid(format!("cards.json: {e}")))?;
                Ok(CardBox::from_json(&v))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CardBox::default()),
            Err(e) => Err(SpendError::Invalid(format!("cards.json: {e}"))),
        }
    }

    /// From the list in a file or a backup; records that aren't ours are skipped.
    pub fn from_json(list: &Value) -> CardBox {
        let records = list
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| serde_json::from_value::<Sealed>(r.clone()).ok())
                    .filter(|r| safe_id(&r.id) && r.v.len() < 16 * 1024)
                    .take(MAX_CARDS * 2)
                    .collect()
            })
            .unwrap_or_default();
        CardBox { records }
    }

    /// The list as it goes into the file and the backup.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(&self.records).unwrap_or(Value::Array(Vec::new()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(&self.to_json()).map_err(|e| SpendError::Invalid(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| SpendError::Invalid(e.to_string()))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(|e| SpendError::Invalid(e.to_string()))?;
        std::fs::rename(&tmp, path).map_err(|e| SpendError::Invalid(e.to_string()))
    }

    pub fn has(&self, id: &str) -> bool {
        self.records.iter().any(|r| r.id == id)
    }

    /// Every card that opens with `key`, newest first, deleted ones left out.
    /// (A record that doesn't open, say one from a newer version, is kept
    /// in the box and simply not shown.)
    pub fn cards(&self, key: &CardKey) -> Vec<Card> {
        let mut cards: Vec<Card> = self
            .records
            .iter()
            .filter_map(|r| open(key, r).ok())
            .filter(|c| !c.deleted)
            .map(Card::settled)
            .collect();
        cards.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.id.cmp(&b.id)));
        cards
    }

    pub fn get(&self, key: &CardKey, id: &str) -> Option<Card> {
        let record = self.records.iter().find(|r| r.id == id)?;
        open(key, record).ok().filter(|c| !c.deleted).map(Card::settled)
    }

    /// Add a card, or replace the one with its id.
    pub fn put(&mut self, key: &CardKey, card: Card) -> Result<()> {
        let card = card.tidy();
        if !safe_id(&card.id) {
            return Err(SpendError::Invalid("That card can't be saved".into()));
        }
        if card.name.is_empty() {
            return Err(SpendError::Invalid("Give the card a name".into()));
        }
        let sealed = seal(key, &card)?;
        match self.records.iter_mut().find(|r| r.id == card.id) {
            Some(slot) => *slot = sealed,
            None => {
                if self.records.len() >= MAX_CARDS {
                    return Err(SpendError::Invalid(format!(
                        "This wallet keeps up to {MAX_CARDS} cards. Delete some archived ones first"
                    )));
                }
                self.records.push(sealed)
            }
        }
        Ok(())
    }

    /// Add cards that aren't here yet (deleted ones stay deleted). Returns
    /// how many were added.
    pub fn add_new(&mut self, key: &CardKey, cards: Vec<Card>) -> Result<usize> {
        let mut added = 0;
        for card in cards {
            if self.has(&card.id) {
                continue;
            }
            self.put(key, card)?;
            added += 1;
        }
        Ok(added)
    }

    /// Add a card the user asked for by name: one that isn't here, or one
    /// that was deleted here before. Returns whether it was added.
    pub fn bring_in(&mut self, key: &CardKey, card: Card) -> Result<bool> {
        if let Some(record) = self.records.iter().find(|r| r.id == card.id) {
            // Here already, or a record this version can't read: left alone.
            if !open(key, record).is_ok_and(|c| c.deleted) {
                return Ok(false);
            }
        }
        self.put(key, card)?;
        Ok(true)
    }

    /// Keep the barcode read from the shop's page, or forget it (`None`).
    pub fn set_barcode(&mut self, key: &CardKey, id: &str, barcode: Option<Barcode>) -> Result<()> {
        let mut card = self.get(key, id).ok_or_else(|| SpendError::Invalid("That card isn't here any more".into()))?;
        card.barcode = barcode;
        self.put(key, card)
    }

    pub fn set_archived(&mut self, key: &CardKey, id: &str, archived: bool) -> Result<()> {
        let mut card = self.get(key, id).ok_or_else(|| SpendError::Invalid("That card is gone".into()))?;
        // One from Bitrefill: they are told too (see `archive_sent`).
        card.archive_unsent = card.source == "bitrefill" && card.order_id.is_some();
        card.archived = archived;
        self.put(key, card)
    }

    /// Bitrefill now agrees with this card about being archived.
    pub fn archive_sent(&mut self, key: &CardKey, id: &str) -> Result<()> {
        match self.get(key, id) {
            Some(mut card) if card.archive_unsent => {
                card.archive_unsent = false;
                self.put(key, card)
            }
            _ => Ok(()),
        }
    }

    /// Bitrefill says this card is (or isn't) archived there. Taken on
    /// here, unless a change made here is still waiting to be sent.
    /// Returns whether anything changed.
    pub fn archived_elsewhere(&mut self, key: &CardKey, id: &str, archived: bool) -> Result<bool> {
        match self.get(key, id) {
            Some(mut card) if !card.archive_unsent && card.archived != archived => {
                card.archived = archived;
                self.put(key, card)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Delete a card for good. One from Bitrefill leaves an empty record
    /// behind so an import doesn't bring it back.
    pub fn delete(&mut self, key: &CardKey, id: &str) -> Result<()> {
        let Some(pos) = self.records.iter().position(|r| r.id == id) else {
            return Ok(());
        };
        match open(key, &self.records[pos]) {
            Ok(card) if card.source == "bitrefill" => self.records[pos] = seal(key, &card.tombstone())?,
            _ => {
                self.records.remove(pos);
            }
        }
        Ok(())
    }
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, name: &str, at: u64) -> Card {
        Card {
            id: id.into(),
            source: "bitrefill".into(),
            order_id: Some(id.trim_start_matches("bf-").into()),
            name: name.into(),
            value: Some("50".into()),
            currency: Some("CAD".into()),
            code: Some("6034 9281 5520 7716".into()),
            pin: Some("4821".into()),
            added_at: at,
            ..Card::default()
        }
    }

    #[test]
    fn cards_are_unreadable_without_the_key() {
        let key = CardKey::derive("seed words");
        let mut b = CardBox::default();
        b.put(&key, card("bf-1", "Grocer", 10)).unwrap();
        let stored = b.to_json().to_string();
        for secret in ["6034", "4821", "Grocer", "CAD"] {
            assert!(!stored.contains(secret), "{secret} in {stored}");
        }
        assert_eq!(b.cards(&key)[0].code.as_deref(), Some("6034 9281 5520 7716"));
        // Another wallet's key, or the device-only key, opens nothing.
        assert!(b.cards(&CardKey::derive("other words")).is_empty());
        assert!(b.cards(&CardKey::derive_local("seed words")).is_empty());
    }

    #[test]
    fn a_record_cannot_be_moved_under_another_id() {
        let key = CardKey::derive("s");
        let sealed = seal(&key, &card("bf-1", "Grocer", 1)).unwrap();
        let forged = Sealed { id: "bf-2".into(), v: sealed.v.clone() };
        assert!(open(&key, &forged).is_err());
        assert!(open(&key, &sealed).is_ok());
    }

    #[test]
    fn a_card_keeps_the_barcode_read_from_the_shops_page() {
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        b.put(&key, card("bf-1", "Grocer", 10)).unwrap();
        let bars = Barcode::checked("code128", "917993666311186034928155207716").unwrap();
        b.set_barcode(&key, "bf-1", Some(bars.clone())).unwrap();
        // Sealed with the rest of the card, and back again.
        let again = CardBox::from_json(&b.to_json());
        assert_eq!(again.get(&key, "bf-1").unwrap().barcode, Some(bars));
        assert!(!serde_json::to_string(&again.to_json()).unwrap().contains("9179936663"));
        b.set_barcode(&key, "bf-1", None).unwrap();
        assert_eq!(b.get(&key, "bf-1").unwrap().barcode, None);
        assert!(b.set_barcode(&key, "bf-9", None).is_err());
        // Only known kinds, and text that could be a barcode's.
        assert!(Barcode::checked("qrcode", "https://example.com/c/1").is_ok());
        assert!(Barcode::checked("made-up", "123").is_err());
        assert!(Barcode::checked("code128", "").is_err());
        assert!(Barcode::checked("code128", "12\u{0}3").is_err());
        assert!(Barcode::checked("pdf417", &"1".repeat(601)).is_err());
        // A card saved before barcodes were kept reads as having none.
        let plain = serde_json::to_value(card("bf-2", "Fuel", 20)).unwrap();
        assert!(plain.get("barcode").is_none());
    }

    #[test]
    fn bitrefills_lone_pin_is_shown_as_the_code() {
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        // As saved by 0.1.60 to 0.1.62: the number under "pin", the PIN among the extras.
        let mut old = card("bf-1", "Grocer", 10);
        old.code = None;
        old.pin = Some("6034928155207716".into());
        old.extra.insert("PIN Code".into(), "4821".into());
        old.extra.insert("other".into(), "x".into());
        b.put(&key, old).unwrap();
        let read = b.get(&key, "bf-1").unwrap();
        assert_eq!((read.code.as_deref(), read.pin.as_deref()), (Some("6034928155207716"), Some("4821")));
        assert_eq!(read.extra.keys().collect::<Vec<_>>(), ["other"]);
        assert_eq!(b.cards(&key)[0].code.as_deref(), Some("6034928155207716"));
        // No PIN among the extras: just the code.
        let mut lone = card("bf-2", "Fuel", 20);
        lone.code = None;
        lone.pin = Some("ABCD".into());
        let lone = lone.settled();
        assert_eq!((lone.code.as_deref(), lone.pin), (Some("ABCD"), None));
        // A card with both, and one typed in by hand, are left as they are.
        let both = card("bf-3", "Air", 30).settled();
        assert_eq!((both.code.as_deref(), both.pin.as_deref()), (Some("6034 9281 5520 7716"), Some("4821")));
        let mut typed = card("m-1", "Cafe", 40);
        typed.source = "manual".into();
        typed.code = None;
        let typed = typed.settled();
        assert_eq!((typed.code, typed.pin.as_deref()), (None, Some("4821")));
    }

    #[test]
    fn archiving_is_kept_in_step_with_bitrefill() {
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        let mut bought = card("bf-1", "Grocer", 10);
        bought.source = "bitrefill".into();
        bought.order_id = Some("65a1b2c3d4e5f60718293a4b".into());
        b.put(&key, bought).unwrap();
        let mut typed = card("m-1", "Fuel", 20);
        typed.source = "manual".into();
        typed.order_id = None;
        b.put(&key, typed).unwrap();

        // Archived here: waiting to be sent, and Bitrefill's older word doesn't undo it.
        b.set_archived(&key, "bf-1", true).unwrap();
        assert!(b.get(&key, "bf-1").unwrap().archive_unsent);
        assert!(!b.archived_elsewhere(&key, "bf-1", false).unwrap());
        assert!(b.get(&key, "bf-1").unwrap().archived);
        // Sent: from now on Bitrefill's word is taken.
        b.archive_sent(&key, "bf-1").unwrap();
        assert!(!b.get(&key, "bf-1").unwrap().archive_unsent);
        assert!(!b.archived_elsewhere(&key, "bf-1", true).unwrap());
        assert!(b.archived_elsewhere(&key, "bf-1", false).unwrap());
        assert!(!b.get(&key, "bf-1").unwrap().archived);
        // A card typed in by hand is nothing to do with Bitrefill.
        b.set_archived(&key, "m-1", true).unwrap();
        assert!(!b.get(&key, "m-1").unwrap().archive_unsent);
        // A card that's gone: nothing happens.
        assert!(!b.archived_elsewhere(&key, "bf-9", true).unwrap());
        b.archive_sent(&key, "bf-9").unwrap();
        // A version before this one reads the card without the new field.
        let old: Card = serde_json::from_str(r#"{"id":"bf-2","source":"bitrefill","name":"X","addedAt":1}"#).unwrap_or_else(|_| serde_json::from_str(r#"{"id":"bf-2","source":"bitrefill","name":"X","added_at":1}"#).unwrap());
        assert!(!old.archive_unsent);
    }

    #[test]
    fn listing_archiving_and_deleting() {
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        b.put(&key, card("bf-1", "Grocer", 10)).unwrap();
        b.put(&key, card("bf-2", "Coffee", 30)).unwrap();
        let mut manual = card("m-1", "Fuel", 20);
        manual.source = "manual".into();
        b.put(&key, manual).unwrap();
        let names = |b: &CardBox| b.cards(&key).into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(names(&b), ["Coffee", "Fuel", "Grocer"]);

        b.set_archived(&key, "bf-2", true).unwrap();
        assert!(b.get(&key, "bf-2").unwrap().archived);
        assert_eq!(b.records.len(), 3);

        // A manual card goes entirely; a Bitrefill one leaves an empty record.
        b.delete(&key, "m-1").unwrap();
        b.delete(&key, "bf-1").unwrap();
        assert_eq!(names(&b), ["Coffee"]);
        assert_eq!(b.records.len(), 2);
        assert!(b.has("bf-1") && !b.has("m-1"));
        assert!(b.get(&key, "bf-1").is_none());
        let left = open(&key, b.records.iter().find(|r| r.id == "bf-1").unwrap()).unwrap();
        assert!(left.deleted && left.code.is_none() && left.pin.is_none() && left.name.is_empty());

        // Importing the same orders again adds only what's new.
        let added = b
            .add_new(&key, vec![card("bf-1", "Grocer", 10), card("bf-2", "Coffee", 30), card("bf-3", "Air", 40)])
            .unwrap();
        assert_eq!(added, 1);
        assert_eq!(names(&b), ["Air", "Coffee"]);
        assert!(b.get(&key, "bf-2").unwrap().archived);
        b.delete(&key, "nope").unwrap();
        // Asked for by name, a deleted card comes back; one that's here is left as it is.
        assert!(b.bring_in(&key, card("bf-1", "Grocer", 10)).unwrap());
        assert!(!b.bring_in(&key, card("bf-2", "Coffee again", 30)).unwrap());
        assert!(b.bring_in(&key, card("bf-7", "New", 50)).unwrap());
        assert_eq!(names(&b), ["New", "Air", "Coffee", "Grocer"]);
    }

    #[test]
    fn the_file_round_trips_and_stays_the_same_when_nothing_changes() {
        let dir = std::env::temp_dir().join(format!("sessions-spend-{:016x}", rand::random::<u64>()));
        let path = dir.join("cards.json");
        assert_eq!(CardBox::load(&path).unwrap(), CardBox::default());
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        b.put(&key, card("bf-1", "Grocer", 10)).unwrap();
        b.save(&path).unwrap();
        let back = CardBox::load(&path).unwrap();
        // Byte for byte: the backup only uploads when something changed.
        assert_eq!(back.to_json(), b.to_json());
        assert_eq!(back.cards(&key), b.cards(&key));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn junk_in_a_backup_is_left_out() {
        let b = CardBox::from_json(&serde_json::json!([
            { "id": "bf-1", "v": "AAAA" },
            { "id": "../etc", "v": "AAAA" },
            { "id": "bf-2" },
            "text",
            { "id": "bf-3", "v": "x".repeat(20_000) },
        ]));
        assert_eq!(b.records.len(), 1);
        assert!(b.cards(&CardKey::derive("s")).is_empty());
        assert_eq!(CardBox::from_json(&serde_json::json!({})).records.len(), 0);
    }

    #[test]
    fn fields_are_tidied_and_limits_hold() {
        let key = CardKey::derive("s");
        let mut b = CardBox::default();
        let mut c = card("bf-1", "  Grocer  ", 1);
        c.pin = Some("   ".into());
        c.instructions = Some("x".repeat(5000));
        c.extra.insert("serial".into(), " 77 ".into());
        c.extra.insert("blank".into(), " ".into());
        b.put(&key, c).unwrap();
        let got = b.get(&key, "bf-1").unwrap();
        assert_eq!(got.name, "Grocer");
        assert_eq!(got.pin, None);
        assert_eq!(got.instructions.unwrap().len(), 600);
        assert_eq!(got.extra.get("serial").map(String::as_str), Some("77"));
        assert!(!got.extra.contains_key("blank"));
        assert!(b.put(&key, card("bad id", "x", 1)).is_err());
        assert!(b.put(&key, card("bf-9", " ", 1)).is_err());
        assert_eq!(Card::bitrefill_id("ab/c d-1_2"), "bf-abcd-1_2");
        assert!(Card::manual_id().starts_with("m-"));
    }
}

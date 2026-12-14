//! Point of sale: the till's settings (on or off, its currency, the items
//! for sale, and which account each kind of payment goes to).
//!
//! They're shared by linked devices, but not through the backup's `config`:
//! they ride among `layouts` (see `backup::POS`), which every version copies
//! along untouched, so a linked device on an older version can't drop them.
//! Sales themselves are ordinary payments into the chosen accounts.

use serde::{Deserialize, Serialize};
use sessions_core::{AccountId, Error, Result};
use tauri::State;

use crate::config::{AccountSpec, Config};
use crate::state::AppState;

/// Items a till can hold.
pub const MAX_ITEMS: usize = 100;
/// An item's name, in characters.
pub const MAX_NAME: usize = 40;
/// The highest price, in cents (or the currency's smallest unit): 1,000,000.00.
pub const MAX_PRICE: u64 = 100_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PosSettings {
    /// The point of sale is turned on (its button and module do something).
    #[serde(default)]
    pub enabled: bool,
    /// ISO code, `CAD`. Empty: the wallet's own currency.
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub items: Vec<PosItem>,
    #[serde(default = "PosRail::on")]
    pub lightning: PosRail,
    #[serde(default = "PosRail::on")]
    pub onchain: PosRail,
}

impl Default for PosSettings {
    fn default() -> Self {
        PosSettings {
            enabled: false,
            currency: String::new(),
            items: Vec::new(),
            lightning: PosRail::on(),
            onchain: PosRail::on(),
        }
    }
}

/// Something for sale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PosItem {
    /// Named `id` so linked devices merge the list item by item.
    pub id: String,
    pub name: String,
    /// In cents (the currency's smallest unit).
    pub price: u64,
    /// One of [`COLORS`], or none: the till then tints it by its place.
    /// Left out of the saved form when unset, so an item without one reads
    /// and writes exactly as it did before colours (0.1.91).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// The colours an item can be given.
pub const COLORS: [&str; 6] = ["orange", "amber", "blue", "green", "violet", "grey"];

/// One way to pay: whether it's offered, and the account it goes to
/// (`None`: Spending for Lightning; nothing chosen yet for on-chain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PosRail {
    pub on: bool,
    #[serde(default)]
    pub account: Option<AccountId>,
}

impl PosRail {
    fn on() -> Self {
        PosRail {
            on: true,
            account: None,
        }
    }
}

fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid("That item can't be saved".into()))
    }
}

impl PosSettings {
    /// Tidied and checked against the wallet's accounts. `private`: the
    /// private accounts, which never take sales (they'd show up in the
    /// wallet's activity and labels).
    pub fn checked(mut self, config: &Config, private: &[AccountId]) -> Result<Self> {
        let currency = self.currency.trim().to_ascii_uppercase();
        if !(currency.is_empty()
            || (currency.len() == 3 && currency.chars().all(|c| c.is_ascii_uppercase())))
        {
            return Err(Error::Invalid("Choose a currency".into()));
        }
        self.currency = currency;
        if self.items.len() > MAX_ITEMS {
            return Err(Error::Invalid(format!(
                "A till holds up to {MAX_ITEMS} items"
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for item in &mut self.items {
            check_id(&item.id)?;
            if !seen.insert(item.id.clone()) {
                return Err(Error::Invalid("Two items have the same id".into()));
            }
            let name = item.name.trim().to_string();
            if !(1..=MAX_NAME).contains(&name.chars().count()) {
                return Err(Error::Invalid(format!(
                    "Give each item a name of 1 to {MAX_NAME} characters"
                )));
            }
            item.name = name;
            if item.price == 0 || item.price > MAX_PRICE {
                return Err(Error::Invalid(format!("“{}” needs a price", item.name)));
            }
            if let Some(color) = &item.color {
                if !COLORS.contains(&color.as_str()) {
                    return Err(Error::Invalid(format!(
                        "“{}” has a colour the till doesn't know",
                        item.name
                    )));
                }
            }
        }
        let find = |id: &AccountId| {
            config
                .accounts
                .iter()
                .find(|a| a.id() == id && !private.contains(id))
        };
        if let Some(id) = &self.lightning.account {
            match find(id) {
                Some(AccountSpec::Spending { .. }) | Some(AccountSpec::Ecash { .. }) => {}
                _ => {
                    return Err(Error::Invalid(
                        "Lightning payments can go to Spending or an ecash wallet".into(),
                    ))
                }
            }
        }
        if let Some(id) = &self.onchain.account {
            match find(id) {
                Some(AccountSpec::Spending { .. }) | Some(AccountSpec::Ecash { .. }) | None => {
                    return Err(Error::Invalid(
                        "On-chain payments go to an on-chain wallet".into(),
                    ))
                }
                Some(_) => {}
            }
        }
        Ok(self)
    }
}

#[tauri::command]
pub async fn pos_settings(state: State<'_, AppState>) -> Result<PosSettings> {
    let guard = state.inner.lock().await;
    Ok(guard.as_ref().ok_or(Error::Locked)?.config.pos.clone())
}

#[tauri::command]
pub async fn save_pos_settings(
    state: State<'_, AppState>,
    settings: PosSettings,
) -> Result<PosSettings> {
    save(&state, settings).await
}

pub(crate) async fn save(state: &AppState, settings: PosSettings) -> Result<PosSettings> {
    let private = state.private_ids().await;
    let mut guard = state.inner.lock().await;
    let u = guard.as_mut().ok_or(Error::Locked)?;
    let settings = settings.checked(&u.config, &private)?;
    if u.config.pos != settings {
        u.config.pos = settings.clone();
        state.save_config(&u.config)?;
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::keystore::Seed;

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn item(id: &str, name: &str, price: u64) -> PosItem {
        PosItem {
            id: id.into(),
            name: name.into(),
            price,
            color: None,
        }
    }

    /// An item saved before colours reads as it did and writes back the
    /// same bytes; a coloured one keeps its colour; only the six are taken.
    #[test]
    fn item_colours_are_optional_and_checked() {
        let old = serde_json::json!({ "id": "coffee", "name": "Coffee", "price": 450 });
        let read: PosItem = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(read, item("coffee", "Coffee", 450));
        assert_eq!(serde_json::to_value(&read).unwrap(), old);

        let green = PosItem {
            color: Some("green".into()),
            ..item("tea", "Tea", 300)
        };
        let v = serde_json::to_value(&green).unwrap();
        assert_eq!(v["color"], "green");
        assert_eq!(serde_json::from_value::<PosItem>(v).unwrap(), green);
        // `null` (what the screen sends for "no colour") is none.
        let null = serde_json::json!({ "id": "tea", "name": "Tea", "price": 300, "color": null });
        assert_eq!(serde_json::from_value::<PosItem>(null).unwrap().color, None);

        let config = Config::new(sessions_core::Network::Bitcoin);
        let with = |c: &str| PosSettings {
            items: vec![PosItem {
                color: Some(c.into()),
                ..item("tea", "Tea", 300)
            }],
            ..PosSettings::default()
        };
        for c in COLORS {
            assert!(with(c).checked(&config, &[]).is_ok(), "{c}");
        }
        for c in ["", "Green", "pink", "#ff0000", "url(x)"] {
            assert!(with(c).checked(&config, &[]).is_err(), "{c:?}");
        }
    }

    #[test]
    fn older_configs_and_snapshots_read_as_off() {
        let s: PosSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(s, PosSettings::default());
        assert!(!s.enabled && s.lightning.on && s.onchain.on);
        let v = serde_json::to_value(PosSettings::default()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "enabled": false, "currency": "", "items": [],
                "lightning": { "on": true, "account": null },
                "onchain": { "on": true, "account": null }
            })
        );
    }

    /// Leaving the till asks for the passcode with the wallet still open:
    /// `unlock` then only checks it, and the wallet stays as it was.
    #[tokio::test]
    async fn leaving_the_till_checks_the_passcode_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(dir.path().to_path_buf(), None);
        s.create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();
        assert!(crate::commands::unlock_passcode(&s, "654321")
            .await
            .is_err());
        assert!(
            s.inner.lock().await.is_some(),
            "a wrong passcode doesn't lock the wallet"
        );
        crate::commands::unlock_passcode(&s, "123456")
            .await
            .unwrap();
        assert!(s.inner.lock().await.is_some());
    }

    #[tokio::test]
    async fn settings_are_checked_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(dir.path().to_path_buf(), None);
        s.create(Seed::from_phrase(ABANDON).unwrap(), "123456")
            .await
            .unwrap();

        let mut want = PosSettings {
            enabled: true,
            currency: " cad ".into(),
            items: vec![
                item("coffee", "  Coffee ", 450),
                item("loaf", "Sourdough loaf", 900),
            ],
            lightning: PosRail {
                on: true,
                account: Some("spending".into()),
            },
            onchain: PosRail {
                on: false,
                account: None,
            },
        };
        let saved = save(&s, want.clone()).await.unwrap();
        assert_eq!(saved.currency, "CAD");
        assert_eq!(saved.items[0].name, "Coffee");
        {
            let g = s.inner.lock().await;
            assert_eq!(g.as_ref().unwrap().config.pos, saved);
        }

        // Bad input is refused and nothing changes.
        let bad = |f: &dyn Fn(&mut PosSettings)| {
            let mut x = saved.clone();
            f(&mut x);
            x
        };
        for x in [
            bad(&|x| x.currency = "Dollars".into()),
            bad(&|x| x.items[0].price = 0),
            bad(&|x| x.items[0].price = MAX_PRICE + 1),
            bad(&|x| x.items[0].name = "   ".into()),
            bad(&|x| x.items[0].name = "x".repeat(MAX_NAME + 1)),
            bad(&|x| x.items[1].id = "coffee".into()),
            bad(&|x| x.items[0].id = "../coffee".into()),
            bad(&|x| {
                x.items = (0..=MAX_ITEMS)
                    .map(|i| item(&format!("i{i}"), "Thing", 100))
                    .collect()
            }),
            bad(&|x| x.lightning.account = Some("no-such-account".into())),
            // On-chain sales don't go to Spending (its deposits wait for confirmations).
            bad(&|x| x.onchain.account = Some("spending".into())),
        ] {
            assert!(save(&s, x).await.is_err());
        }
        let g = s.inner.lock().await;
        assert_eq!(g.as_ref().unwrap().config.pos, saved);
        drop(g);

        // Empty currency: the wallet's own.
        want.currency = String::new();
        assert_eq!(save(&s, want).await.unwrap().currency, "");
    }
}

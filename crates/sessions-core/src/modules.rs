//! The user's home-screen layout: which modules are installed and in what order.
//!
//! The module catalogue (names, icons, descriptions) lives in the UI; the core
//! only persists the layout so it follows the wallet across devices via the
//! encrypted backup.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModule {
    /// Stable catalogue id, e.g. `"balance"`, `"lightning"`, `"multisig"`.
    pub id: String,
    /// `"small" | "medium" | "large"` – the tile size on the home grid.
    pub size: String,
    /// Free-form per-module settings (selected account, chart range…).
    #[serde(default)]
    pub config: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    pub version: u32,
    /// Shows advanced detail (fees, UTXOs, descriptors) everywhere.
    pub advanced: bool,
    pub modules: Vec<InstalledModule>,
    /// Default for on-chain sends; can be changed on each send.
    #[serde(default)]
    pub spend_style: crate::SpendStyle,
}

impl Default for Layout {
    /// The "dead simple" starting point: balance, the Spending (Lightning)
    /// wallet, pay/receive, activity. For new wallets only: an existing
    /// wallet's layout is whatever it has saved.
    fn default() -> Self {
        let m = |id: &str, size: &str| InstalledModule {
            id: id.into(),
            size: size.into(),
            config: serde_json::Value::Null,
        };
        Layout {
            version: 1,
            advanced: false,
            spend_style: crate::SpendStyle::Efficient,
            modules: vec![
                m("balance", "large"),
                m("spending", "medium"),
                m("pay-receive", "medium"),
                m("activity", "large"),
            ],
        }
    }
}

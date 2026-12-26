//! The coordinators, as RoboSats' own app lists them (its `federation.json`
//! at v0.8.9, December 2026). Each runs its own server and Lightning node,
//! sets its own limits, and is who decides a dispute on its trades. The list
//! is fixed in the app: a coordinator that joins later isn't seen, and one
//! that leaves simply stops answering.

use crate::api::{Info, Limit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coordinator {
    /// The short name every signed action carries.
    pub alias: &'static str,
    pub name: &'static str,
    pub onion: &'static str,
    /// The day it joined (year-month-day): the list is in this order.
    pub established: &'static str,
}

/// Longest-standing first.
pub const COORDINATORS: [Coordinator; 5] = [
    Coordinator { alias: "temple", name: "Temple of Sats", onion: "ngdk7ocdzmz5kzsysa3om6du7ycj2evxp2f2olfkyq37htx3gllwp2yd.onion", established: "2023-12-02" },
    Coordinator { alias: "lake", name: "TheBigLake", onion: "4t4jxmivv6uqej6xzx2jx3fxh75gtt65v3szjoqmc4ugdlhipzdat6yd.onion", established: "2023-12-30" },
    Coordinator { alias: "bazaar", name: "LibreBazaar", onion: "librebazovfmmkyi2jekraxsuso3mh622avuuzqpejixdl5dhuhb4tid.onion", established: "2025-05-20" },
    Coordinator { alias: "freeport", name: "FreePort", onion: "2enoseg66hme76khjjn2qvrhipnzwgwa44mewgrdphrxbhzcxd2vdiqd.onion", established: "2026-08-28" },
    Coordinator { alias: "ammanaya", name: "Ammanaya", onion: "ammannjgzybw4qm2odmci7xgolh5grzijidacjxose5tthm375dcopad.onion", established: "2026-08-28" },
];

impl Coordinator {
    pub fn base(&self) -> String {
        format!("http://{}", self.onion)
    }
}

pub fn by_alias(alias: &str) -> Option<&'static Coordinator> {
    COORDINATORS.iter().find(|c| c.alias == alias)
}

/// `http://<56 letters>.onion`, nothing after it.
pub fn is_onion_base(base: &str) -> bool {
    base.strip_prefix("http://")
        .and_then(|h| h.strip_suffix(".onion"))
        .is_some_and(|name| name.len() == 56 && name.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)))
}

/// RoboSats' currency numbers.
pub const CURRENCIES: [(u64, &str); 78] = [
    (1, "USD"), (2, "EUR"), (3, "JPY"), (4, "GBP"), (5, "AUD"), (6, "CAD"), (7, "CHF"), (8, "CNY"), (9, "HKD"), (10, "NZD"), (11, "SEK"), (12, "KRW"), (13, "SGD"),
    (14, "NOK"), (15, "MXN"), (16, "BYN"), (17, "RUB"), (18, "ZAR"), (19, "TRY"), (20, "BRL"), (21, "CLP"), (22, "CZK"), (23, "DKK"), (24, "HRK"), (25, "HUF"),
    (26, "INR"), (27, "ISK"), (28, "PLN"), (29, "RON"), (30, "ARS"), (31, "VES"), (32, "COP"), (33, "PEN"), (34, "UYU"), (35, "PYG"), (36, "BOB"), (37, "IDR"),
    (38, "ANG"), (39, "CRC"), (40, "CUP"), (41, "DOP"), (42, "GHS"), (43, "GTQ"), (44, "ILS"), (45, "JMD"), (46, "KES"), (47, "KZT"), (48, "MYR"), (49, "NAD"),
    (50, "NGN"), (51, "AZN"), (52, "PAB"), (53, "PHP"), (54, "PKR"), (55, "QAR"), (56, "SAR"), (57, "THB"), (58, "TTD"), (59, "VND"), (60, "XOF"), (61, "TWD"),
    (62, "TZS"), (63, "XAF"), (64, "UAH"), (65, "EGP"), (66, "LKR"), (67, "MAD"), (68, "AED"), (69, "TND"), (70, "ETB"), (71, "GEL"), (72, "UGX"), (73, "RSD"),
    (74, "IRT"), (75, "BDT"), (76, "ALL"), (77, "DZD"), (78, "UZS"),
];

pub fn currency_code(id: u64) -> Option<&'static str> {
    CURRENCIES.iter().find(|c| c.0 == id).map(|c| c.1)
}

pub fn currency_id(code: &str) -> Option<u64> {
    CURRENCIES.iter().find(|c| c.1.eq_ignore_ascii_case(code)).map(|c| c.0)
}

/// Would this coordinator take an offer of `low` to `high` in a currency?
/// Its limits are in that currency; its order sizes are in sats.
pub fn takes(limit: Option<&Limit>, info: &Info, low: f64, high: f64) -> bool {
    let Some(l) = limit else { return false };
    if !(low > 0.0 && high >= low && l.price > 0.0) || low < l.min_amount || high > l.max_amount {
        return false;
    }
    let sats = |fiat: f64| (fiat / l.price * 100_000_000.0) as u64;
    (info.min_order_size == 0 || sats(low) >= info.min_order_size) && (info.max_order_size == 0 || sats(high) <= info.max_order_size)
}

/// What a buyer's payout invoice must be for: the amount the coordinator
/// gives, less the allowance it keeps to route the payment (parts per million).
pub fn payout_sats(invoice_amount: u64, routing_budget_ppm: u64) -> u64 {
    let budget = invoice_amount as f64 * (routing_budget_ppm as f64 / 1_000_000.0);
    (invoice_amount as f64 - budget) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_onion_addresses_longest_standing_first() {
        assert!(COORDINATORS.iter().all(|c| is_onion_base(&c.base())));
        assert!(COORDINATORS.windows(2).all(|w| w[0].established <= w[1].established));
        assert_eq!(by_alias("lake").unwrap().name, "TheBigLake");
        for bad in ["https://unsafe.templeofsats.org", "http://example.com", "http://short.onion", "http://ngdk7ocdzmz5kzsysa3om6du7ycj2evxp2f2olfkyq37htx3gllwp2yd.onion/x"] {
            assert!(!is_onion_base(bad), "{bad}");
        }
    }

    #[test]
    fn currencies_go_both_ways() {
        assert_eq!(currency_id("cad"), Some(6));
        assert_eq!(currency_code(1), Some("USD"));
        assert_eq!(currency_id("XYZ"), None);
    }

    #[test]
    fn an_offer_fits_a_coordinator_by_its_currency_and_its_sizes() {
        let cad = Limit { code: "CAD".into(), price: 140_000.0, min_amount: 28.0, max_amount: 700.0 };
        let info = Info { min_order_size: 20_000, max_order_size: 500_000, ..Info::default() };
        assert!(takes(Some(&cad), &info, 100.0, 400.0));
        assert!(!takes(None, &info, 100.0, 400.0));
        assert!(!takes(Some(&cad), &info, 10.0, 400.0));
        assert!(!takes(Some(&cad), &info, 100.0, 900.0));
        assert!(!takes(Some(&cad), &info, 400.0, 100.0));
        // Within the currency's limits but over the coordinator's size in sats.
        let small = Info { min_order_size: 20_000, max_order_size: 250_000, ..Info::default() };
        assert!(!takes(Some(&cad), &small, 100.0, 400.0));
    }

    #[test]
    fn the_payout_invoice_is_less_the_routing_allowance_as_the_coordinator_counts_it() {
        assert_eq!(payout_sats(141_000, 1000), 140_859);
        assert_eq!(payout_sats(141_000, 0), 141_000);
        assert_eq!(payout_sats(99_999, 1000), 99_899);
    }
}

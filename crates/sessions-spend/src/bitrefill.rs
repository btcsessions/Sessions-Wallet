//! Bitrefill's tools, and what their answers mean.
//!
//! Checked against the live server (December 2026): `search-products` and
//! `get-product-details`, whose answers are in `tests/fixtures`.
//!
//! **Not** checked live, because it takes a real purchase or a signed-in
//! account: `buy-products`, `get-invoice-by-id` and `list-invoices`. Their
//! field names here come from Bitrefill's guide and tool descriptions, and
//! each is read tolerantly (several spellings, any nesting under
//! `response`). The Lightning invoice is found by what it looks like, not
//! by a field name. `mcp::shape` exists so a real answer can be compared
//! with this without showing a code.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cards::Card;
use crate::mcp::Answer;
use crate::{Result, SpendError};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    pub id: String,
    pub name: String,
    pub currency: String,
    pub in_stock: bool,
    pub categories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Search {
    pub products: Vec<Product>,
    pub categories: Vec<Category>,
    pub found: u64,
    pub page: u64,
    pub per_page: u64,
}

/// What `search-products` is asked.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchQuery {
    #[serde(default)]
    pub query: String,
    /// Two-letter country, e.g. `CA`.
    pub country: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub page: Option<u64>,
}

pub const PER_PAGE: u64 = 40;

impl SearchQuery {
    pub fn arguments(&self) -> Result<Value> {
        let country = self.country.trim().to_uppercase();
        if country.len() != 2 || !country.chars().all(|c| c.is_ascii_uppercase()) {
            return Err(SpendError::Invalid("Pick a country".into()));
        }
        let query = self.query.trim();
        let mut args = json!({
            "query": if query.is_empty() { "*" } else { query },
            // Required by the tool; it's context for them, not a filter.
            "intent": "buying a gift card",
            "country": country,
            "product_type": "giftcard",
            "per_page": PER_PAGE,
            "page": self.page.unwrap_or(1).max(1),
        });
        if let Some(c) = self.category.as_deref().filter(|c| !c.is_empty()) {
            args["category"] = Value::String(c.to_string());
        }
        Ok(args)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    /// What to ask for (`"50"`).
    pub value: String,
    pub currency: String,
    /// What it costs, when prices were asked for in bitcoin.
    pub price_sat: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub id: String,
    pub name: String,
    pub currency: String,
    pub country: String,
    pub in_stock: bool,
    pub subtitle: String,
    pub packages: Vec<Package>,
    /// Any amount in a range can be bought, not just the packages.
    pub range: Option<Range>,
    /// How the card is used, as plain text.
    pub instructions: String,
    pub terms: String,
    /// Can it be paid over Lightning, and bought without naming a recipient?
    pub buyable: bool,
    /// Why not, when it can't.
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Purchase {
    pub invoice_id: String,
    /// The Lightning invoice to pay.
    pub bolt11: String,
    /// Minutes until the price lock runs out.
    pub expires_in_min: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Progress {
    /// Not paid yet (or the payment hasn't been seen).
    Waiting,
    /// Paid; the card isn't out yet.
    Paid,
    /// Every card is delivered.
    Delivered,
    /// On hold for review by Bitrefill.
    OnHold,
    /// It didn't go through: Bitrefill support has to sort it out.
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Invoice {
    pub id: String,
    pub progress: Progress,
    /// `invoice_status` / `orders_delivery_status` as sent.
    pub status: String,
    pub cards: Vec<Card>,
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The first of `paths` (dotted) that holds text or a number.
fn pick(v: &Value, paths: &[&str]) -> Option<String> {
    paths.iter().find_map(|path| {
        let mut at = v;
        for part in path.split('.') {
            at = at.get(part)?;
        }
        text(at)
    })
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(text).collect())
        .unwrap_or_default()
}

/// Answers sometimes arrive wrapped in `response`.
fn unwrap(v: &Value) -> &Value {
    v.get("response").filter(|r| r.is_object() || r.is_array()).unwrap_or(v)
}

pub fn read_search(answer: &Answer) -> Search {
    let v = unwrap(&answer.value);
    let products = v
        .get("products")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    Some(Product {
                        id: pick(p, &["slug", "_id", "id"])?,
                        name: pick(p, &["name"])?,
                        currency: pick(p, &["currency"]).unwrap_or_default(),
                        in_stock: p.get("in_stock").and_then(Value::as_bool).unwrap_or(true),
                        categories: strings(p.get("categories")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let categories = v
        .get("categories")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|c| {
                    Some(Category {
                        id: pick(c, &["value"])?,
                        count: c.get("count").and_then(Value::as_u64).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    Search {
        products,
        categories,
        found: n("found").unwrap_or(0),
        page: n("page").unwrap_or(1),
        per_page: n("per_page").unwrap_or(PER_PAGE),
    }
}

/// `"0.00125720"` BTC as sats, without going through floating point.
pub fn btc_to_sat(amount: &str) -> Option<u64> {
    let (whole, frac) = amount.trim().split_once('.').unwrap_or((amount.trim(), ""));
    if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut frac: String = frac.chars().take(8).collect();
    while frac.len() < 8 {
        frac.push('0');
    }
    whole.parse::<u64>().ok()?.checked_mul(100_000_000)?.checked_add(frac.parse().ok()?)
}

pub fn read_details(answer: &Answer) -> Result<Details> {
    let v = unwrap(&answer.value);
    let id = pick(v, &["id", "slug", "_id"]).ok_or_else(|| SpendError::Unreadable("product".into()))?;
    let currency = pick(v, &["currency"]).unwrap_or_default();
    let packages: Vec<Package> = v
        .get("packages")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    let price_sat = match pick(p, &["payment_currency"]).as_deref() {
                        Some("BTC") | Some("XBT") => pick(p, &["payment_price"]).and_then(|a| btc_to_sat(&a)),
                        _ => None,
                    };
                    Some(Package {
                        value: pick(p, &["package_value", "value"])?,
                        currency: pick(p, &["package_currency"]).unwrap_or_else(|| currency.clone()),
                        price_sat,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let range = v.get("range").and_then(|r| {
        let n = |k: &str| r.get(k).and_then(Value::as_f64);
        let (min, max) = (n("min")?, n("max")?);
        (min > 0.0 && max >= min).then(|| Range { min, max, step: n("step").filter(|s| *s > 0.0).unwrap_or(1.0) })
    });
    let in_stock = v.get("in_stock").and_then(Value::as_bool).unwrap_or(true);
    let lightning = strings(v.pointer("/payment_methods/address_based")).iter().any(|m| m == "lightning");
    let recipient = pick(v, &["recipient_type"]).unwrap_or_else(|| "none".into());
    let blocked = if !in_stock {
        Some("Out of stock right now. Try again later.".to_string())
    } else if !lightning {
        Some("This one can't be paid over Lightning.".to_string())
    } else if recipient != "none" {
        Some("This one needs details this wallet doesn't ask for yet (a phone number or an account). Buy it on bitrefill.com.".to_string())
    } else if v.get("prepayment").is_some_and(|p| !p.is_null()) {
        Some("Bill payments aren't supported in the wallet yet. Use bitrefill.com.".to_string())
    } else if packages.is_empty() && range.is_none() {
        Some("No amounts are on offer for this one right now.".to_string())
    } else {
        None
    };
    Ok(Details {
        name: pick(v, &["name"]).unwrap_or_else(|| id.clone()),
        id,
        currency,
        country: pick(v, &["country_code", "country"]).unwrap_or_default(),
        in_stock,
        subtitle: plain_text(&pick(v, &["subtitles", "subtitle"]).unwrap_or_default()),
        packages,
        range,
        instructions: plain_text(&pick(v, &["instructions"]).unwrap_or_default()),
        terms: plain_text(&pick(v, &["termsConditions", "terms_conditions", "terms"]).unwrap_or_default()),
        buyable: blocked.is_none(),
        blocked,
    })
}

/// Is `value` an amount this product sells?
pub fn check_amount(details: &Details, value: &str) -> Result<()> {
    if details.packages.iter().any(|p| p.value == value) {
        return Ok(());
    }
    let bad = || SpendError::Invalid("That amount isn't available for this card".into());
    let (range, amount) = (details.range.as_ref().ok_or_else(bad)?, value.parse::<f64>().map_err(|_| bad())?);
    if !amount.is_finite() || amount < range.min || amount > range.max {
        return Err(SpendError::Invalid(format!(
            "Pick an amount from {} to {} {}",
            range.min, range.max, details.currency
        )));
    }
    // Whole steps only (to a hair, since steps like 0.01 aren't exact).
    let steps = (amount - range.min) / range.step;
    if (steps - steps.round()).abs() > 1e-6 {
        return Err(bad());
    }
    Ok(())
}

/// What `buy-products` is asked for one card, paid over Lightning.
pub fn buy_arguments(product_id: &str, value: &str) -> Value {
    json!({
        "cart_items": [{ "product_id": product_id, "package_value": value }],
        "payment_method": "lightning",
        // The invoice itself, not a link to Bitrefill's checkout page.
        "return_payment_link": false,
    })
}

/// A BOLT11 mainnet invoice anywhere in `v` (it's the only thing shaped
/// like one: `lnbc`, an amount, then bech32 text).
fn find_bolt11(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => bolt11_in(s),
        Value::Array(a) => a.iter().find_map(find_bolt11),
        Value::Object(o) => o.values().find_map(find_bolt11),
        _ => None,
    }
}

fn bolt11_in(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("lnbc") {
        let start = from + i;
        let candidate: String = lower[start..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        // Real invoices run to hundreds of characters; "lnbc" in prose doesn't.
        if candidate.len() >= 100 && candidate[4..].contains('1') {
            return Some(candidate);
        }
        from = start + 4;
    }
    None
}

pub fn read_purchase(answer: &Answer) -> Result<Purchase> {
    let v = unwrap(&answer.value);
    let invoice_id = pick(v, &["invoice_id", "invoice.id", "id"]).ok_or_else(|| SpendError::Unreadable("order number".into()))?;
    let bolt11 = find_bolt11(v)
        .or_else(|| bolt11_in(&answer.text))
        .ok_or_else(|| SpendError::Unreadable("Lightning invoice".into()))?;
    Ok(Purchase {
        invoice_id,
        bolt11,
        expires_in_min: v.get("expiration_minutes").and_then(Value::as_u64).unwrap_or(15).clamp(1, 24 * 60),
    })
}

/// One order as a card, if it has anything to redeem.
fn card_from_order(order: &Value, invoice_id: &str, now: u64) -> Option<Card> {
    let order_id = pick(order, &["id", "order_id", "_id"])?;
    let info = order.get("redemption_info").or_else(|| order.get("redemptionInfo"));
    let field = |paths: &[&str]| info.and_then(|i| pick(i, paths));
    let code = field(&["code", "pin_code", "voucher"]);
    let pin = field(&["pin"]);
    let link = field(&["link", "url", "redeem_url"]).or_else(|| pick(order, &["access_link"]));
    if code.is_none() && pin.is_none() && link.is_none() {
        return None;
    }
    let mut extra = BTreeMap::new();
    let extras = info.and_then(|i| i.get("extraFields").or_else(|| i.get("extra_fields")));
    if let Some(Value::Object(fields)) = extras {
        for (k, v) in fields {
            if let Some(v) = text(v) {
                extra.insert(k.clone(), v);
            }
        }
    }
    // Anything else in the redemption block that's plain text (a barcode
    // number, an expiry date): kept, so a later version can use it.
    if let Some(Value::Object(fields)) = info {
        for (k, v) in fields {
            let known = ["code", "pin", "link", "url", "instructions", "extraFields", "extra_fields"];
            if !known.contains(&k.as_str()) {
                if let Some(v) = text(v) {
                    extra.entry(k.clone()).or_insert(v);
                }
            }
        }
    }
    let name = pick(order, &["product.name", "product_name", "name", "product.id", "product_id", "slug"])?;
    Some(
        Card {
            id: Card::bitrefill_id(&order_id),
            source: "bitrefill".into(),
            order_id: Some(order_id),
            invoice_id: Some(invoice_id.to_string()).filter(|i| !i.is_empty()),
            product_id: pick(order, &["product.id", "product.slug", "product._id", "product_id", "slug"]),
            name,
            value: pick(order, &["package_value", "value", "product.value", "amount", "product.package_value"]),
            currency: pick(order, &["currency", "package_currency", "product.currency", "value_currency"]),
            code,
            pin,
            link,
            instructions: field(&["instructions"]).map(|t| plain_text(&t)),
            extra,
            added_at: pick(order, &["created_time", "created_at", "createdTime", "delivered_time"])
                .and_then(|t| unix_from_iso(&t))
                .unwrap_or(now),
            archived: ["is_archived", "archived"].iter().any(|k| order.get(*k).and_then(Value::as_bool) == Some(true)),
            archive_unsent: false,
            deleted: false,
        }
        .tidy(),
    )
}

pub fn read_invoice(value: &Value, now: u64) -> Result<Invoice> {
    let v = unwrap(value);
    let id = pick(v, &["invoice_id", "id", "_id"]).unwrap_or_default();
    let invoice_status = pick(v, &["invoice_status", "status"]).unwrap_or_default();
    let delivery = pick(v, &["orders_delivery_status"]).unwrap_or_default();
    let orders: Vec<&Value> = v.get("orders").and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    let cards: Vec<Card> = orders.iter().filter_map(|o| card_from_order(o, &id, now)).collect();
    let all_delivered = delivery == "all_delivered"
        || (delivery.is_empty() && !orders.is_empty() && orders.iter().all(|o| pick(o, &["status"]).as_deref() == Some("delivered")));
    let progress = match (invoice_status.as_str(), delivery.as_str()) {
        ("denied" | "payment_error", _) | (_, "all_error" | "partial_delivery") => Progress::Failed,
        ("blocked", _) => Progress::OnHold,
        _ if all_delivered && !cards.is_empty() => Progress::Delivered,
        ("complete" | "payment_detected" | "payment_confirmed" | "pending", _) => Progress::Paid,
        ("unpaid" | "", _) => Progress::Waiting,
        _ => Progress::Waiting,
    };
    if invoice_status.is_empty() && orders.is_empty() {
        return Err(SpendError::Unreadable("order status".into()));
    }
    Ok(Invoice {
        id,
        progress,
        status: [invoice_status, delivery].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" / "),
        cards,
    })
}

/// The most invoices asked for at once when Bitrefill doesn't say (the
/// limit it enforced in December 2026).
pub const LIST_LIMIT: u64 = 20;

type Properties = serde_json::Map<String, Value>;

/// What `list-invoices` is asked for page `page` (from 1) of the paid
/// orders, newest first. `takes` is what the tool says it accepts, when
/// known: the page size is its own maximum, and nothing it doesn't name is
/// sent. `None`: there is no such page to ask for (the tool can't page).
pub fn list_arguments(takes: Option<&Properties>, page: u64) -> Option<(Value, u64)> {
    let page = page.max(1);
    let limit = takes
        .and_then(|t| t.get("limit"))
        .and_then(|l| l.get("maximum"))
        .and_then(Value::as_u64)
        .unwrap_or(LIST_LIMIT)
        .clamp(1, 50);
    let has = |name: &str| takes.is_none_or(|t| t.contains_key(name));
    let mut args = serde_json::Map::new();
    if has("limit") {
        args.insert("limit".into(), json!(limit));
    }
    if has("include_orders") {
        args.insert("include_orders".into(), json!(true));
    }
    if page > 1 {
        // Only a way of paging the tool itself names is used.
        let takes = takes?;
        if takes.contains_key("page") {
            args.insert("page".into(), json!(page));
        } else {
            let skip = ["start", "offset", "skip"].into_iter().find(|k| takes.contains_key(*k))?;
            args.insert(skip.into(), json!((page - 1) * limit));
        }
    }
    Some((Value::Object(args), limit))
}

/// A card found in the account, with what Bitrefill says about it being
/// archived there (`None`: it didn't say).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub card: Card,
    pub archived: Option<bool>,
}

/// A `list-invoices` answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InvoiceList {
    /// How many invoices the answer held.
    pub invoices: usize,
    pub cards: Vec<Found>,
    /// Invoices that came without their orders: each has to be asked for.
    pub without_orders: Vec<String>,
}

fn archived_flag(order: &Value) -> Option<bool> {
    ["is_archived", "archived"].iter().find_map(|k| order.get(*k).and_then(Value::as_bool))
}

/// The cards in one invoice (as `get-invoice-by-id` gives it).
pub fn read_invoice_cards(value: &Value, now: u64) -> Vec<Found> {
    let v = unwrap(value);
    let id = pick(v, &["invoice_id", "id", "_id"]).unwrap_or_default();
    let mut cards = Vec::new();
    collect_cards(v, &id, now, &mut cards);
    cards
}

fn collect_cards(invoice: &Value, id: &str, now: u64, cards: &mut Vec<Found>) {
    let orders = invoice.get("orders").and_then(Value::as_array);
    for order in orders.map(Vec::as_slice).unwrap_or_default() {
        // Only what was actually delivered.
        let delivered = pick(order, &["status"]).is_none_or(|s| s == "delivered");
        if let Some(card) = card_from_order(order, id, now).filter(|_| delivered) {
            if !cards.iter().any(|c: &Found| c.card.id == card.id) {
                cards.push(Found { card, archived: archived_flag(order) });
            }
        }
    }
}

/// The cards in a `list-invoices` answer, whatever the list is called.
pub fn read_invoices(value: &Value, now: u64) -> InvoiceList {
    let v = unwrap(value);
    let list = match v {
        Value::Array(a) => Some(a),
        Value::Object(o) => ["invoices", "data", "items", "results", "history"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_array))
            .or_else(|| {
                o.values()
                    .filter_map(Value::as_array)
                    .find(|a| a.first().is_some_and(|f| f.get("orders").is_some() || f.get("invoice_status").is_some()))
            }),
        _ => None,
    };
    let mut out = InvoiceList::default();
    for invoice in list.map(Vec::as_slice).unwrap_or_default() {
        out.invoices += 1;
        let id = pick(invoice, &["invoice_id", "id", "_id"]).unwrap_or_default();
        if invoice.get("orders").and_then(Value::as_array).is_none() {
            if !id.is_empty() && !out.without_orders.contains(&id) {
                out.without_orders.push(id);
            }
            continue;
        }
        collect_cards(invoice, &id, now, &mut out.cards);
    }
    out
}

/// Bitrefill's own id for an order, which `update-order` wants: 24 hex
/// characters. (An invoice's id is a different thing and won't do.)
pub fn order_id_ok(id: &str) -> bool {
    id.len() == 24 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// What `update-order` is asked to archive an order, or bring it back.
pub fn archive_arguments(order_id: &str, archived: bool) -> Value {
    json!({ "order_id": order_id, "is_archived": archived })
}

/// `2025-12-22T17:57:59.658Z` (or a plain number of seconds) as Unix seconds.
fn unix_from_iso(s: &str) -> Option<u64> {
    if let Ok(n) = s.parse::<u64>() {
        // Milliseconds if it's too big to be seconds.
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':').map(|p| p.split('.').next().and_then(|x| x.parse::<i64>().ok()));
    let (h, min, sec) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970-01-01 (civil-from-days, Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + sec).ok()
}

/// Bitrefill's instructions come as HTML; the wallet only ever shows text.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut tag = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let name = tag.trim_start_matches('/').split([' ', '/']).next().unwrap_or("").to_ascii_lowercase();
                let closing = tag.starts_with('/');
                match name.as_str() {
                    "li" if !closing => out.push_str("\n• "),
                    "br" => out.push('\n'),
                    "p" | "div" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" => out.push('\n'),
                    _ => {}
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'");
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty() && *l != "•").collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::parse_text;

    fn answer(text: &str) -> Answer {
        Answer { value: parse_text(text), text: text.to_string() }
    }

    #[test]
    fn the_live_catalogue_answer() {
        let s = read_search(&answer(include_str!("../tests/fixtures/search.toon")));
        assert_eq!((s.found, s.page, s.per_page), (259, 1, 6));
        assert_eq!(s.products.len(), 6);
        assert_eq!(
            s.products[0],
            Product {
                id: "amazon_ca-canada".into(),
                name: "Amazon.ca Canada".into(),
                currency: "CAD".into(),
                in_stock: true,
                categories: vec!["online-marketplaces".into()],
            }
        );
        assert_eq!(s.categories[0], Category { id: "food".into(), count: 70 });
        assert_eq!(s.categories.len(), 37);
    }

    #[test]
    fn search_asks_for_gift_cards_in_one_country() {
        let q = SearchQuery { query: "  ".into(), country: "ca".into(), category: Some("groceries".into()), page: None };
        let a = q.arguments().unwrap();
        assert_eq!(a["query"], "*");
        assert_eq!(a["country"], "CA");
        assert_eq!(a["product_type"], "giftcard");
        assert_eq!(a["category"], "groceries");
        assert_eq!(a["page"], 1);
        assert!(a["intent"].as_str().is_some_and(|i| !i.is_empty()));
        let q = SearchQuery { query: "amazon".into(), country: "Canada".into(), ..Default::default() };
        assert!(q.arguments().is_err());
    }

    #[test]
    fn the_live_product_answers() {
        let d = read_details(&answer(include_str!("../tests/fixtures/details-cad.toon"))).unwrap();
        assert_eq!((d.id.as_str(), d.name.as_str(), d.currency.as_str(), d.country.as_str()), ("esso-and-mobil-canada", "Esso and Mobil Canada", "CAD", "CA"));
        assert_eq!(d.packages.len(), 13);
        assert_eq!(d.packages[0], Package { value: "5".into(), currency: "CAD".into(), price_sat: None });
        assert_eq!(d.range, Some(Range { min: 5.0, max: 500.0, step: 0.01 }));
        assert!(d.buyable && d.blocked.is_none());
        assert!(d.instructions.starts_with("How to use your e-card:\n• In store: Print out"));
        assert!(!d.instructions.contains('<') && !d.terms.contains('<'));
        assert_eq!(d.subtitle, "Fuel, car washes & snacks at 2,000+ stations.");

        let d = read_details(&answer(include_str!("../tests/fixtures/details-btc.toon"))).unwrap();
        assert_eq!(d.range, None);
        assert_eq!(d.packages[3], Package { value: "100".into(), currency: "CAD".into(), price_sat: Some(125_720) });
        assert_eq!(d.packages[0].price_sat, Some(1_257_089));
    }

    #[test]
    fn what_cannot_be_bought_here_says_why() {
        let base = "id: x\nname: X\ncurrency: CAD\nin_stock: true\nrecipient_type: none\npackages[1]{package_value,package_currency,payment_price,payment_currency}:\n  \"10\",CAD,\"10\",CAD\npayment_methods:\n  address_based[2]: bitcoin,lightning\n";
        assert!(read_details(&answer(base)).unwrap().buyable);
        let cases = [
            (base.replace("in_stock: true", "in_stock: false"), "stock"),
            (base.replace(",lightning", ",ethereum"), "Lightning"),
            (base.replace("recipient_type: none", "recipient_type: phone_number"), "bitrefill.com"),
            (format!("{base}prepayment:\n  step: 1\n"), "Bill"),
        ];
        for (text, why) in cases {
            let d = read_details(&answer(&text)).unwrap();
            assert!(!d.buyable && d.blocked.as_deref().is_some_and(|b| b.contains(why)), "{why}: {:?}", d.blocked);
        }
        assert!(read_details(&answer("nothing: here")).is_err());
    }

    #[test]
    fn amounts_are_checked_before_asking_for_an_invoice() {
        let d = read_details(&answer(include_str!("../tests/fixtures/details-cad.toon"))).unwrap();
        for ok in ["5", "50", "500", "37.5", "12.34", "5.01"] {
            assert!(check_amount(&d, ok).is_ok(), "{ok}");
        }
        for bad in ["4.99", "500.01", "12.345", "abc", "", "-5", "NaN", "inf"] {
            assert!(check_amount(&d, bad).is_err(), "{bad}");
        }
        // Packages only: nothing in between.
        let d = read_details(&answer(include_str!("../tests/fixtures/details-btc.toon"))).unwrap();
        assert!(check_amount(&d, "100").is_ok());
        assert!(check_amount(&d, "75").is_err());
    }

    #[test]
    fn btc_amounts_become_sats_exactly() {
        assert_eq!(btc_to_sat("0.00125720"), Some(125_720));
        assert_eq!(btc_to_sat("1"), Some(100_000_000));
        assert_eq!(btc_to_sat("0.1"), Some(10_000_000));
        assert_eq!(btc_to_sat("0.000000019"), Some(1));
        assert_eq!(btc_to_sat("21000000.00000000"), Some(2_100_000_000_000_000));
        for bad in ["", "abc", "1e-5", "-1", ".5", "1.2.3"] {
            assert_eq!(btc_to_sat(bad), None, "{bad}");
        }
    }

    const BOLT11: &str = "lnbc20m1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqhp58yjmdan79s6qqdhdzgynm4zwqd5d7xmw5fk98klysy043l2ahrqs9qrsgq7ea976txfraylvgzuxs8kgcw23ezlrszfnh8r6qtfpr6cxga50aj6txm9rxrydzd06dfeawfk6swupvz4erwnyutnjq7x39ymw6j38gp7ynn44";

    #[test]
    fn a_purchase_answer_is_read_wherever_the_invoice_sits() {
        // As Bitrefill's guide describes it.
        let json = format!(r#"{{"response":{{"invoice_id":"6654a2ea-0df7-4f44-bc72-c1c6ad8b7b34","invoice_access_token":"tok","expiration_minutes":15,"payment_info":{{"address":"{BOLT11}","amount":"0.02"}}}},"agent_instructions":"Pay the invoice"}}"#);
        let p = read_purchase(&answer(&json)).unwrap();
        assert_eq!(p.invoice_id, "6654a2ea-0df7-4f44-bc72-c1c6ad8b7b34");
        assert_eq!(p.bolt11, BOLT11);
        assert_eq!(p.expires_in_min, 15);
        // The same in TOON, with the invoice under another name and a prefix.
        let toon = format!("invoice_id: abc-1\npayment_info:\n  lightning_invoice: \"lightning:{}\"\n  amount: 0.02\n", BOLT11.to_uppercase());
        let p = read_purchase(&answer(&toon)).unwrap();
        assert_eq!((p.invoice_id.as_str(), p.bolt11.as_str()), ("abc-1", BOLT11));
        // No invoice in it (say, a payment link came back instead): an error, not a guess.
        let none = r#"{"invoice_id":"abc","payment_link":"https://www.bitrefill.com/checkout/abc#lnbc"}"#;
        assert!(matches!(read_purchase(&answer(none)), Err(SpendError::Unreadable(_))));
        assert!(read_purchase(&answer(&format!("payment: {BOLT11}"))).is_err());
        assert_eq!(buy_arguments("amazon_ca-canada", "50")["cart_items"][0]["package_value"], "50");
        assert_eq!(buy_arguments("x", "5")["return_payment_link"], false);
    }

    #[test]
    fn an_invoice_goes_from_waiting_to_a_card() {
        let unpaid = serde_json::json!({ "invoice_id": "inv-1", "invoice_status": "unpaid", "orders_delivery_status": "not_delivered", "orders": [] });
        assert_eq!(read_invoice(&unpaid, 5).unwrap().progress, Progress::Waiting);
        let paid = serde_json::json!({ "invoice_id": "inv-1", "invoice_status": "payment_confirmed", "orders_delivery_status": "not_delivered",
            "orders": [{ "id": "ord-1", "status": "pending", "product": { "name": "Amazon.ca Canada" } }] });
        let p = read_invoice(&paid, 5).unwrap();
        assert_eq!((p.progress, p.cards.len()), (Progress::Paid, 0));

        let done = serde_json::json!({ "response": { "invoice_id": "inv-1", "invoice_status": "complete", "orders_delivery_status": "all_delivered",
            "orders": [{
                "id": "ord-1", "status": "delivered", "access_link": "https://www.bitrefill.com/order/ord-1#tok",
                "product": { "id": "amazon_ca-canada", "name": "Amazon.ca Canada", "currency": "CAD" }, "package_value": "50",
                "created_time": "2026-12-03T05:30:00.000Z",
                "redemption_info": { "code": "AQ8Z-KXYWPM-77HB", "pin": 4821, "instructions": "<p>Go to <b>amazon.ca/redeem</b></p>", "barcode_number": "9906114733205582",
                    "extraFields": { "serial": "S-123", "expires": "2030-01-01" } },
            }] } });
        let i = read_invoice(&done, 5).unwrap();
        assert_eq!(i.progress, Progress::Delivered);
        let c = &i.cards[0];
        assert_eq!(c.id, "bf-ord-1");
        assert_eq!((c.name.as_str(), c.value.as_deref(), c.currency.as_deref()), ("Amazon.ca Canada", Some("50"), Some("CAD")));
        assert_eq!((c.code.as_deref(), c.pin.as_deref()), (Some("AQ8Z-KXYWPM-77HB"), Some("4821")));
        assert_eq!(c.link.as_deref(), Some("https://www.bitrefill.com/order/ord-1#tok"));
        assert_eq!(c.instructions.as_deref(), Some("Go to amazon.ca/redeem"));
        assert_eq!(c.extra.get("serial").map(String::as_str), Some("S-123"));
        assert_eq!(c.extra.get("barcode_number").map(String::as_str), Some("9906114733205582"));
        assert_eq!(c.added_at, 1_796_275_800);
        assert_eq!((c.invoice_id.as_deref(), c.product_id.as_deref()), (Some("inv-1"), Some("amazon_ca-canada")));
        assert!(!c.archived);
    }

    #[test]
    fn trouble_with_an_order_is_not_mistaken_for_waiting() {
        let status = |inv: &str, del: &str| {
            read_invoice(&serde_json::json!({ "invoice_id": "i", "invoice_status": inv, "orders_delivery_status": del, "orders": [] }), 0)
                .unwrap()
                .progress
        };
        assert_eq!(status("denied", "not_delivered"), Progress::Failed);
        assert_eq!(status("payment_error", "not_delivered"), Progress::Failed);
        assert_eq!(status("complete", "all_error"), Progress::Failed);
        assert_eq!(status("complete", "partial_delivery"), Progress::Failed);
        assert_eq!(status("blocked", "not_delivered"), Progress::OnHold);
        assert_eq!(status("complete", "not_delivered"), Progress::Paid);
        assert_eq!(status("pending", ""), Progress::Paid);
        // "Delivered" with nothing to show isn't delivered as far as the user goes.
        assert_eq!(status("complete", "all_delivered"), Progress::Paid);
        assert!(read_invoice(&serde_json::json!({ "error": "nope" }), 0).is_err());
    }

    #[test]
    fn an_accounts_past_orders_become_cards_once_each() {
        let order = |id: &str, status: &str, code: Option<&str>| {
            serde_json::json!({ "id": id, "status": status, "product_name": "Walmart Canada", "value": 25, "currency": "CAD",
                "is_archived": id == "o3", "redemption_info": code.map(|c| serde_json::json!({ "code": c })) })
        };
        let answer = serde_json::json!({ "invoices": [
            { "id": "i1", "orders": [order("o1", "delivered", Some("AAA")), order("o2", "pending", Some("BBB"))] },
            { "id": "i2", "orders": [order("o3", "delivered", Some("CCC")), order("o4", "delivered", None)] },
            { "id": "i1", "orders": [order("o1", "delivered", Some("AAA"))] },
        ]});
        let list = read_invoices(&answer, 9);
        let cards = &list.cards;
        assert_eq!(list.invoices, 3);
        assert_eq!(cards.iter().map(|c| c.card.id.as_str()).collect::<Vec<_>>(), ["bf-o1", "bf-o3"]);
        assert_eq!(cards[0].card.value.as_deref(), Some("25"));
        assert_eq!(cards[0].card.added_at, 9);
        assert!(cards[1].card.archived);
        assert_eq!((cards[0].archived, cards[1].archived), (Some(false), Some(true)));
        // A bare list, or one under a name we haven't seen.
        let bare = serde_json::json!([{ "id": "i1", "orders": [order("o1", "delivered", Some("AAA"))] }]);
        assert_eq!(read_invoices(&bare, 0).cards.len(), 1);
        let other = serde_json::json!({ "total": 1, "things": [{ "id": "i1", "orders": [order("o1", "delivered", Some("AAA"))] }] });
        assert_eq!(read_invoices(&other, 0).cards.len(), 1);
        assert_eq!(read_invoices(&serde_json::json!({ "message": "none" }), 0), InvoiceList::default());
        // Bitrefill doesn't say whether it's archived: that's "unknown", not "no".
        let silent = serde_json::json!([{ "id": "i1", "orders": [{ "id": "o9", "status": "delivered", "name": "Shop", "redemption_info": { "code": "Z" } }] }]);
        assert_eq!(read_invoices(&silent, 0).cards[0].archived, None);
        // Invoices that come without their orders are named, to be asked for one by one.
        let thin = serde_json::json!({ "invoices": [{ "id": "i7", "status": "complete" }, { "id": "i8", "orders": [] }] });
        let thin = read_invoices(&thin, 0);
        assert_eq!((thin.invoices, thin.without_orders.clone(), thin.cards.len()), (2, vec!["i7".to_string()], 0));
        // One invoice on its own.
        let one = serde_json::json!({ "id": "i1", "orders": [order("o1", "delivered", Some("AAA")), order("o3", "delivered", Some("CCC"))] });
        let one = read_invoice_cards(&one, 0);
        assert_eq!(one.len(), 2);
        assert_eq!(one[0].card.invoice_id.as_deref(), Some("i1"));
    }

    #[test]
    fn the_import_asks_only_for_what_the_tool_takes() {
        let props = |v: serde_json::Value| v.as_object().cloned().unwrap();
        // Unknown tool: the limit Bitrefill enforced, and one page only.
        let (args, limit) = list_arguments(None, 1).unwrap();
        assert_eq!((args["limit"].as_u64(), args["include_orders"].as_bool(), limit), (Some(20), Some(true), 20));
        assert!(list_arguments(None, 2).is_none());
        // The tool's own maximum, and its own way of paging.
        let paged = props(serde_json::json!({ "limit": { "maximum": 20 }, "page": {}, "include_orders": {} }));
        let (args, _) = list_arguments(Some(&paged), 3).unwrap();
        assert_eq!((args["limit"].as_u64(), args["page"].as_u64()), (Some(20), Some(3)));
        let skipping = props(serde_json::json!({ "limit": { "maximum": 10 }, "start": {} }));
        let (args, limit) = list_arguments(Some(&skipping), 3).unwrap();
        assert_eq!((args["start"].as_u64(), limit), (Some(20), 10));
        assert!(args.get("include_orders").is_none());
        let fixed = props(serde_json::json!({ "limit": { "maximum": 500 } }));
        assert_eq!(list_arguments(Some(&fixed), 1).unwrap().1, 50);
        assert!(list_arguments(Some(&fixed), 2).is_none());
        let dates = props(serde_json::json!({ "after": {}, "before": {} }));
        assert_eq!(list_arguments(Some(&dates), 1).unwrap().0, serde_json::json!({}));
    }

    #[test]
    fn archiving_at_bitrefill_needs_their_order_id() {
        assert!(order_id_ok("65a1b2c3d4e5f60718293a4b"));
        assert!(!order_id_ok("7c9e6679-7425-40de-944b-e07fc1f90ae7"));
        assert!(!order_id_ok("o1"));
        assert_eq!(archive_arguments("65a1b2c3d4e5f60718293a4b", true), serde_json::json!({ "order_id": "65a1b2c3d4e5f60718293a4b", "is_archived": true }));
    }

    #[test]
    fn dates_and_html() {
        assert_eq!(unix_from_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_from_iso("2025-12-22T17:57:59.658Z"), Some(1_766_426_279));
        assert_eq!(unix_from_iso("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(unix_from_iso("1766426279"), Some(1_766_426_279));
        assert_eq!(unix_from_iso("1766426279658"), Some(1_766_426_279));
        assert_eq!(unix_from_iso("yesterday"), None);
        assert_eq!(plain_text("<ul>\n<b>How:</b>\n<li>One &amp; two</li>\n<li>Three</li>\n</ul>"), "How:\n• One & two\n• Three");
        assert_eq!(plain_text("plain"), "plain");
        assert_eq!(plain_text("<script>alert(1)</script>x<img src=y onerror=z>"), "alert(1)x");
    }
}

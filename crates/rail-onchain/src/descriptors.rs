//! Descriptor building and import.
//!
//! The wallet database only ever stores **public** descriptors. Private keys
//! stay in the encrypted vault and are only used to sign PSBTs in memory.

use std::str::FromStr;

use bdk_wallet::bitcoin::bip32::{DerivationPath, Xpriv, Xpub};
use bdk_wallet::bitcoin::secp256k1::Secp256k1;
use bdk_wallet::bitcoin::NetworkKind;
use bdk_wallet::miniscript::descriptor::{Descriptor, DescriptorPublicKey};
use bdk_wallet::miniscript::ForEachKey;
use sessions_core::{Error, Network, Result};

/// External and internal (change) descriptor pair.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DescriptorPair {
    pub external: String,
    pub internal: String,
}

fn coin_type(network: Network) -> u32 {
    if network == Network::Bitcoin {
        0
    } else {
        1
    }
}

/// `[fingerprint/path]xpub` for `master` at `path`.
pub fn key_expression(master: &Xpriv, path: &str) -> Result<String> {
    let secp = Secp256k1::new();
    let path = DerivationPath::from_str(path).map_err(|e| Error::Crypto(e.to_string()))?;
    let derived = master
        .derive_priv(&secp, &path)
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let xpub = Xpub::from_priv(&secp, &derived);
    let fp = master.fingerprint(&secp);
    let origin = path.to_string();
    let origin = origin.trim_start_matches("m/").trim_start_matches('m');
    Ok(format!("[{fp}/{origin}]{xpub}"))
}

/// BIP84 native-segwit single-sig account from the app's own seed.
pub fn hot_single_sig(master: &Xpriv, network: Network, account: u32) -> Result<DescriptorPair> {
    let key = key_expression(master, &format!("m/84'/{}'/{account}'", coin_type(network)))?;
    Ok(DescriptorPair {
        external: format!("wpkh({key}/0/*)"),
        internal: format!("wpkh({key}/1/*)"),
    })
}

/// Our cosigner key for a BIP48 P2WSH multisig (`m/48'/coin'/account'/2'`).
/// Share this with the other cosigners / hardware wallets.
pub fn multisig_cosigner_key(master: &Xpriv, network: Network, account: u32) -> Result<String> {
    key_expression(
        master,
        &format!("m/48'/{}'/{account}'/2'", coin_type(network)),
    )
}

/// `wsh(sortedmulti(...))` from `[origin]xpub` key expressions.
pub fn multisig(threshold: u8, keys: &[String]) -> Result<DescriptorPair> {
    if threshold == 0 || threshold as usize > keys.len() || keys.len() > 15 {
        return Err(Error::Unsupported(format!(
            "make a {threshold}-of-{} multisig",
            keys.len()
        )));
    }
    let mut sorted = keys.to_vec();
    sorted.sort();
    sorted.dedup();
    if sorted.len() != keys.len() {
        return Err(Error::Unsupported("use the same cosigner key twice".into()));
    }
    let list = |branch: u8| {
        sorted
            .iter()
            .map(|k| format!("{k}/{branch}/*"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let pair = DescriptorPair {
        external: format!("wsh(sortedmulti({threshold},{}))", list(0)),
        internal: format!("wsh(sortedmulti({threshold},{}))", list(1)),
    };
    validate(&pair)?;
    Ok(pair)
}

/// Import whatever a hardware wallet or coordinator exports:
///
/// * a full descriptor, optionally with a `<0;1>` multipath branch
///   (Sparrow, Coldcard, Nunchuk, Bitcoin Core all export these),
/// * an external descriptor ending in `/0/*` (change is inferred as `/1/*`),
/// * a key with its origin, `[fingerprint/84'/0'/0']xpub…` (SeedSigner,
///   Specter format). SLIP-132 `zpub`/`ypub` keys are accepted; the script
///   type comes from the key prefix or the BIP44/49/84/86 path,
/// * a wallet-export JSON (`{"descriptor": …}` from Sparrow/Specter, or the
///   Coldcard/Passport generic export with `bip84` etc. sections),
/// * a multisig wallet, to watch: its descriptor (Sparrow, Nunchuk, Bitcoin
///   Core; keys may end in `/<0;1>/*`, `/0/*`, `/**` or nothing), a BSMS
///   file, a Coldcard multisig setup file (`Policy: 2 of 3` …), or a
///   Caravan/Unchained wallet configuration.
pub fn import(input: &str, network: Network) -> Result<DescriptorPair> {
    let trimmed = input.trim();
    if trimmed.starts_with('{') {
        return import(&from_json(trimmed)?, network);
    }
    if let Some(d) = multisig_file(trimmed)? {
        return import(&d, network);
    }
    let s: String = trimmed.split_whitespace().collect();
    // Drop a trailing checksum; miniscript recomputes it.
    let s = match s.rsplit_once('#') {
        Some((d, sum)) if sum.len() == 8 => d.to_string(),
        _ => s,
    };
    let s = with_branches(&normalize_keys(&s)?);

    let pair = if s.contains('(') {
        if s.contains("<0;1>") {
            // An inheritance vault's heir key also has its own pair of
            // branches, `<2;3>` (see `multisig::Policy::Decaying`).
            DescriptorPair {
                external: s.replace("<0;1>", "0").replace("<2;3>", "2"),
                internal: s.replace("<0;1>", "1").replace("<2;3>", "3"),
            }
        } else if s.contains("/0/*") {
            let internal = s.replace("/0/*", "/1/*");
            DescriptorPair {
                internal: if is_decaying(&s) { internal.replace("/2/*", "/3/*") } else { internal },
                external: s.clone(),
            }
        } else {
            return Err(Error::Unsupported(
                "import a descriptor without a /0/* receive branch".into(),
            ));
        }
    } else if s.starts_with('[') {
        let (key, script) = origin_key(&s, trimmed)?;
        let wrap = |branch: u8| match script {
            Script::Wpkh => format!("wpkh({key}/{branch}/*)"),
            Script::ShWpkh => format!("sh(wpkh({key}/{branch}/*))"),
            Script::Tr => format!("tr({key}/{branch}/*)"),
            Script::Pkh => format!("pkh({key}/{branch}/*)"),
        };
        DescriptorPair {
            external: wrap(0),
            internal: wrap(1),
        }
    } else {
        return Err(Error::Unsupported(
            "import a bare xpub without its [fingerprint/path] origin – export the descriptor from your device instead".into(),
        ));
    };

    validate(&pair)?;
    check_network(&pair, network)?;
    Ok(pair)
}

/// Give a multisig descriptor's keys their receive/change branches where
/// the export left them implied: `/**` (BSMS), or nothing at all.
fn with_branches(s: &str) -> String {
    let s = s.replace("/**", "/<0;1>/*");
    if !s.contains("multi(") || s.contains("/*") {
        return s;
    }
    let mut out = String::with_capacity(s.len() + 64);
    let mut rest = s.as_str();
    while let Some(i) = ["xpub", "tpub"].iter().filter_map(|p| rest.find(p)).min() {
        let end = rest[i..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(rest.len(), |e| i + e);
        out.push_str(&rest[..end]);
        if matches!(rest[end..].chars().next(), Some(',' | ')')) {
            out.push_str("/<0;1>/*");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// `wsh(sortedmulti(m,keys…))` in the script type a file names.
fn multisig_descriptor(format: &str, m: usize, keys: &[String]) -> Result<String> {
    if keys.len() < 2 || m == 0 || m > keys.len() {
        return Err(Error::Invalid("that multisig file doesn't add up (M of N and its keys)".into()));
    }
    let inner = format!("sortedmulti({m},{})", keys.join(","));
    match format.to_ascii_uppercase().replace('_', "-").as_str() {
        "P2WSH" => Ok(format!("wsh({inner})")),
        "P2SH-P2WSH" | "P2WSH-P2SH" => Ok(format!("sh(wsh({inner}))")),
        "P2SH" => Ok(format!("sh({inner})")),
        other => Err(Error::Unsupported(format!("import a {other} multisig"))),
    }
}

/// A multisig wallet file that isn't a plain descriptor: BSMS (the
/// descriptor is its second line) or Coldcard's setup file.
fn multisig_file(text: &str) -> Result<Option<String>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.first().is_some_and(|l| l.starts_with("BSMS")) {
        return lines
            .get(1)
            .map(|d| Some(d.to_string()))
            .ok_or_else(|| Error::Invalid("that BSMS file has no descriptor".into()));
    }
    let field = |l: &str, name: &str| {
        l.split_once(':')
            .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
    };
    let Some(policy) = lines.iter().find_map(|l| field(l, "Policy")) else {
        return Ok(None);
    };
    let m: usize = policy
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| Error::Invalid("couldn't read the multisig file's Policy line".into()))?;
    let mut format = "P2SH".to_string(); // Coldcard's default when it's left out
    let mut derivation = String::new();
    let mut keys = Vec::new();
    for l in &lines {
        if l.starts_with('#') {
            continue;
        }
        if let Some(f) = field(l, "Format") {
            format = f;
        } else if let Some(d) = field(l, "Derivation") {
            derivation = d.trim_start_matches(['m', 'M']).trim_start_matches('/').to_string();
        } else if let Some((xfp, key)) = l.split_once(':') {
            let (xfp, key) = (xfp.trim(), key.trim());
            if xfp.len() == 8 && xfp.chars().all(|c| c.is_ascii_hexdigit()) && key.len() > 100 {
                let origin = if derivation.is_empty() {
                    xfp.to_lowercase()
                } else {
                    format!("{}/{derivation}", xfp.to_lowercase())
                };
                keys.push(format!("[{origin}]{key}/<0;1>/*"));
            }
        }
    }
    multisig_descriptor(&format, m, &keys).map(Some)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Script {
    Wpkh,
    ShWpkh,
    Tr,
    Pkh,
}

/// `[fp/path]key[/0/*|/<0;1>/*]` → (`[fp/path]xpub`, script type).
fn origin_key(s: &str, original: &str) -> Result<(String, Script)> {
    let key = s
        .trim_end_matches("/<0;1>/*")
        .trim_end_matches("/0/*")
        .to_string();
    let (origin, _) = key
        .trim_start_matches('[')
        .split_once(']')
        .ok_or_else(|| Error::Invalid("the key origin is missing its closing ]".into()))?;
    let purpose = origin
        .split('/')
        .nth(1)
        .map(|p| p.trim_end_matches(['\'', 'h', 'H']));
    // The original prefix says what the device meant, when it's SLIP-132.
    let prefix = original
        .split(']')
        .nth(1)
        .map(|k| k.get(..4).unwrap_or_default().to_string())
        .unwrap_or_default();
    let script = match (prefix.as_str(), purpose) {
        ("zpub" | "vpub", _) => Script::Wpkh,
        ("ypub" | "upub", _) => Script::ShWpkh,
        (_, Some("84")) => Script::Wpkh,
        (_, Some("86")) => Script::Tr,
        (_, Some("49")) => Script::ShWpkh,
        (_, Some("44")) => Script::Pkh,
        (_, Some("48" | "45")) => {
            return Err(Error::Unsupported(
                "import a multisig key here – add it to a Vault instead".into(),
            ))
        }
        _ => Script::Wpkh,
    };
    Ok((key, script))
}

/// Replace SLIP-132 keys (`zpub`, `ypub`, `vpub`…) with plain `xpub`/`tpub`.
pub fn normalize_slip132(s: &str) -> Result<String> {
    normalize_keys(s)
}

fn normalize_keys(s: &str) -> Result<String> {
    use bdk_wallet::bitcoin::base58;
    const SLIP132: [(&str, [u8; 4]); 8] = [
        ("ypub", [0x04, 0x88, 0xb2, 0x1e]),
        ("zpub", [0x04, 0x88, 0xb2, 0x1e]),
        ("Ypub", [0x04, 0x88, 0xb2, 0x1e]),
        ("Zpub", [0x04, 0x88, 0xb2, 0x1e]),
        ("upub", [0x04, 0x35, 0x87, 0xcf]),
        ("vpub", [0x04, 0x35, 0x87, 0xcf]),
        ("Upub", [0x04, 0x35, 0x87, 0xcf]),
        ("Vpub", [0x04, 0x35, 0x87, 0xcf]),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((i, version)) = SLIP132
        .iter()
        .filter_map(|(p, v)| rest.find(p).map(|i| (i, *v)))
        .min_by_key(|(i, _)| *i)
    {
        out.push_str(&rest[..i]);
        let end = rest[i..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .map_or(rest.len(), |e| i + e);
        let mut data = base58::decode_check(&rest[i..end])
            .map_err(|e| Error::Crypto(format!("bad extended key: {e}")))?;
        if data.len() != 78 {
            return Err(Error::Crypto("bad extended key length".into()));
        }
        data[..4].copy_from_slice(&version);
        out.push_str(&base58::encode_check(&data));
        rest = &rest[end..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A descriptor or origin key from a wallet-export JSON file.
fn from_json(s: &str) -> Result<String> {
    let v: serde_json::Value = serde_json::from_str(s)
        .map_err(|e| Error::Invalid(format!("unreadable wallet file: {e}")))?;
    if let Some(d) = v.get("descriptor").and_then(|d| d.as_str()) {
        return Ok(d.to_string());
    }
    // Caravan / Unchained wallet configuration.
    if let Some(keys) = v.get("extendedPublicKeys").and_then(|k| k.as_array()) {
        let m = v
            .pointer("/quorum/requiredSigners")
            .and_then(|m| m.as_u64())
            .ok_or_else(|| Error::Invalid("this wallet file has no quorum".into()))?;
        let format = v.get("addressType").and_then(|a| a.as_str()).unwrap_or("P2WSH");
        let keys: Vec<String> = keys
            .iter()
            .filter_map(|k| {
                let xpub = k.get("xpub")?.as_str()?;
                let xfp = k.get("xfp").and_then(|x| x.as_str()).unwrap_or("00000000").to_lowercase();
                let path = k
                    .get("bip32Path")
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .trim_start_matches(['m', 'M'])
                    .trim_start_matches('/');
                Some(if path.is_empty() || path.contains("Unknown") {
                    format!("[{xfp}]{xpub}/<0;1>/*")
                } else {
                    format!("[{xfp}/{path}]{xpub}/<0;1>/*")
                })
            })
            .collect();
        return multisig_descriptor(format, m as usize, &keys);
    }
    // Coldcard / Passport / Keystone "generic JSON".
    let xfp = v
        .get("xfp")
        .and_then(|x| x.as_str())
        .ok_or_else(|| Error::Invalid("this wallet file has no descriptor or xfp".into()))?
        .to_lowercase();
    for section in ["bip84", "bip86", "bip49", "bip44"] {
        let Some(sec) = v.get(section) else { continue };
        let (Some(xpub), Some(deriv)) = (
            sec.get("xpub").and_then(|x| x.as_str()),
            sec.get("deriv").and_then(|x| x.as_str()),
        ) else {
            continue;
        };
        let path = deriv.trim_start_matches("m/");
        let key = format!("[{xfp}/{path}]{xpub}");
        return Ok(match section {
            "bip84" => format!("wpkh({key}/<0;1>/*)"),
            "bip86" => format!("tr({key}/<0;1>/*)"),
            "bip49" => format!("sh(wpkh({key}/<0;1>/*))"),
            _ => format!("pkh({key}/<0;1>/*)"),
        });
    }
    Err(Error::Invalid(
        "this wallet file has no single-signature account".into(),
    ))
}

pub fn validate(pair: &DescriptorPair) -> Result<()> {
    for d in [&pair.external, &pair.internal] {
        let parsed = Descriptor::<DescriptorPublicKey>::from_str(d)
            .map_err(|e| Error::Crypto(format!("bad descriptor: {e}")))?;
        if !parsed.has_wildcard() {
            return Err(Error::Unsupported(
                "use a descriptor without a /* wildcard".into(),
            ));
        }
    }
    Ok(())
}

pub fn check_network(pair: &DescriptorPair, network: Network) -> Result<()> {
    let want = if network == Network::Bitcoin {
        NetworkKind::Main
    } else {
        NetworkKind::Test
    };
    let parsed = Descriptor::<DescriptorPublicKey>::from_str(&pair.external)
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let mut ok = true;
    parsed.for_each_key(|k| {
        if let DescriptorPublicKey::XPub(x) = k {
            ok &= x.xkey.network == want;
        }
        if let DescriptorPublicKey::MultiXPub(x) = k {
            ok &= x.xkey.network == want;
        }
        true
    });
    if ok {
        Ok(())
    } else {
        Err(Error::Network(
            "these keys are for a different network".into(),
        ))
    }
}

/// Receive address `index` of an imported wallet, to check against the device.
pub fn address_at(pair: &DescriptorPair, network: Network, index: u32) -> Result<String> {
    let d = Descriptor::<DescriptorPublicKey>::from_str(&pair.external)
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let d = d
        .at_derivation_index(index)
        .map_err(|e| Error::Crypto(e.to_string()))?;
    d.address(network.to_bitcoin())
        .map(|a| a.to_string())
        .map_err(|e| Error::Crypto(e.to_string()))
}

/// Plain name for the script type.
pub fn script_label(pair: &DescriptorPair) -> &'static str {
    let e = pair.external.as_str();
    if e.starts_with("wpkh(") {
        "Native SegWit"
    } else if e.starts_with("tr(") {
        "Taproot"
    } else if e.starts_with("sh(wpkh(") {
        "Nested SegWit"
    } else if e.starts_with("pkh(") {
        "Legacy"
    } else if e.contains("multi(") {
        "Multisig"
    } else {
        "Custom"
    }
}

/// Fingerprints of every key in a descriptor, for matching signers.
pub fn fingerprints(descriptor: &str) -> Result<Vec<String>> {
    let parsed = Descriptor::<DescriptorPublicKey>::from_str(descriptor)
        .map_err(|e| Error::Crypto(e.to_string()))?;
    let mut out = Vec::new();
    parsed.for_each_key(|k| {
        out.push(k.master_fingerprint().to_string());
        true
    });
    Ok(out)
}

/// Account number of a single-sig descriptor, from its key origin: the third
/// level of a BIP44/49/84/86 path (`[fp/84h/0h/3h]` → 3, `'` or `h`).
/// `None` for multisig paths, missing origins or anything non-standard.
pub fn account_index(descriptor: &str) -> Option<u32> {
    let start = descriptor.find('[')?;
    let origin = &descriptor[start + 1..];
    let origin = &origin[..origin.find(']')?];
    let mut levels = origin.split('/').skip(1).map(|l| {
        l.trim_end_matches(['\'', 'h', 'H'])
            .parse::<u32>()
            .ok()
            .filter(|n| *n < 0x8000_0000)
    });
    let purpose = levels.next()??;
    if ![44, 49, 84, 86].contains(&purpose) {
        return None;
    }
    let _coin = levels.next()??;
    levels.next()?
}

/// Whether two descriptor pairs watch the same coins, ignoring how they're
/// written (`h` or `'`, checksums, spacing).
pub fn same_account(a: &DescriptorPair, b: &DescriptorPair) -> bool {
    let canon = |d: &str| {
        Descriptor::<DescriptorPublicKey>::from_str(d)
            .map(|d| d.to_string())
            .unwrap_or_else(|_| d.to_string())
    };
    canon(&a.external) == canon(&b.external) && canon(&a.internal) == canon(&b.internal)
}

/// Whether two single-key descriptor pairs pay to the same coins even when
/// their key origins are written differently, or one has none: same script
/// type and same account key, on both the receive and the change branch.
/// (`same_account` also wants the `[fingerprint/path]` part to agree.)
/// Never true for multisig or anything else with more than one key.
pub fn same_coins(a: &DescriptorPair, b: &DescriptorPair) -> bool {
    let key = |d: &str| -> Option<(String, String)> {
        let parsed = Descriptor::<DescriptorPublicKey>::from_str(d).ok()?;
        let mut keys = Vec::new();
        parsed.for_each_key(|k| {
            keys.push(k.clone());
            true
        });
        let [DescriptorPublicKey::XPub(x)] = keys.as_slice() else {
            return None;
        };
        // The script around the key: `wpkh`, `sh(wpkh`, `tr`, `pkh`.
        let shape = d.rsplit_once('(')?.0.to_string();
        Some((shape, format!("{}/{}", x.xkey, x.derivation_path)))
    };
    let same = |x: &str, y: &str| matches!((key(x), key(y)), (Some(p), Some(q)) if p == q);
    same(&a.external, &b.external) && same(&a.internal, &b.internal)
}

/// Whether a descriptor pair is one key (not a vault or another script).
pub fn is_single_key(pair: &DescriptorPair) -> bool {
    !matches!(script_label(pair), "Multisig" | "Custom")
}

/// One line for the pair, `<0;1>` multipath, that [`import`] reads back.
pub fn multipath(pair: &DescriptorPair) -> String {
    if is_decaying(&pair.external) {
        return multipath_decaying(&pair.external);
    }
    pair.external.replacen("/0/*", "/<0;1>/*", usize::MAX)
}

/// The shape of an inheritance vault's descriptor (see
/// `multisig::Policy::Decaying`): the only one whose keys use branches 2
/// and 3 as well.
pub fn is_decaying(descriptor: &str) -> bool {
    descriptor.starts_with("wsh(or_d(multi(2,") && descriptor.contains("),and_v(v:pkh(") && descriptor.contains("),older(")
}

/// An inheritance vault's receive descriptor as one multipath line:
/// `<0;1>` for the everyday keys, `<2;3>` for the heir's own path.
pub fn multipath_decaying(external: &str) -> String {
    external.replace("/0/*", "/<0;1>/*").replace("/2/*", "/<2;3>/*")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions_core::keystore::Seed;

    const ABANDON: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn master() -> Xpriv {
        Seed::from_phrase(ABANDON)
            .unwrap()
            .master_xpriv(Network::Bitcoin)
            .unwrap()
    }

    /// Known BIP84 vector for the "abandon … about" phrase.
    #[test]
    fn bip84_matches_reference_vector() {
        let pair = hot_single_sig(&master(), Network::Bitcoin, 0).unwrap();
        assert_eq!(
            pair.external,
            "wpkh([73c5da0a/84'/0'/0']xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/0/*)"
        );
    }

    #[test]
    fn multisig_is_sorted_and_valid() {
        let m = master();
        let a = multisig_cosigner_key(&m, Network::Bitcoin, 0).unwrap();
        let b = multisig_cosigner_key(&m, Network::Bitcoin, 1).unwrap();
        let c = multisig_cosigner_key(&m, Network::Bitcoin, 2).unwrap();
        let p1 = multisig(2, &[a.clone(), b.clone(), c.clone()]).unwrap();
        let p2 = multisig(2, &[c, a.clone(), b]).unwrap();
        assert_eq!(p1, p2);
        assert!(p1.external.starts_with("wsh(sortedmulti(2,"));
        assert!(multisig(4, std::slice::from_ref(&a)).is_err());
        assert!(multisig(1, &[a.clone(), a]).is_err());
    }

    /// A multisig wallet, to watch, in every shape coordinators export it.
    #[test]
    fn import_multisig_wallets_in_every_export_format() {
        let m = master();
        let keys: Vec<String> = (0..3)
            .map(|i| key_expression(&m, &format!("m/48'/0'/{i}'/2'")).unwrap())
            .collect();
        let multipath = format!(
            "wsh(sortedmulti(2,{}))",
            keys.iter().map(|k| format!("{k}/<0;1>/*")).collect::<Vec<_>>().join(",")
        );
        let want = import(&multipath, Network::Bitcoin).unwrap();
        assert!(want.external.starts_with("wsh(sortedmulti(2,[73c5da0a/48'/0'/0'/2']xpub"));
        assert!(want.external.contains("/0/*") && want.internal.contains("/1/*") && !want.internal.contains("/0/*"));
        // (The same wallet, whichever way its hardened steps are written.)
        let same = |text: &str| assert!(same_account(&import(text, Network::Bitcoin).unwrap(), &want), "{text}");

        // Receive branch only, h for hardened, a checksum, line breaks.
        same(&multipath.replace("<0;1>", "0"));
        same(&multipath.replace('\'', "h"));
        same(&format!("{multipath}#abcdefgh"));
        same(&multipath.replace(",[", ",\n  ["));
        // BSMS (Nunchuk, Coldcard), and bare keys.
        let bsms = multipath.replace("/<0;1>/*", "/**");
        same(&format!("BSMS 1.0\n{bsms}#abcdefgh\n/0/*,/1/*\nbc1qexample"));
        same(&multipath.replace("/<0;1>/*", ""));
        // Sparrow / Specter wallet file.
        same(&serde_json::json!({ "label": "Family", "descriptor": multipath }).to_string());
        // Coldcard multisig setup file: one derivation for all, or one each.
        let split = |k: &String| {
            let (origin, xpub) = k.trim_start_matches('[').split_once(']').unwrap();
            let (xfp, path) = origin.split_once('/').unwrap();
            (xfp.to_uppercase(), path.to_string(), xpub.to_string())
        };
        let mut cc = "# Coldcard Multisig setup file\nName: Family\nPolicy: 2 of 3\nFormat: P2WSH\n\n".to_string();
        for k in &keys {
            let (xfp, path, xpub) = split(k);
            cc.push_str(&format!("Derivation: m/{path}\n{xfp}: {xpub}\n\n"));
        }
        same(&cc);
        // Caravan / Unchained.
        let caravan = serde_json::json!({
            "name": "Family",
            "addressType": "P2WSH",
            "network": "mainnet",
            "quorum": { "requiredSigners": 2, "totalSigners": 3 },
            "extendedPublicKeys": keys.iter().map(|k| {
                let (xfp, path, xpub) = split(k);
                serde_json::json!({ "name": "k", "bip32Path": format!("m/{path}"), "xpub": xpub, "xfp": xfp })
            }).collect::<Vec<_>>(),
        });
        same(&caravan.to_string());

        // Wrapped segwit, and nonsense.
        let wrapped = import(&cc.replace("P2WSH", "P2SH-P2WSH"), Network::Bitcoin).unwrap();
        assert!(wrapped.external.starts_with("sh(wsh(sortedmulti(2,"));
        assert!(import(&cc.replace("2 of 3", "4 of 3"), Network::Bitcoin).is_err());
        assert!(import("Policy: 2 of 3\nFormat: P2WSH", Network::Bitcoin).is_err());
    }

    #[test]
    fn import_multipath_and_bare_key() {
        let key = key_expression(&master(), "m/84'/0'/0'").unwrap();
        let multipath = format!("wpkh({key}/<0;1>/*)");
        let pair = import(&multipath, Network::Bitcoin).unwrap();
        assert!(pair.external.ends_with("/0/*)") && pair.internal.ends_with("/1/*)"));
        assert_eq!(import(&key, Network::Bitcoin).unwrap(), pair);
    }

    #[test]
    fn import_slip132_paths_and_json() {
        let want = import(
            &key_expression(&master(), "m/84'/0'/0'").unwrap(),
            Network::Bitcoin,
        )
        .unwrap();
        // SeedSigner / Specter style, with a zpub.
        let zpub = "[73c5da0a/84h/0h/0h]zpub6rFR7y4Q2AijBEqTUquhVz398htDFrtymD9xYYfG1m4wAcvPhXNfE3EfH1r1ADqtfSdVCToUG868RvUUkgDKf31mGDtKsAYz2oz2AGutZYs";
        let got = import(zpub, Network::Bitcoin).unwrap();
        assert_eq!(
            got.external.replace("84h/0h/0h", "84'/0'/0'"),
            want.external
        );
        // Coldcard generic JSON.
        let json = r#"{"xfp":"73C5DA0A","bip84":{"xpub":"xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V","deriv":"m/84'/0'/0'","_pub":"zpub"}}"#;
        assert_eq!(import(json, Network::Bitcoin).unwrap(), want);
        // Sparrow JSON with a multipath descriptor.
        let sparrow = format!(
            r#"{{"label":"x","descriptor":"{}"}}"#,
            want.external.replace("/0/*", "/<0;1>/*")
        );
        assert_eq!(import(&sparrow, Network::Bitcoin).unwrap(), want);
        // Taproot by path; multisig keys are refused.
        let tr = key_expression(&master(), "m/86'/0'/0'").unwrap();
        assert!(import(&tr, Network::Bitcoin)
            .unwrap()
            .external
            .starts_with("tr("));
        let ms = key_expression(&master(), "m/48'/0'/0'/2'").unwrap();
        assert!(import(&ms, Network::Bitcoin).is_err());
    }

    #[test]
    fn account_index_from_origin_path() {
        let x = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
        assert_eq!(
            account_index(&format!("wpkh([73c5da0a/84h/0h/3h]{x}/0/*)")),
            Some(3)
        );
        assert_eq!(
            account_index(&format!("wpkh([73c5da0a/84'/0'/0']{x}/0/*)")),
            Some(0)
        );
        assert_eq!(
            account_index(&format!("tr([73c5da0a/86H/1H/12H]{x}/0/*)")),
            Some(12)
        );
        assert_eq!(
            account_index(&format!("sh(wpkh([73c5da0a/49'/0'/7']{x}/<0;1>/*))")),
            Some(7)
        );
        assert_eq!(account_index(&format!("[73c5da0a/44h/0h/2h]{x}")), Some(2));
        // Multisig, too short, no origin, garbage.
        assert_eq!(
            account_index(&format!(
                "wsh(sortedmulti(2,[73c5da0a/48h/0h/0h/2h]{x}/0/*))"
            )),
            None
        );
        assert_eq!(
            account_index(&format!("wpkh([73c5da0a/84h/0h]{x}/0/*)")),
            None
        );
        assert_eq!(account_index(&format!("wpkh({x}/0/*)")), None);
        assert_eq!(account_index("wpkh([73c5da0a/84h/0h/xh]"), None);
        // Real derivation agrees.
        let pair = hot_single_sig(&master(), Network::Bitcoin, 5).unwrap();
        assert_eq!(account_index(&pair.external), Some(5));
    }

    #[test]
    fn same_account_ignores_notation() {
        let pair = hot_single_sig(&master(), Network::Bitcoin, 0).unwrap();
        let h = DescriptorPair {
            external: pair.external.replace('\'', "h"),
            internal: pair.internal.replace('\'', "h"),
        };
        assert!(same_account(&pair, &h));
        assert_eq!(import(&multipath(&h), Network::Bitcoin).unwrap(), h);
        let other = hot_single_sig(&master(), Network::Bitcoin, 1).unwrap();
        assert!(!same_account(&pair, &other));
    }

    #[test]
    fn same_coins_looks_past_the_key_origin_but_not_the_key_or_script() {
        let pair = hot_single_sig(&master(), Network::Bitcoin, 0).unwrap();
        assert!(same_coins(&pair, &pair));
        // The same account written without its `[fingerprint/path]`, and
        // with another wallet's fingerprint in it.
        let strip = |d: &str| {
            let (a, rest) = d.split_once('[').unwrap();
            format!("{a}{}", rest.split_once(']').unwrap().1)
        };
        let bare = DescriptorPair { external: strip(&pair.external), internal: strip(&pair.internal) };
        validate(&bare).unwrap();
        assert!(!same_account(&pair, &bare));
        assert!(same_coins(&pair, &bare) && same_coins(&bare, &pair));
        let fp = fingerprints(&pair.external).unwrap().remove(0);
        let other_fp = DescriptorPair {
            external: pair.external.replace(&fp, "00000001"),
            internal: pair.internal.replace(&fp, "00000001"),
        };
        assert!(same_coins(&pair, &other_fp));
        // Another account, another address type, a swapped change branch: no.
        assert!(!same_coins(&pair, &hot_single_sig(&master(), Network::Bitcoin, 1).unwrap()));
        let tr = DescriptorPair {
            external: pair.external.replacen("wpkh(", "tr(", 1),
            internal: pair.internal.replacen("wpkh(", "tr(", 1),
        };
        validate(&tr).unwrap();
        assert!(!same_coins(&pair, &tr));
        let nested = DescriptorPair {
            external: format!("sh({})", pair.external),
            internal: format!("sh({})", pair.internal),
        };
        validate(&nested).unwrap();
        assert!(!same_coins(&pair, &nested) && same_coins(&nested, &nested));
        let crossed = DescriptorPair { external: pair.external.clone(), internal: pair.external.clone() };
        assert!(!same_coins(&pair, &crossed));
        // A vault is never "one key".
        let k = |n| multisig_cosigner_key(&master(), Network::Bitcoin, n).unwrap();
        let vault = multisig(2, &[k(0), k(1)]).unwrap();
        assert!(!same_coins(&vault, &vault));
        assert!(!is_single_key(&vault) && is_single_key(&pair) && is_single_key(&nested));
    }

    #[test]
    fn import_rejects_wrong_network_and_naked_xpub() {
        let key = key_expression(&master(), "m/84'/0'/0'").unwrap();
        assert!(matches!(
            import(&key, Network::Signet),
            Err(Error::Network(_))
        ));
        let naked = key.split(']').nth(1).unwrap();
        assert!(import(naked, Network::Bitcoin).is_err());
    }
}

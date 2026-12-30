//! A file of fixed size that every wallet has, whose slots are each either
//! random bytes or one sealed blob, with nothing to tell the two apart.
//!
//! Used for what a wallet may keep about its private accounts between
//! openings (what the chain said of them, so they needn't be read from
//! nothing each time). The rules that keep it deniable:
//!
//! * The file exists on every wallet, always [`SlotFile::len`] bytes,
//!   created full of random bytes.
//! * A slot holds `nonce ‖ XChaCha20-Poly1305(len ‖ data ‖ padding)`: the
//!   same length whatever is in it, and random to anyone without the key.
//! * A key's blob is found by trying the key on every slot. A key that
//!   opens nothing gets nothing: no error, same cost.
//! * The file's time is brought up to now on every wallet, often (see
//!   [`SlotFile::touch`]), so when it was last written says nothing.
//!
//! What it does not hide: someone who copies the file twice, at different
//! times, can see that a slot changed in between.
//!
//! It is a cache: losing a slot (a second key that lands on the same one,
//! a write cut short) loses nothing that can't be read from the chain again.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;

use crate::{Error, Result};

const NONCE: usize = 24;
const TAG: usize = 16;
/// Bytes of a slot's plain text that say how long its data is.
const LEN: usize = 4;
/// Keeps a key that also seals something else from opening it here.
const DOMAIN: &[u8] = b"sessions-wallet private cache v1";

/// The file, and its shape.
#[derive(Debug, Clone)]
pub struct SlotFile {
    path: PathBuf,
    slots: usize,
    slot_bytes: usize,
}

impl SlotFile {
    pub fn new(path: impl Into<PathBuf>, slots: usize, slot_bytes: usize) -> Self {
        assert!(slots > 0 && slot_bytes > NONCE + TAG + LEN);
        SlotFile { path: path.into(), slots, slot_bytes }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file's size, always.
    pub fn len(&self) -> u64 {
        (self.slots * self.slot_bytes) as u64
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The most data one slot holds.
    pub fn capacity(&self) -> usize {
        self.slot_bytes - NONCE - TAG - LEN
    }

    /// The slot a key's first blob goes in.
    pub fn home(&self, key: &[u8; 32]) -> usize {
        // The key is uniformly random already.
        u64::from_le_bytes(key[..8].try_into().unwrap_or([0; 8])) as usize % self.slots
    }

    fn right_size(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| m.is_file() && m.len() == self.len())
    }

    /// Make sure the file is there and the right size (a missing or
    /// misshapen one is made again, random), and bring its time up to now.
    pub fn ensure(&self) -> Result<()> {
        if !self.right_size() {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir).map_err(storage)?;
            }
            let mut f = std::fs::File::create(&self.path).map_err(storage)?;
            let mut chunk = vec![0u8; 64 * 1024];
            let mut left = self.len() as usize;
            while left > 0 {
                let n = left.min(chunk.len());
                rand::thread_rng().fill_bytes(&mut chunk[..n]);
                f.write_all(&chunk[..n]).map_err(storage)?;
                left -= n;
            }
            f.sync_all().map_err(storage)?;
            return Ok(());
        }
        self.touch();
        Ok(())
    }

    /// Bring the file's time up to now without changing it. Every wallet
    /// does this at the same moments (opening, each sync), so the time on
    /// the file is never the time something was kept in it.
    pub fn touch(&self) {
        if !self.right_size() {
            return;
        }
        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&self.path) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
    }

    fn read_slot(&self, f: &mut std::fs::File, i: usize) -> Option<Vec<u8>> {
        let mut slot = vec![0u8; self.slot_bytes];
        f.seek(SeekFrom::Start((i * self.slot_bytes) as u64)).ok()?;
        f.read_exact(&mut slot).ok()?;
        Some(slot)
    }

    fn write_slot(&self, i: usize, slot: &[u8]) -> Result<()> {
        debug_assert_eq!(slot.len(), self.slot_bytes);
        let mut f = std::fs::OpenOptions::new().write(true).open(&self.path).map_err(storage)?;
        f.seek(SeekFrom::Start((i * self.slot_bytes) as u64)).map_err(storage)?;
        f.write_all(slot).map_err(storage)?;
        f.sync_all().map_err(storage)
    }

    fn cipher(key: &[u8; 32]) -> Result<XChaCha20Poly1305> {
        XChaCha20Poly1305::new_from_slice(key).map_err(|e| Error::Crypto(e.to_string()))
    }

    /// What `key` sealed here, and the slot it is in. `None`: nothing (or
    /// no file, or a different key).
    pub fn open(&self, key: &[u8; 32]) -> Option<(usize, Vec<u8>)> {
        if !self.right_size() {
            return None;
        }
        let cipher = Self::cipher(key).ok()?;
        let mut f = std::fs::File::open(&self.path).ok()?;
        (0..self.slots).find_map(|i| {
            let slot = self.read_slot(&mut f, i)?;
            let plain = cipher
                .decrypt(XNonce::from_slice(&slot[..NONCE]), Payload { msg: &slot[NONCE..], aad: DOMAIN })
                .ok()?;
            let len = u32::from_be_bytes(plain.get(..LEN)?.try_into().ok()?) as usize;
            Some((i, plain.get(LEN..LEN + len)?.to_vec()))
        })
    }

    /// Seal `data` with `key`: over what the key sealed before, else in its
    /// home slot. `Ok(false)`: it doesn't fit, and nothing was written.
    pub fn seal(&self, key: &[u8; 32], data: &[u8]) -> Result<bool> {
        if data.len() > self.capacity() {
            return Ok(false);
        }
        self.ensure()?;
        let i = self.open(key).map_or_else(|| self.home(key), |(i, _)| i);
        let mut plain = vec![0u8; self.slot_bytes - NONCE - TAG];
        plain[..LEN].copy_from_slice(&(data.len() as u32).to_be_bytes());
        plain[LEN..LEN + data.len()].copy_from_slice(data);
        let mut nonce = [0u8; NONCE];
        rand::thread_rng().fill_bytes(&mut nonce);
        let sealed = Self::cipher(key)?
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: &plain, aad: DOMAIN })
            .map_err(|e| Error::Crypto(e.to_string()))?;
        let mut slot = nonce.to_vec();
        slot.extend(sealed);
        self.write_slot(i, &slot)?;
        Ok(true)
    }

    /// Forget what `key` sealed here: its slot is random again.
    pub fn clear(&self, key: &[u8; 32]) -> Result<()> {
        let Some((i, _)) = self.open(key) else { return Ok(()) };
        let mut slot = vec![0u8; self.slot_bytes];
        rand::thread_rng().fill_bytes(&mut slot);
        self.write_slot(i, &slot)
    }
}

fn storage(e: impl std::fmt::Display) -> Error {
    Error::Storage(e.to_string())
}

/// Named pieces as one run of bytes (a name's length, the name, the
/// piece's length, the piece), for a slot that keeps several things.
pub fn pack(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.iter().map(|(n, d)| 6 + n.len() + d.len()).sum());
    for (name, data) in entries {
        out.extend((name.len() as u16).to_be_bytes());
        out.extend(name.as_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
    }
    out
}

/// The pieces [`pack`] put together. Anything malformed ends the list.
pub fn unpack(mut bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    while let Some(n) = bytes.get(..2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) {
        let Some(name) = bytes.get(2..2 + n).and_then(|b| std::str::from_utf8(b).ok()) else { break };
        let rest = &bytes[2 + n..];
        let Some(len) = rest.get(..4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize) else { break };
        let Some(data) = rest.get(4..4 + len) else { break };
        out.push((name.to_string(), data.to_vec()));
        bytes = &rest[4 + len..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> [u8; 32] {
        let mut k = [n; 32];
        k[0] = n.wrapping_mul(7);
        k
    }

    fn file(dir: &tempfile::TempDir) -> SlotFile {
        SlotFile::new(dir.path().join("cache.bin"), 4, 4096)
    }

    #[test]
    fn every_wallet_has_the_file_and_it_never_changes_size() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        assert!(f.open(&key(1)).is_none(), "no file: nothing, not an error");
        f.ensure().unwrap();
        let size = || std::fs::metadata(f.path()).unwrap().len();
        assert_eq!(size(), 4 * 4096);
        let fresh = std::fs::read(f.path()).unwrap();
        assert!(fresh.iter().filter(|b| **b == 0).count() < 400, "it is random, not blank");
        // Asking again changes nothing in it.
        f.ensure().unwrap();
        assert_eq!(std::fs::read(f.path()).unwrap(), fresh);
        assert!(f.seal(&key(1), b"what the chain said").unwrap());
        assert_eq!(size(), 4 * 4096);
        assert!(f.seal(&key(2), &vec![7u8; f.capacity()]).unwrap());
        assert_eq!(size(), 4 * 4096);
        f.clear(&key(1)).unwrap();
        assert_eq!(size(), 4 * 4096);
        // A file of the wrong size is made again.
        std::fs::write(f.path(), b"short").unwrap();
        f.ensure().unwrap();
        assert_eq!(size(), 4 * 4096);
    }

    #[test]
    fn only_the_key_that_sealed_it_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        assert!(f.seal(&key(1), b"first").unwrap());
        assert_eq!(f.open(&key(1)).unwrap().1, b"first");
        assert!(f.open(&key(2)).is_none(), "another key gets nothing");
        // Sealing again replaces it, in the same slot.
        let slot = f.open(&key(1)).unwrap().0;
        assert!(f.seal(&key(1), b"second, longer than the first").unwrap());
        assert_eq!(f.open(&key(1)).unwrap(), (slot, b"second, longer than the first".to_vec()));
        // Empty data is kept as empty data.
        assert!(f.seal(&key(3), b"").unwrap());
        assert_eq!(f.open(&key(3)).unwrap().1, b"");
        // Cleared: gone, and the others untouched.
        f.clear(&key(1)).unwrap();
        assert!(f.open(&key(1)).is_none());
        assert!(f.open(&key(3)).is_some());
        f.clear(&key(9)).unwrap();
    }

    #[test]
    fn a_sealed_slot_looks_like_a_random_one_and_shows_nothing_of_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        let secret = b"zpub-family-savings-0123456789-zpub-family-savings";
        assert!(f.seal(&key(1), &secret.repeat(40)).unwrap());
        let bytes = std::fs::read(f.path()).unwrap();
        assert!(!bytes.windows(12).any(|w| w == &secret[..12]));
        // Every slot, sealed or not, is spread evenly over all byte values.
        for slot in bytes.chunks(4096) {
            let mut seen = [0usize; 256];
            slot.iter().for_each(|b| seen[*b as usize] += 1);
            assert!(seen.iter().all(|n| *n < 60), "no byte value stands out");
        }
        // Sealing the same thing twice never gives the same bytes.
        let before = bytes;
        assert!(f.seal(&key(1), &secret.repeat(40)).unwrap());
        let after = std::fs::read(f.path()).unwrap();
        let changed = before.chunks(4096).zip(after.chunks(4096)).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 1, "one slot rewritten, the rest untouched");
    }

    #[test]
    fn what_does_not_fit_is_refused_and_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        assert!(f.seal(&key(1), b"kept").unwrap());
        assert!(!f.seal(&key(1), &vec![1u8; f.capacity() + 1]).unwrap());
        assert_eq!(f.open(&key(1)).unwrap().1, b"kept");
    }

    #[test]
    fn a_damaged_slot_is_only_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        assert!(f.seal(&key(1), b"kept").unwrap());
        let slot = f.open(&key(1)).unwrap().0;
        let mut bytes = std::fs::read(f.path()).unwrap();
        bytes[slot * 4096 + 100] ^= 1;
        std::fs::write(f.path(), &bytes).unwrap();
        assert!(f.open(&key(1)).is_none());
        // And it can be sealed again.
        assert!(f.seal(&key(1), b"again").unwrap());
        assert_eq!(f.open(&key(1)).unwrap().1, b"again");
    }

    #[test]
    fn touching_moves_the_time_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let f = file(&dir);
        f.ensure().unwrap();
        let before = std::fs::read(f.path()).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new().write(true).open(f.path()).unwrap().set_modified(old).unwrap();
        f.touch();
        let age = std::fs::metadata(f.path()).unwrap().modified().unwrap().elapsed().unwrap();
        assert!(age < std::time::Duration::from_secs(60));
        assert_eq!(std::fs::read(f.path()).unwrap(), before);
    }

    #[test]
    fn pieces_pack_and_unpack() {
        let entries = vec![("hw-p1".to_string(), vec![1, 2, 3]), ("watch-p2".to_string(), vec![]), ("x".to_string(), vec![9; 70_000])];
        assert_eq!(unpack(&pack(&entries)), entries);
        assert!(unpack(&[]).is_empty());
        // Cut short: what is whole is kept.
        let packed = pack(&entries);
        assert_eq!(unpack(&packed[..packed.len() - 5]).len(), 2);
        assert!(unpack(&[0xff, 0xff, 1]).is_empty());
    }
}

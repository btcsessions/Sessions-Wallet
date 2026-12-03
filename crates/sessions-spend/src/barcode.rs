//! Finding the barcode in a picture of a shop's page.
//!
//! The picture arrives as plain brightness values, one byte a pixel (the
//! screen turns whatever was picked into that), and never leaves the device.

use std::collections::HashSet;

use rxing::common::{GlobalHistogramBinarizer, HybridBinarizer};
use rxing::{BarcodeFormat, BinaryBitmap, DecodeHintValue, DecodeHints, Luma8LuminanceSource, MultiFormatReader, Reader};

use crate::cards::Barcode;

/// The largest picture looked at, in pixels (about 2400 × 2400).
pub const MAX_PIXELS: usize = 6_000_000;

/// The kinds read, with the name each is kept and drawn by.
const KINDS: [(BarcodeFormat, &str); 12] = [
    (BarcodeFormat::CODE_128, "code128"),
    (BarcodeFormat::CODE_39, "code39"),
    (BarcodeFormat::CODE_93, "code93"),
    (BarcodeFormat::EAN_13, "ean13"),
    (BarcodeFormat::EAN_8, "ean8"),
    (BarcodeFormat::UPC_A, "upca"),
    (BarcodeFormat::UPC_E, "upce"),
    (BarcodeFormat::ITF, "interleaved2of5"),
    (BarcodeFormat::QR_CODE, "qrcode"),
    (BarcodeFormat::PDF_417, "pdf417"),
    (BarcodeFormat::DATA_MATRIX, "datamatrix"),
    (BarcodeFormat::AZTEC, "azteccode"),
];

fn attempt(luma: &[u8], width: usize, top: usize, height: usize, hints: &DecodeHints) -> Option<Barcode> {
    let rows = luma.get(top * width..(top + height) * width)?;
    let (w, h) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let mut reader = MultiFormatReader::default();
    let found = reader
        .decode_with_hints(&mut BinaryBitmap::new(HybridBinarizer::new(Luma8LuminanceSource::new(rows.to_vec(), w, h))), hints)
        .or_else(|_| reader.decode_with_hints(&mut BinaryBitmap::new(GlobalHistogramBinarizer::new(Luma8LuminanceSource::new(rows.to_vec(), w, h))), hints))
        .ok()?;
    let kind = KINDS.iter().find(|(f, _)| f == found.getBarcodeFormat())?.1;
    Barcode::checked(kind, found.getText()).ok()
}

/// [`read`], for brightness values sent as base64.
pub fn read_base64(luma: &str, width: usize, height: usize) -> Option<Barcode> {
    use base64::Engine;
    if luma.len() > MAX_PIXELS * 4 / 3 + 8 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(luma.as_bytes()).ok()?;
    read(&bytes, width, height)
}

/// The barcode in a picture given as brightness values, row by row.
/// `None`: the picture isn't what it says it is, or no barcode could be read.
pub fn read(luma: &[u8], width: usize, height: usize) -> Option<Barcode> {
    if width < 16 || height < 16 || width.checked_mul(height)? != luma.len() || luma.len() > MAX_PIXELS {
        return None;
    }
    let hints = DecodeHints::default()
        .with(DecodeHintValue::TryHarder(true))
        .with(DecodeHintValue::PossibleFormats(HashSet::from(KINDS.map(|(f, _)| f))));
    // The whole picture first; then bands of it, since a page has a lot
    // besides its barcode.
    if let Some(found) = attempt(luma, width, 0, height, &hints) {
        return Some(found);
    }
    for bands in [3, 5, 8] {
        let band = (height / bands * 3 / 2).max(16).min(height);
        for i in 0..bands {
            let top = (height / bands * i).saturating_sub(band / 6).min(height - band);
            if let Some(found) = attempt(luma, width, top, band, &hints) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rxing::{MultiFormatWriter, Writer};

    /// A phone-shaped "page": a grey gradient with a darker header, a white
    /// card, and the barcode drawn on the card.
    fn page(format: BarcodeFormat, text: &str, bars_w: i32, bars_h: i32) -> (Vec<u8>, usize, usize) {
        let (w, h) = (540usize, 1170usize);
        let mut luma = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                luma[y * w + x] = if y < 110 { 40 } else { 170 + ((y * 60) / h) as u8 + ((x * 7 + y * 13) % 5) as u8 };
            }
        }
        let (card_x, card_y, card_w, card_h) = (40usize, 260usize, 460usize, 300usize);
        for y in card_y..card_y + card_h {
            for x in card_x..card_x + card_w {
                luma[y * w + x] = 255;
            }
        }
        // Lines of "writing" lower down, which mustn't be taken for a barcode.
        for line in 0..12 {
            let y0 = 700 + line * 30;
            for y in y0..y0 + 10 {
                for x in (60..480).filter(|x| (x / 7 + line) % 3 != 0) {
                    luma[y * w + x] = 90;
                }
            }
        }
        let bits = MultiFormatWriter.encode(text, &format, bars_w, bars_h).unwrap();
        let (bw, bh) = (bits.getWidth() as usize, bits.getHeight() as usize);
        let (ox, oy) = (card_x + (card_w - bw) / 2, card_y + (card_h - bh) / 2);
        for y in 0..bh {
            for x in 0..bw {
                if bits.get(x as u32, y as u32) {
                    luma[(oy + y) * w + ox + x] = 0;
                }
            }
        }
        (luma, w, h)
    }

    #[test]
    fn finds_the_barcode_on_a_page_whatever_kind_it_is() {
        // Thirty digits in Code 128: what a Sobeys page carried on 2026-12-03
        // (a prefix, then the card's number; these digits are made up).
        for (format, kind, text, bw, bh) in [
            (BarcodeFormat::CODE_128, "code128", "917993666311186034928155207716", 400, 90),
            (BarcodeFormat::CODE_128, "code128", "GIFT-AB12-CD34", 400, 90),
            (BarcodeFormat::EAN_13, "ean13", "4006381333931", 300, 100),
            (BarcodeFormat::CODE_39, "code39", "CARD1234567", 420, 90),
            (BarcodeFormat::ITF, "interleaved2of5", "60349281552077", 380, 90),
            (BarcodeFormat::QR_CODE, "qrcode", "https://example.com/card/6034928155207716?pin=4821", 220, 220),
            (BarcodeFormat::PDF_417, "pdf417", "6034928155207716", 400, 120),
            (BarcodeFormat::DATA_MATRIX, "datamatrix", "6034928155207716", 160, 160),
            (BarcodeFormat::AZTEC, "azteccode", "6034928155207716", 180, 180),
        ] {
            let (luma, w, h) = page(format, text, bw, bh);
            use base64::Engine;
            let found = read_base64(&base64::engine::general_purpose::STANDARD.encode(&luma), w, h);
            assert_eq!(found, Some(Barcode { kind: kind.into(), text: text.into() }), "{kind}");
        }
    }

    #[test]
    fn a_picture_without_a_barcode_or_a_wrong_one_gives_nothing() {
        let (mut luma, w, h) = page(BarcodeFormat::CODE_128, "12345678", 400, 90);
        // Paint the card blank again.
        for y in 260..560 {
            for x in 40..500 {
                luma[y * w + x] = 255;
            }
        }
        assert_eq!(read(&luma, w, h), None);
        // Sizes that don't match the bytes, or are absurd.
        assert_eq!(read(&luma, w + 1, h), None);
        assert_eq!(read(&luma[..100], 10, 10), None);
        assert_eq!(read(&[], 0, 0), None);
        assert_eq!(read_base64("not base64!", 20, 20), None);
        assert_eq!(read(&vec![0u8; MAX_PIXELS + 3000], 3000, MAX_PIXELS / 3000 + 1), None);
    }
}

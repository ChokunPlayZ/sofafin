//! BlurHash placeholder decoding.

use std::f64::consts::PI;

const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn base83(text: &[u8]) -> Option<usize> {
    text.iter().try_fold(0, |total, c| Some(total * 83 + ALPHABET.iter().position(|a| a == c)?))
}

fn linear(value: usize) -> f64 {
    let s = value as f64 / 255.0;
    if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
}

fn srgb(value: f64) -> u8 {
    let v = value.clamp(0.0, 1.0);
    (255.0 * if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }).round() as u8
}

/// Decodes to tightly packed RGB, or `None` for an invalid hash.
pub fn decode(hash: &str, width: usize, height: usize) -> Option<Vec<u8>> {
    let hash = hash.as_bytes();
    if !(6..=166).contains(&hash.len()) {
        return None;
    }
    let flag = base83(&hash[..1])?;
    if flag > 80 {
        return None;
    }
    let (nx, ny) = (flag % 9 + 1, flag / 9 + 1);
    if hash.len() != 4 + 2 * nx * ny {
        return None;
    }
    let maximum = (base83(&hash[1..2])? + 1) as f64 / 166.0;
    let dc = base83(&hash[2..6])?;
    if dc > 0xff_ffff {
        return None;
    }
    let mut coefficients = vec![[linear(dc >> 16), linear(dc >> 8 & 255), linear(dc & 255)]];
    for pair in hash[6..].chunks(2) {
        let value = base83(pair)?;
        if value >= 19 * 19 * 19 {
            return None;
        }
        coefficients.push([value / 361, value / 19 % 19, value % 19].map(|channel| {
            let v = (channel as f64 - 9.0) / 9.0;
            (v * v).copysign(v) * maximum
        }));
    }
    let basis = |size: usize, count: usize| -> Vec<Vec<f64>> {
        let wave = |at: usize, n: usize| (PI * at as f64 * n as f64 / size as f64).cos();
        (0..size).map(|at| (0..count).map(|n| wave(at, n)).collect()).collect()
    };
    let (columns, rows) = (basis(width, nx), basis(height, ny));
    let mut pixels = Vec::with_capacity(width * height * 3);
    for row in &rows {
        for column in &columns {
            let mut color = [0.0; 3];
            for (j, wave_y) in row.iter().enumerate() {
                for (i, wave_x) in column.iter().enumerate() {
                    for (sum, value) in color.iter_mut().zip(coefficients[i + j * nx]) {
                        *sum += value * wave_x * wave_y;
                    }
                }
            }
            pixels.extend(color.map(srgb));
        }
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_rejects_invalid_hashes() {
        let black = decode("000000", 32, 24).unwrap();
        assert_eq!(black.len(), 32 * 24 * 3);
        assert!(black.iter().all(|&b| b == 0));
        let sample = decode("LEHV6nWB2yk8pyo0adR*.7kCMdnj", 32, 24).unwrap();
        assert_ne!(sample[..3], sample[(12 * 32 + 16) * 3..][..3]);
        for invalid in ["", "abc", "00000!", "~00000", "00~~~~", "LEHV6nWB2yk8pyo0adR*.7kCMdn!", "é00000"] {
            assert!(decode(invalid, 32, 24).is_none(), "{invalid}");
        }
    }
}

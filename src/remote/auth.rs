use std::fmt;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const DEVICE_TOKENS_KEY: &str = "remote_device_tokens";
pub const PAIRING_MINUTES: i64 = 10;
pub const MAX_WRONG_CODES: u32 = 5;
pub const MAX_DEVICE_NAME_CHARS: usize = 40;

const CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const RANDOM_UUID_BYTES: [usize; 8] = [0, 1, 2, 3, 4, 5, 9, 10];

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

pub fn sha256_hex(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeCheck {
    Accepted,
    Wrong,
    TooManyAttempts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStatus {
    Ready {
        code: Secret,
        expires_at: DateTime<Utc>,
    },
    Expired,
    Locked,
}

#[derive(Debug, Clone)]
pub struct PairingCode {
    code: Secret,
    created_at: DateTime<Utc>,
    wrong_codes: u32,
}

impl PairingCode {
    pub fn generate(now: DateTime<Utc>) -> Self {
        let random = Uuid::new_v4().into_bytes();
        let code: String = RANDOM_UUID_BYTES
            .iter()
            .map(|&i| char::from(CODE_ALPHABET[usize::from(random[i] & 31)]))
            .collect();
        Self {
            code: Secret::new(code),
            created_at: now,
            wrong_codes: 0,
        }
    }

    pub fn code(&self) -> &Secret {
        &self.code
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.created_at + Duration::minutes(PAIRING_MINUTES)
    }

    pub fn is_live(&self, now: DateTime<Utc>) -> bool {
        now >= self.created_at && now < self.expires_at()
    }

    pub fn is_locked(&self) -> bool {
        self.wrong_codes >= MAX_WRONG_CODES
    }

    pub fn status(&self, now: DateTime<Utc>) -> PairingStatus {
        if self.is_locked() {
            PairingStatus::Locked
        } else if self.is_live(now) {
            PairingStatus::Ready {
                code: self.code.clone(),
                expires_at: self.expires_at(),
            }
        } else {
            PairingStatus::Expired
        }
    }

    pub fn check(&mut self, given: &Secret, now: DateTime<Utc>) -> CodeCheck {
        if self.is_locked() {
            return CodeCheck::TooManyAttempts;
        }
        if !self.is_live(now) {
            return CodeCheck::Wrong;
        }
        let given = given.expose().trim().to_ascii_uppercase();
        if sha256_hex(&[&given]) == sha256_hex(&[self.code.expose()]) {
            return CodeCheck::Accepted;
        }
        self.wrong_codes += 1;
        CodeCheck::Wrong
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevice {
    pub id: Uuid,
    pub name: String,
    pub token_hash: String,
    pub paired_at: DateTime<Utc>,
}

impl PairedDevice {
    pub fn pair(name: &str, now: DateTime<Utc>) -> (Self, Secret) {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let device = Self {
            id: Uuid::new_v4(),
            name: clean_device_name(name),
            token_hash: sha256_hex(&[&token]),
            paired_at: now,
        };
        (device, Secret::new(token))
    }
}

pub fn find_device<'a>(devices: &'a [PairedDevice], token: &Secret) -> Option<&'a PairedDevice> {
    let hash = sha256_hex(&[token.expose()]);
    devices.iter().find(|d| d.token_hash == hash)
}

fn clean_device_name(name: &str) -> String {
    let clean: String = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DEVICE_NAME_CHARS)
        .collect();
    if clean.is_empty() {
        "Unnamed device".to_string()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_has_eight_unambiguous_characters_and_differs_each_time() {
        let now = Utc::now();
        let first = PairingCode::generate(now);
        let second = PairingCode::generate(now);

        assert_eq!(first.code().expose().len(), 8);
        assert!(first
            .code()
            .expose()
            .bytes()
            .all(|b| CODE_ALPHABET.contains(&b)));
        assert_ne!(first.code(), second.code());
    }

    #[test]
    fn code_is_accepted_in_lower_case_and_with_spaces_around_it() {
        let now = Utc::now();
        let mut pairing = PairingCode::generate(now);
        let typed = format!(" {} ", pairing.code().expose().to_lowercase());

        assert_eq!(pairing.check(&Secret::new(typed), now), CodeCheck::Accepted);
    }

    #[test]
    fn expired_code_is_refused() {
        let now = Utc::now();
        let mut pairing = PairingCode::generate(now);
        let code = pairing.code().clone();
        let last_moment = now + Duration::minutes(PAIRING_MINUTES) - Duration::seconds(1);

        assert!(pairing.is_live(last_moment));
        assert_eq!(
            pairing.check(&code, now + Duration::minutes(PAIRING_MINUTES)),
            CodeCheck::Wrong
        );
    }

    #[test]
    fn sixth_attempt_is_refused_even_with_the_right_code() {
        let now = Utc::now();
        let mut pairing = PairingCode::generate(now);
        let code = pairing.code().clone();
        for _ in 0..MAX_WRONG_CODES {
            assert_eq!(pairing.check(&Secret::new("WRONG"), now), CodeCheck::Wrong);
        }

        assert!(pairing.is_locked());
        assert_eq!(pairing.check(&code, now), CodeCheck::TooManyAttempts);
    }

    #[test]
    fn tries_on_an_expired_code_do_not_lock_it() {
        let now = Utc::now();
        let mut pairing = PairingCode::generate(now);
        let code = pairing.code().clone();
        let late = pairing.expires_at();
        for _ in 0..=MAX_WRONG_CODES {
            assert_eq!(pairing.check(&code, late), CodeCheck::Wrong);
        }
        assert_eq!(pairing.status(late), PairingStatus::Expired);
    }

    #[test]
    fn token_is_64_hex_characters_and_only_its_hash_is_kept() {
        let (device, token) = PairedDevice::pair("Phone", Utc::now());

        assert_eq!(token.expose().len(), 64);
        assert!(token.expose().bytes().all(|b| b.is_ascii_hexdigit()));
        let stored = serde_json::to_string(&device).unwrap();
        assert!(!stored.contains(token.expose()));
        assert_eq!(
            find_device(std::slice::from_ref(&device), &token),
            Some(&device)
        );
        assert_eq!(find_device(&[device], &Secret::new("other")), None);
    }

    #[test]
    fn device_name_is_one_short_line() {
        let long = format!("My\nphone\t{}\u{7}", "x".repeat(100));
        let (device, _) = PairedDevice::pair(&long, Utc::now());
        assert!(device.name.starts_with("My phone x"));
        assert_eq!(device.name.chars().count(), MAX_DEVICE_NAME_CHARS);

        let (blank, _) = PairedDevice::pair(" \n ", Utc::now());
        assert_eq!(blank.name, "Unnamed device");
    }

    #[test]
    fn secrets_are_hidden_in_debug_output() {
        let pairing = PairingCode::generate(Utc::now());
        let shown = format!("{pairing:?}");
        assert!(!shown.contains(pairing.code().expose()), "got: {shown}");
    }
}

use std::io::Cursor;

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign::{KeyPair, PublicKeyBox};

/// A throwaway key pair made for a test; no key is kept anywhere.
pub struct Signer {
    pair: KeyPair,
}

impl Signer {
    pub fn new() -> Self {
        Self {
            pair: KeyPair::generate_unencrypted_keypair().unwrap(),
        }
    }

    /// The `.key.pub` text, as `cargo tauri signer generate` writes it.
    pub fn public_key(&self) -> String {
        let text: PublicKeyBox = self.pair.pk.to_box().unwrap();
        STANDARD.encode(text.into_string())
    }

    /// The `.sig` text, as `cargo tauri build` writes it.
    pub fn sign(&self, data: &[u8]) -> String {
        let signature = minisign::sign(
            Some(&self.pair.pk),
            &self.pair.sk,
            Cursor::new(data),
            Some("timestamp:1800000000\tfile:installer"),
            None,
        )
        .unwrap();
        STANDARD.encode(signature.into_string())
    }
}

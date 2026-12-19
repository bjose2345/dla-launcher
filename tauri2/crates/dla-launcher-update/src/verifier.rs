use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use dla_application::launcher_update::{LauncherInstallerVerifier, VerifyFailure};
use dla_domain::launcher_update::LauncherRelease;
use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

const READ: usize = 1 << 20;

/// Accepts an installer only with the release list's size and SHA-256 and
/// a signature by the DLA update key. Without a key it accepts none.
pub struct InstallerVerifier {
    key: Option<PublicKey>,
}

impl InstallerVerifier {
    /// `public_key` is the text of the `.key.pub` file `cargo tauri signer
    /// generate` wrote: base64 of a minisign public key.
    pub fn new(public_key: Option<&str>) -> Self {
        let key = public_key
            .and_then(decode_text)
            .and_then(|text| PublicKey::decode(&text).ok());
        Self { key }
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }
}

impl LauncherInstallerVerifier for InstallerVerifier {
    fn verify(&self, installer: &Path, release: &LauncherRelease) -> Result<(), VerifyFailure> {
        let metadata = fs::metadata(installer).map_err(|error| match error.kind() {
            ErrorKind::NotFound => VerifyFailure::Missing,
            _ => VerifyFailure::Unreadable,
        })?;
        if !metadata.is_file() {
            return Err(VerifyFailure::Missing);
        }
        if metadata.len() != release.size {
            return Err(VerifyFailure::Contents);
        }
        let signature = decode_text(&release.signature)
            .and_then(|text| Signature::decode(&text).ok())
            .ok_or(VerifyFailure::Signature)?;
        // Tauri signs a BLAKE2b hash of the file, so the file is read once,
        // in pieces, for both checks.
        let mut signed = self
            .key
            .as_ref()
            .ok_or(VerifyFailure::Signature)?
            .verify_stream(&signature)
            .map_err(|_| VerifyFailure::Signature)?;
        let mut hasher = Sha256::new();
        let mut file = File::open(installer).map_err(|_| VerifyFailure::Unreadable)?;
        let mut buffer = vec![0; READ];
        loop {
            let count = file
                .read(&mut buffer)
                .map_err(|_| VerifyFailure::Unreadable)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            signed.update(&buffer[..count]);
        }
        if hex::encode(hasher.finalize()) != release.sha256 {
            return Err(VerifyFailure::Contents);
        }
        signed.finalize().map_err(|_| VerifyFailure::Signature)
    }
}

fn decode_text(encoded: &str) -> Option<String> {
    String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signer::Signer;

    fn release(data: &[u8], signature: String) -> LauncherRelease {
        LauncherRelease {
            version: "0.1.0-alpha.10".into(),
            remote_path: "/releases/dla-launcher/0.1.0-alpha.10/installer.deb".into(),
            file_name: "installer.deb".into(),
            size: data.len() as u64,
            sha256: hex::encode(Sha256::digest(data)),
            signature,
        }
    }

    fn installer(data: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("installer.deb");
        fs::write(&path, data).unwrap();
        (folder, path)
    }

    #[test]
    fn accepts_an_installer_signed_with_the_built_in_key() {
        let signer = Signer::new();
        let data = vec![7u8; 3 * READ + 17];
        let (_folder, path) = installer(&data);
        let verifier = InstallerVerifier::new(Some(&signer.public_key()));
        assert!(verifier.has_key());
        assert_eq!(
            verifier.verify(&path, &release(&data, signer.sign(&data))),
            Ok(())
        );
    }

    #[test]
    fn refuses_a_wrong_size_hash_or_signature() {
        let signer = Signer::new();
        let other = Signer::new();
        let data = b"installer bytes".to_vec();
        let (_folder, path) = installer(&data);
        let verifier = InstallerVerifier::new(Some(&signer.public_key()));
        let good = release(&data, signer.sign(&data));

        let longer = LauncherRelease {
            size: good.size + 1,
            ..good.clone()
        };
        assert_eq!(
            verifier.verify(&path, &longer),
            Err(VerifyFailure::Contents)
        );
        let wrong_hash = LauncherRelease {
            sha256: "0".repeat(64),
            ..good.clone()
        };
        assert_eq!(
            verifier.verify(&path, &wrong_hash),
            Err(VerifyFailure::Contents)
        );
        let foreign = LauncherRelease {
            signature: other.sign(&data),
            ..good.clone()
        };
        assert_eq!(
            verifier.verify(&path, &foreign),
            Err(VerifyFailure::Signature)
        );
        let of_other_bytes = LauncherRelease {
            signature: signer.sign(b"something else"),
            ..good.clone()
        };
        assert_eq!(
            verifier.verify(&path, &of_other_bytes),
            Err(VerifyFailure::Signature)
        );
        for unreadable in ["", "not base64!", "bm90IGEgc2lnbmF0dXJl"] {
            let broken = LauncherRelease {
                signature: unreadable.into(),
                ..good.clone()
            };
            assert_eq!(
                verifier.verify(&path, &broken),
                Err(VerifyFailure::Signature)
            );
        }
        assert_eq!(
            verifier.verify(&path.with_file_name("gone.deb"), &good),
            Err(VerifyFailure::Missing)
        );
    }

    #[test]
    fn without_a_key_nothing_is_accepted() {
        let signer = Signer::new();
        let data = b"installer bytes".to_vec();
        let (_folder, path) = installer(&data);
        for key in [None, Some(""), Some("bm90IGEga2V5")] {
            let verifier = InstallerVerifier::new(key);
            assert!(!verifier.has_key());
            assert_eq!(
                verifier.verify(&path, &release(&data, signer.sign(&data))),
                Err(VerifyFailure::Signature)
            );
        }
    }
}

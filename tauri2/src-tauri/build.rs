mod cef_runtime;

use std::{
    collections::hash_map::RandomState,
    env, fs,
    hash::{BuildHasher, Hasher},
    path::PathBuf,
    process::Command,
};

fn main() {
    // Which native picture this build plays video on, if any: the webview
    // window (`surface`), GStreamer over the Chromium page (`gstreamer`), or
    // none, when the page's own <video> element plays. One switch for the
    // code: `#[cfg(native_video_backend = "...")]`.
    println!(
        r#"cargo::rustc-check-cfg=cfg(native_video_backend, values("surface", "gstreamer", "none"))"#
    );
    let backend = if env::var_os("CARGO_FEATURE_GSTREAMER_VIDEO").is_some() {
        "gstreamer"
    } else if env::var_os("CARGO_FEATURE_CHROMIUM").is_some() {
        "none"
    } else {
        "surface"
    };
    println!("cargo::rustc-cfg=native_video_backend=\"{backend}\"");
    let manifest_directory =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    let package_path = manifest_directory.join("../../package.json");
    println!("cargo:rerun-if-changed={}", package_path.display());
    let package: serde_json::Value =
        serde_json::from_slice(&fs::read(&package_path).expect("read workspace package.json"))
            .expect("parse workspace package.json");
    let issue_url = package
        .pointer("/bugs/url")
        .and_then(serde_json::Value::as_str)
        .expect("package.json bugs.url must be configured");
    let version = package
        .get("version")
        .and_then(serde_json::Value::as_str)
        .expect("package.json version must be configured");
    println!("cargo:rustc-env=DLA_SUPPORT_ISSUES_URL={issue_url}");
    println!("cargo:rustc-env=DLA_LAUNCHER_VERSION={version}");
    println!("cargo:rerun-if-env-changed=DLA_BUILD_ID");
    let repository = manifest_directory.join("../..");
    let build_id = env::var("DLA_BUILD_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| git_build_id(&repository, version));
    println!("cargo:rustc-env=DLA_BUILD_ID={build_id}");
    embed_access_token(
        &manifest_directory,
        "DLA_LAUNCHER_ACCESS",
        "launcher-token.json",
    );
    embed_access_token(
        &manifest_directory,
        "DLA_LAUNCHER_OVERLAYS_ACCESS",
        "overlays-token.json",
    );
    let ca_path = env::var_os("DLA_LAUNCHER_OVERLAYS_CA_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_directory.join("../../state/overlays/ca.crt"));
    println!("cargo:rerun-if-env-changed=DLA_LAUNCHER_OVERLAYS_CA_FILE");
    println!("cargo:rerun-if-changed={}", ca_path.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("build output"));
    fs::write(
        out.join("overlays-ca.crt"),
        fs::read(ca_path).unwrap_or_default(),
    )
    .expect("write overlay CA");
    embed_license_files(&manifest_directory, &out);
    embed_update_key(&manifest_directory);
    if env::var_os("CARGO_FEATURE_CHROMIUM").is_some() {
        place_cef_runtime(&manifest_directory, &out);
    }
    tauri_build::build()
}

/// Without `CEF_PATH` the `cef` crate keeps its download in its own build
/// folder, which this script cannot know.
fn place_cef_runtime(manifest_directory: &std::path::Path, out: &std::path::Path) {
    println!("cargo:rerun-if-env-changed=CEF_PATH");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let Some(cef_path) = env::var_os("CEF_PATH").map(PathBuf::from) else {
        println!(
            "cargo:warning=CEF_PATH is not set; the CEF beside the program was not checked, and one without H.264 and AAC plays no MP4."
        );
        return;
    };
    let lock_path = manifest_directory.join("../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock_path.display());
    let lock_file = fs::read_to_string(&lock_path).expect("read the workspace's Cargo.lock");
    let architecture = env::var("CARGO_CFG_TARGET_ARCH").expect("target architecture");
    let Some(distribution) = cef_runtime::distribution(&cef_path, &lock_file, &architecture) else {
        println!(
            "cargo:warning=No CEF distribution under {} yet; build once more to put it beside the program.",
            cef_path.display()
        );
        println!("cargo:rerun-if-changed={}", cef_path.display());
        return;
    };
    let program = cef_runtime::program_folder(out).expect("the target folder of this build");
    for folder in [distribution.as_path(), program] {
        for name in ["archive.json", "libcef.so"] {
            println!("cargo:rerun-if-changed={}", folder.join(name).display());
        }
    }
    cef_runtime::place(&distribution, program)
        .expect("put the CEF distribution beside the program");
}

/// Builds in the public key that installers of new launcher versions must
/// be signed with (ADR 0100). The key is public; without one, the build
/// has its updates off.
fn embed_update_key(manifest_directory: &std::path::Path) {
    println!("cargo:rerun-if-env-changed=DLA_LAUNCHER_UPDATE_KEY_FILE");
    let path = env::var_os("DLA_LAUNCHER_UPDATE_KEY_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_directory.join("../../tauri2/certs/update-key.pub"));
    println!("cargo:rerun-if-changed={}", path.display());
    let Ok(key) = fs::read_to_string(&path) else {
        println!(
            "cargo:warning=No update key at {}; launcher updates are off in this build.",
            path.display()
        );
        return;
    };
    let key = key.trim();
    assert!(
        !key.is_empty()
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte)),
        "{} is not a `cargo tauri signer` public key",
        path.display()
    );
    println!("cargo:rustc-env=DLA_LAUNCHER_UPDATE_KEY={key}");
}

/// Compiles the license texts of the programs a package installs with the
/// launcher into it, for About (ADR 0097). The fetched files are not in
/// source control: a development build goes without a missing one, a
/// release build stops.
fn embed_license_files(manifest_directory: &std::path::Path, out: &std::path::Path) {
    let tauri2 = manifest_directory.join("../../tauri2");
    let files: &[(&str, &str)] = match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => &[
            ("7-zip", "src-tauri/binaries/7zip/windows/License.txt"),
            ("cloudflared", "src-tauri/binaries/cloudflared/LICENSE"),
            ("jmnedict", "crates/dla-translator/data/JMnedict-NOTICE.txt"),
        ],
        Ok("linux") => &[
            ("7-zip", "src-tauri/binaries/7zip/linux/License.txt"),
            ("cloudflared", "src-tauri/binaries/cloudflared/LICENSE"),
            ("jmnedict", "crates/dla-translator/data/JMnedict-NOTICE.txt"),
            ("gamescope", "src-tauri/binaries/gamescope/LICENSE"),
            (
                "gamescope-third-party",
                "src-tauri/binaries/gamescope/THIRD-PARTY-LICENSES.txt",
            ),
        ],
        _ => &[],
    };
    let release = env::var("PROFILE").as_deref() == Ok("release");
    let mut entries = String::new();
    for (name, relative) in files {
        let path = tauri2.join(relative);
        println!("cargo:rerun-if-changed={}", path.display());
        if path.is_file() {
            let path = path.to_str().expect("license file path is UTF-8");
            entries.push_str(&format!("    ({name:?}, include_str!({path:?})),\n"));
        } else if release {
            panic!(
                "tauri2/{relative} is missing: a release build carries the license texts of every included program; fetch or build it with tauri2/scripts first"
            );
        } else {
            println!(
                "cargo:warning=No license text at tauri2/{relative}; About shows no License button for it in this build."
            );
        }
    }
    fs::write(
        out.join("license_files.rs"),
        format!("pub(crate) const LICENSE_FILES: &[(&str, &str)] = &[\n{entries}];\n"),
    )
    .expect("write license file table");
}

/// Embeds the launcher's Cloudflare Access service token for the downloads
/// route from a private file that never enters source control. The value is
/// masked only so it is not plain text in the binary; anyone holding the app
/// can recover it, so the SFTPGo account remains the real access control.
fn embed_access_token(manifest_directory: &std::path::Path, prefix: &str, filename: &str) {
    let token_file = format!("{prefix}_TOKEN_FILE");
    println!("cargo:rerun-if-env-changed={token_file}");
    let path = env::var_os(token_file)
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_directory.join("../../state/tunnel").join(filename));
    println!("cargo:rerun-if-changed={}", path.display());
    let Ok(data) = fs::read(&path) else {
        println!(
            "cargo:warning=No {prefix} token at {}; this route is unavailable in this build.",
            path.display()
        );
        return;
    };
    let value: serde_json::Value =
        serde_json::from_slice(&data).expect("the access token file is JSON");
    let field = |name: &str| {
        value[name]
            .as_str()
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| panic!("the access token file has no {name}"))
            .to_owned()
    };
    let plain = serde_json::to_vec(&serde_json::json!({
        "hostname": field("hostname"),
        "client_id": field("client_id"),
        "client_secret": field("client_secret"),
    }))
    .expect("serializable token");
    let key = random_bytes(plain.len());
    let masked: Vec<u8> = plain
        .iter()
        .zip(&key)
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    println!(
        "cargo:rustc-env={prefix}_BLOB={}{}",
        hex(&key),
        hex(&masked)
    );
}

fn random_bytes(length: usize) -> Vec<u8> {
    let state = RandomState::new();
    let mut bytes = Vec::with_capacity(length + 8);
    let mut counter = 0u64;
    while bytes.len() < length {
        let mut hasher = state.build_hasher();
        hasher.write_u64(counter);
        bytes.extend_from_slice(&hasher.finish().to_le_bytes());
        counter += 1;
    }
    bytes.truncate(length);
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn git_build_id(repository: &std::path::Path, fallback: &str) -> String {
    let Ok(output) = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(repository)
        .output()
    else {
        return fallback.to_owned();
    };
    if !output.status.success() {
        return fallback.to_owned();
    }
    let revision = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if revision.is_empty() {
        fallback.to_owned()
    } else {
        revision
    }
}

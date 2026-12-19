use serde::{Deserialize, Serialize};

use crate::installation::InstallationId;

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct DeliveryJobId(pub String);

/// One archive of the catalog release being installed. The remote path is
/// known once the archive has been found on the DLA server by its SHA-256.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryArchive {
    /// The catalog archive name, which multipart volumes need on disk.
    pub file_name: String,
    pub size: u64,
    /// Lowercase hexadecimal.
    pub sha256: String,
    pub remote_path: Option<String>,
    /// Downloaded, verified and renamed to `file_name`.
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Queued,
    Downloading,
    Installing,
    Paused,
    Installed,
    /// The archives are in the Library but need a decision before Play.
    NeedsReview,
    Failed,
    Cancelled,
}

impl DeliveryStatus {
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Installed | Self::NeedsReview | Self::Failed | Self::Cancelled
        )
    }
}

/// Why a job stopped, as a stable code the interface localizes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryProblem {
    SignInRequired,
    Credentials,
    /// The archive ended the kept sign-in: signed out, expired, or ended
    /// from another device. The member signs in again with the password.
    SignInEnded,
    /// The archive does not accept the account right now, such as while a
    /// membership renews. The kept sign-in stays and is tried again later.
    AccountRefused,
    TooManyAttempts,
    Unreachable,
    /// The catalog release has no complete set of archives with SHA-256
    /// values, or the server does not hold them.
    NotInArchive,
    /// The account may not read it, such as a translation for Elite members.
    Forbidden,
    /// The account's monthly download allowance is used up.
    Allowance,
    /// The account is already downloading from another device.
    Busy,
    DiskSpace,
    /// A downloaded archive did not match its expected SHA-256.
    Corrupt,
    InstallFolder,
    Install,
    Unavailable,
    /// An add-on whose base is not installed and is not being installed
    /// (ADR 0107). Nothing of it is unpacked; Try again goes on once the
    /// base is installed.
    NeedsBase,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryJob {
    pub id: DeliveryJobId,
    pub work_code: String,
    /// The work's release date, which suggests the archive month to search.
    pub release_date: String,
    pub version: String,
    pub update_date: String,
    pub archives: Vec<DeliveryArchive>,
    /// The parent folder installations are prepared into.
    pub install_folder: String,
    pub status: DeliveryStatus,
    pub received_bytes: u64,
    pub problem: Option<DeliveryProblem>,
    pub detail: Option<String>,
    pub installation_id: Option<InstallationId>,
    /// Set for a job that brings an installed work to its newer release.
    #[serde(default)]
    pub update: Option<GameUpdateRequest>,
    /// The job downloads into a folder of its own, because the Library uses
    /// files in the work's usual staging folder. Jobs stored before there was
    /// a choice use the usual folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_folder: bool,
    /// The Library entry the job's own reading of its archives made, kept
    /// from the moment it is made, before anything is unpacked: a run cut
    /// short finishes it instead of making another, and a cancel takes it
    /// away again while the player has done nothing with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<InstallationId>,
    pub created_at: String,
    pub updated_at: String,
}

/// An installed work to bring to the newer release a job downloads. The new
/// version goes into a folder of its own beside the one in use, which is
/// kept or deleted once the new one is in place.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameUpdateRequest {
    pub installation_id: InstallationId,
    pub keep_old: bool,
}

impl DeliveryJob {
    pub fn total_bytes(&self) -> u64 {
        self.archives.iter().map(|archive| archive.size).sum()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryPhase {
    Locating,
    /// Re-reading a part saved earlier before continuing it.
    Checking,
    Receiving,
    Verifying,
    /// Extracting the archives into the install folder.
    Unpacking,
    Installing,
}

/// Transient progress of the running job, published to the interface.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryProgress {
    pub job_id: DeliveryJobId,
    pub work_code: String,
    pub phase: DeliveryPhase,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

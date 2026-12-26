use std::sync::Arc;

use dla_application::subtitle_packs::{
    FetchedSubtitlePack, KeptSubtitlePack, ListedSubtitlePack, PublishedSubtitlePacks,
    SubtitlePackCache, SubtitlePackError,
};

/// The Archive's subtitle packs (ADR 0111), with what goes wrong written to
/// the log; the player is shown only what can be acted on.
pub struct LoggedPublishedSubtitles(pub Arc<dyn PublishedSubtitlePacks>);

impl PublishedSubtitlePacks for LoggedPublishedSubtitles {
    fn listed(&self, work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError> {
        let listed = self.0.listed(work);
        if let Err(error @ SubtitlePackError::Unavailable(_)) = &listed {
            log::warn!(
                target: "dla::subtitles",
                "event=subtitle_pack_list_failed work_code={work} error={error}"
            );
        }
        listed
    }

    fn download(&self, work: &str, day: &str) -> Result<FetchedSubtitlePack, SubtitlePackError> {
        let downloaded = self.0.download(work, day);
        match &downloaded {
            Ok(pack) => log::info!(
                target: "dla::subtitles",
                "event=subtitle_pack_downloaded work_code={work} day={day} made={} reviewed={} bytes={}",
                pack.manifest.made,
                pack.manifest.reviewed,
                pack.zip.len()
            ),
            Err(error) => log::warn!(
                target: "dla::subtitles",
                "event=subtitle_pack_download_failed work_code={work} day={day} error={error}"
            ),
        }
        downloaded
    }
}

pub struct LoggedSubtitleCache(pub Arc<dyn SubtitlePackCache>);

impl SubtitlePackCache for LoggedSubtitleCache {
    fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError> {
        let kept = self.0.kept(work);
        if let Err(error) = &kept {
            log::warn!(
                target: "dla::subtitles",
                "event=subtitle_pack_cache_read_failed work_code={work} error={error}"
            );
        }
        kept
    }

    fn keep(&self, pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError> {
        let kept = self.0.keep(pack);
        if let Err(error) = &kept {
            log::warn!(
                target: "dla::subtitles",
                "event=subtitle_pack_unpack_failed work_code={} day={} error={error}",
                pack.manifest.work,
                pack.manifest.version
            );
        }
        kept
    }
}

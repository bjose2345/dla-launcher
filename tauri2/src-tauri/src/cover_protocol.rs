use dla_application::catalog_artwork::CatalogArtworkError;
use percent_encoding::percent_decode_str;
use tauri::{
    AppHandle, Manager,
    http::{
        Method, Request, Response, StatusCode, Uri,
        header::{ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE},
    },
};

use crate::commands::AppState;

const PROTOCOL: &str = "dla-cover";
const HOST: &str = "dla-cover.localhost";

pub fn respond(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    match response(app, &request) {
        Ok(response) => response,
        Err(error) => error_response(error),
    }
}

fn response(
    app: &AppHandle,
    request: &Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, CatalogArtworkError> {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return Err(CatalogArtworkError::InvalidSource);
    }
    let source_url = parse_source_url(request)?;
    let state = app.state::<AppState>();
    let asset = state.cover_cache.load(&source_url)?;
    let builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, asset.media_type.content_type())
        .header(CONTENT_LENGTH, asset.bytes.len())
        .header(ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(CACHE_CONTROL, "private, max-age=3600")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("X-DLA-Cover-Cache", asset.cache_status.as_str());
    if request.method() == Method::HEAD {
        return builder
            .body(Vec::new())
            .map_err(|error| CatalogArtworkError::Storage(error.to_string()));
    }
    builder
        .body(asset.bytes)
        .map_err(|error| CatalogArtworkError::Storage(error.to_string()))
}

fn parse_source_url(request: &Request<Vec<u8>>) -> Result<String, CatalogArtworkError> {
    source_from_path(request.uri().path(), request.uri().query())
}

/// The catalog address inside an address the page holds for this protocol,
/// in the form each runtime gives it: `dla-cover://localhost/<source>`
/// (WebKitGTK, macOS) or `http(s)://dla-cover.localhost/<source>` (WebView2,
/// Android, CEF). Any other address is returned as it is: the cover cache's
/// own check of the source decides what is read.
pub fn catalog_source(address: &str) -> Result<String, CatalogArtworkError> {
    let Ok(uri) = address.parse::<Uri>() else {
        return Ok(address.to_owned());
    };
    let ours = match (uri.scheme_str(), uri.host()) {
        (Some(scheme), Some(host)) if scheme.eq_ignore_ascii_case(PROTOCOL) => {
            host.eq_ignore_ascii_case("localhost")
        }
        (Some(scheme), Some(host))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            host.eq_ignore_ascii_case(HOST)
        }
        _ => false,
    };
    if !ours {
        return Ok(address.to_owned());
    }
    if uri.port().is_some() {
        return Err(CatalogArtworkError::InvalidSource);
    }
    source_from_path(uri.path(), uri.query())
}

fn source_from_path(path: &str, query: Option<&str>) -> Result<String, CatalogArtworkError> {
    if query.is_some() {
        return Err(CatalogArtworkError::InvalidSource);
    }
    let encoded = path.trim_start_matches('/');
    if encoded.is_empty() || encoded.contains('/') {
        return Err(CatalogArtworkError::InvalidSource);
    }
    percent_decode_str(encoded)
        .decode_utf8()
        .map(|value| value.into_owned())
        .map_err(|_| CatalogArtworkError::InvalidSource)
}

fn error_response(error: CatalogArtworkError) -> Response<Vec<u8>> {
    let status = match error {
        CatalogArtworkError::InvalidSource => StatusCode::BAD_REQUEST,
        CatalogArtworkError::SourceNotAllowed => StatusCode::FORBIDDEN,
        CatalogArtworkError::NotFound => StatusCode::NOT_FOUND,
        CatalogArtworkError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        CatalogArtworkError::UnsupportedImage => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        CatalogArtworkError::SourceUnavailable(_) => StatusCode::BAD_GATEWAY,
        CatalogArtworkError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    log::warn!(target: "dla::cover_cache", "event=cover_request_failed status={}", status.as_u16());
    Response::builder()
        .status(status)
        .header(CONTENT_LENGTH, 0)
        .header(CACHE_CONTROL, "no-store")
        .header(ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header("X-Content-Type-Options", "nosniff")
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use dla_application::catalog_artwork::CatalogArtworkCacheStatus;

    use super::*;

    #[test]
    fn decodes_the_opaque_source_locator() {
        let request = Request::builder()
            .uri("dla-cover://localhost/https%3A%2F%2Fimg.dlsite.jp%2Fcover.webp%3Fv%3D2")
            .body(Vec::new())
            .unwrap();

        assert_eq!(
            parse_source_url(&request).unwrap(),
            "https://img.dlsite.jp/cover.webp?v=2"
        );
    }

    #[test]
    fn rejects_extra_protocol_path_segments_and_queries() {
        for uri in [
            "dla-cover://localhost/encoded/extra",
            "dla-cover://localhost/encoded?source=other",
        ] {
            let request = Request::builder().uri(uri).body(Vec::new()).unwrap();
            assert!(matches!(
                parse_source_url(&request),
                Err(CatalogArtworkError::InvalidSource)
            ));
        }
    }

    #[test]
    fn reads_the_catalog_address_in_the_page_form_of_each_runtime() {
        let source = "https://img.dlsite.jp/modpub/images2/work/doujin/RJ00000101_img_main.jpg";
        let encoded = "https%3A%2F%2Fimg.dlsite.jp%2Fmodpub%2Fimages2%2Fwork%2Fdoujin%2FRJ00000101_img_main.jpg";
        for address in [
            format!("dla-cover://localhost/{encoded}"),
            format!("http://dla-cover.localhost/{encoded}"),
            format!("https://dla-cover.localhost/{encoded}"),
            format!("HTTP://DLA-COVER.LOCALHOST/{encoded}"),
        ] {
            assert_eq!(catalog_source(&address).unwrap(), source, "{address}");
        }
        assert_eq!(catalog_source(source).unwrap(), source);
        for other in [
            "http://img.dlsite.jp/cover.jpg",
            "http://dla-media.localhost/https%3A%2F%2Fimg.dlsite.jp%2Fcover.jpg",
            "not an address",
        ] {
            assert_eq!(catalog_source(other).unwrap(), other);
        }
        for broken in [
            format!("http://dla-cover.localhost/{encoded}/extra"),
            format!("http://dla-cover.localhost/{encoded}?source=other"),
            format!("http://dla-cover.localhost:8080/{encoded}"),
            "dla-cover://localhost/".to_owned(),
            "http://dla-cover.localhost/%FF".to_owned(),
        ] {
            assert!(
                matches!(
                    catalog_source(&broken),
                    Err(CatalogArtworkError::InvalidSource)
                ),
                "{broken}"
            );
        }
    }

    #[test]
    fn cache_status_header_values_are_stable() {
        assert_eq!(CatalogArtworkCacheStatus::Hit.as_str(), "hit");
        assert_eq!(CatalogArtworkCacheStatus::Miss.as_str(), "miss");
        assert_eq!(
            CatalogArtworkCacheStatus::Revalidated.as_str(),
            "revalidated"
        );
        assert_eq!(CatalogArtworkCacheStatus::Stale.as_str(), "stale");
    }
}

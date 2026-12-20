//! Finding TikTok links in pasted text.

use crate::VideoRef;
use url::Url;

/// A link recognised in pasted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FoundLink {
    /// An ordinary TikTok video, which can become a Job.
    Video { video: VideoRef, url: String },
    /// A Short Drama episode, which isn't supported yet.
    ShortDrama { url: String },
}

/// Hosts that serve short share links (`https://vm.tiktok.com/<code>/`).
const SHORT_LINK_HOSTS: &[&str] = &["vm.tiktok.com", "vt.tiktok.com"];

/// Hosts that only serve Short Drama.
const SHORT_DRAMA_HOSTS: &[&str] = &["pinedrama.com"];

/// Path segments that mark a TikTok link as Short Drama rather than an
/// ordinary video. TikTok doesn't document these URLs; this list is a best
/// guess to be checked against real share links.
const SHORT_DRAMA_SEGMENTS: &[&str] = &["series", "drama", "minis", "playlet"];

/// Every recognised link in `text`, in order. Links may be separated by any
/// whitespace; anything that isn't a TikTok link is skipped.
pub(crate) fn find_links(text: &str) -> Vec<FoundLink> {
    text.split_whitespace().filter_map(parse_link).collect()
}

fn parse_link(token: &str) -> Option<FoundLink> {
    let url = Url::parse(token).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let short_drama = || {
        Some(FoundLink::ShortDrama {
            url: token.to_owned(),
        })
    };

    if is_host_or_subdomain(&host, SHORT_DRAMA_HOSTS) {
        return short_drama();
    }
    if !is_host_or_subdomain(&host, &["tiktok.com"]) {
        return None;
    }
    if segments
        .iter()
        .any(|s| SHORT_DRAMA_SEGMENTS.contains(&s.to_ascii_lowercase().as_str()))
    {
        return short_drama();
    }

    let video = match segments.as_slice() {
        [code] if SHORT_LINK_HOSTS.contains(&host.as_str()) => {
            VideoRef::ShortLink(format!("{host}/{code}"))
        }
        ["t", code] => VideoRef::ShortLink(format!("{host}/t/{code}")),
        [_user, "video", id] if is_video_id(id) => VideoRef::VideoId((*id).to_owned()),
        _ => return None,
    };
    Some(FoundLink::Video {
        video,
        url: token.to_owned(),
    })
}

fn is_host_or_subdomain(host: &str, domains: &[&str]) -> bool {
    domains
        .iter()
        .any(|d| host == *d || host.strip_suffix(d).is_some_and(|rest| rest.ends_with('.')))
}

fn is_video_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

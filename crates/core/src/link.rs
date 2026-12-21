//! Finding TikTok and YouTube links in pasted text.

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

/// Every recognised link in `text`, in order. Links may sit in any text:
/// next to Chinese characters, inside brackets or before punctuation, with or
/// without `https://`. Anything that isn't a TikTok link is skipped.
pub(crate) fn find_links(text: &str) -> Vec<FoundLink> {
    candidates(text)
        .iter()
        .filter_map(|c| parse_link(c))
        .collect()
}

/// A character that can be part of a link as people paste them. Brackets,
/// quotes and anything outside ASCII (CJK text and punctuation) end one.
fn is_link_char(c: char) -> bool {
    c.is_ascii_graphic()
        && !matches!(
            c,
            '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}' | '"' | '\'' | '`' | ',' | '\\'
        )
}

/// Domains a link without a scheme is recognised by.
const BARE_DOMAINS: &[&str] = &["tiktok.com", "pinedrama.com", "youtube.com", "youtu.be"];

/// Pieces of `text` that may be links, each starting with `http(s)://`.
fn candidates(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for run in text
        .split(|c: char| !is_link_char(c))
        .filter(|r| !r.is_empty())
    {
        let lower = run.to_ascii_lowercase();
        let starts: Vec<usize> = lower
            .match_indices("http")
            .map(|(i, _)| i)
            .filter(|&i| lower[i..].starts_with("http://") || lower[i..].starts_with("https://"))
            .collect();
        if starts.is_empty() {
            if let Some(bare) = bare_link(run) {
                found.push(format!("https://{}", trim_end(bare)));
            }
            continue;
        }
        for (n, &start) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(run.len());
            found.push(trim_end(&run[start..end]).to_owned());
        }
    }
    found
}

/// The link in `run` that starts with a host on one of [`BARE_DOMAINS`].
fn bare_link(run: &str) -> Option<&str> {
    let lower = run.to_ascii_lowercase();
    let at = BARE_DOMAINS
        .iter()
        .filter_map(|d| {
            let i = lower.find(d)?;
            lower[i + d.len()..].starts_with('/').then_some(i)
        })
        .min()?;
    let host_start = run[..at]
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .map_or(0, |i| i + 1);
    Some(&run[host_start..])
}

/// Drops sentence punctuation stuck to the end of a link.
fn trim_end(link: &str) -> &str {
    link.trim_end_matches(['.', ':', ';', '!', '?'])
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
    if let Some(id) = youtube_id(&url, &host, &segments) {
        return Some(FoundLink::Video {
            url: format!("https://www.youtube.com/watch?v={id}"),
            video: VideoRef::VideoId(id),
        });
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

/// The video ID of a YouTube link: `youtube.com/watch?v=<id>`,
/// `youtube.com/shorts/<id>` or `youtu.be/<id>`. IDs are 11 characters, so
/// they can't collide with TikTok's numeric IDs.
fn youtube_id(url: &Url, host: &str, segments: &[&str]) -> Option<String> {
    let id = if is_host_or_subdomain(host, &["youtu.be"]) {
        match segments {
            [id] => (*id).to_owned(),
            _ => return None,
        }
    } else if is_host_or_subdomain(host, &["youtube.com"]) {
        match segments {
            ["watch"] => url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned(),
            ["shorts" | "live" | "embed", id] => (*id).to_owned(),
            _ => return None,
        }
    } else {
        return None;
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

fn is_video_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

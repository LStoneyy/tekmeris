use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use scraper::{Html, Selector};

use crate::db::now_rfc3339;
use crate::sources::{ExtractedDocument, ExtractedPage};

const MAX_HTML_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpClass {
    Public,
    Loopback,
    Private,
    LinkLocal,
    CarrierGradeNat,
    Unspecified,
    Multicast,
}

impl IpClass {
    pub fn is_blocked(self) -> bool {
        !matches!(self, IpClass::Public)
    }
}

/// Classifies an IP address for the SSRF guard. Pure and table-tested:
/// no DNS, no I/O. Covers loopback, RFC1918 private ranges, link-local,
/// CGNAT (100.64/10), unspecified, multicast, and the IPv6 equivalents
/// including IPv4-mapped addresses.
pub fn classify_ip(ip: IpAddr) -> IpClass {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return classify_v4(mapped);
            }
            classify_v6(v6)
        }
    }
}

fn classify_v4(ip: Ipv4Addr) -> IpClass {
    let o = ip.octets();
    if ip.is_loopback() {
        IpClass::Loopback
    } else if ip.is_unspecified() {
        IpClass::Unspecified
    } else if ip.is_private() {
        IpClass::Private
    } else if o[0] == 100 && (o[1] & 0b1100_0000) == 64 {
        // 100.64.0.0/10
        IpClass::CarrierGradeNat
    } else if ip.is_link_local() {
        IpClass::LinkLocal
    } else if ip.is_multicast() {
        IpClass::Multicast
    } else {
        IpClass::Public
    }
}

/// Builds the IPv4 address embedded in two 16-bit IPv6 segments, as used
/// by the IPv4-compatible, 6to4 and NAT64 forms below.
fn embedded_v4(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
}

fn classify_v6(ip: Ipv6Addr) -> IpClass {
    let seg = ip.segments();
    if ip.is_loopback() {
        IpClass::Loopback
    } else if ip.is_unspecified() {
        IpClass::Unspecified
    } else if ip.is_multicast() {
        IpClass::Multicast
    } else if (seg[0] & 0xfe00) == 0xfc00 {
        // fc00::/7 unique local
        IpClass::Private
    } else if (seg[0] & 0xffc0) == 0xfe80 {
        // fe80::/10 link local
        IpClass::LinkLocal
    } else if seg[0] | seg[1] | seg[2] | seg[3] | seg[4] | seg[5] == 0 {
        // Deprecated IPv4-compatible form, ::a.b.c.d: the last 32 bits
        // are a plain IPv4 address, classified the same way. `::` and
        // `::1` are already handled above, so this is never them.
        classify_v4(embedded_v4(seg[6], seg[7]))
    } else if seg[0] == 0x2002 {
        // 6to4, 2002:AAAA:BBBB::/48: AAAA:BBBB is the embedded IPv4.
        classify_v4(embedded_v4(seg[1], seg[2]))
    } else if seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] | seg[3] | seg[4] | seg[5] == 0 {
        // NAT64 well-known prefix 64:ff9b::/96: the last 32 bits are the
        // embedded IPv4.
        classify_v4(embedded_v4(seg[6], seg[7]))
    } else {
        IpClass::Public
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("nur http/https-URLs werden unterstützt")]
    InvalidScheme,
    #[error("die Adresse zeigt auf ein internes/privates Netz und wird nicht abgerufen")]
    Blocked,
    #[error("zu viele Weiterleitungen")]
    TooManyRedirects,
    #[error("die Antwort ist zu groß")]
    TooLarge,
    #[error("der Abruf hat zu lange gedauert")]
    Timeout,
    #[error("Netzwerkfehler: {0}")]
    Network(String),
    #[error("der Server antwortete mit dem Fehlercode {0}")]
    HttpStatus(u16),
    #[error("die Adresse konnte nicht aufgelöst werden")]
    DnsFailure,
    #[error("Seite enthält kein PDF, obwohl eines erwartet wurde")]
    IsPdf { url: String },
    #[error("nicht unterstützter Inhaltstyp: {0}")]
    UnsupportedContentType(String),
    #[error("die Seite enthielt keinen nutzbaren Text")]
    NoContent,
}

#[derive(Debug, Clone)]
pub struct FetchOptions {
    /// Lets the loopback address through so tests can fetch from a local
    /// wiremock server. Every other blocked range stays blocked even
    /// with this set. Tests only; never set outside the test suite,
    /// since production traffic must never reach internal hosts (e.g.
    /// an unauthenticated local Zotero API on `localhost:23119`).
    pub allow_private: bool,
    pub max_redirects: u8,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            allow_private: false,
            max_redirects: MAX_REDIRECTS,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FetchedPage {
    pub final_url: String,
    pub title: Option<String>,
    pub markdown: String,
    pub text_blocks: ExtractedDocument,
    pub fetched_at: String,
    pub content_type: String,
}

/// Resolves `host:port` and returns one address that passed the SSRF
/// guard (or all of them did, when `allow_private` is set). Used so the
/// request can be pinned to the exact address that was validated,
/// closing the gap between the DNS check and the connection (otherwise a
/// malicious name server could answer differently on the real request).
async fn resolve_validated(
    host: &str,
    port: u16,
    allow_private: bool,
) -> Result<SocketAddr, FetchError> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| FetchError::DnsFailure)?
        .collect();
    if addrs.is_empty() {
        return Err(FetchError::DnsFailure);
    }
    for addr in &addrs {
        let class = classify_ip(addr.ip());
        // `allow_private` only lets tests reach a local wiremock server on
        // loopback; every other blocked range (RFC1918, link-local, CGNAT,
        // unspecified, multicast) stays blocked regardless, so a redirect
        // hop pointed at a real internal address is still caught even in
        // test mode.
        let bypassed = allow_private && class == IpClass::Loopback;
        if class.is_blocked() && !bypassed {
            return Err(FetchError::Blocked);
        }
    }
    Ok(addrs[0])
}

fn build_client(host: &str, addr: SocketAddr) -> Result<reqwest::Client, FetchError> {
    reqwest::Client::builder()
        .user_agent(crate::llm::http_client::user_agent())
        .default_headers({
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                reqwest::header::ACCEPT_LANGUAGE,
                reqwest::header::HeaderValue::from_static("de,en;q=0.8"),
            );
            headers
        })
        .redirect(reqwest::redirect::Policy::none())
        .resolve(host, addr)
        .timeout(TOTAL_TIMEOUT)
        .build()
        .map_err(|e| FetchError::Network(e.to_string()))
}

/// Does one HTTP GET at `url`, following redirects manually (each hop
/// re-validated and re-pinned by the SSRF guard) up to
/// `opts.max_redirects` times. Returns the final response together with
/// the URL it was actually fetched from.
async fn get_following_redirects(
    url: &str,
    opts: &FetchOptions,
) -> Result<(reqwest::Response, String), FetchError> {
    let mut current = url::Url::parse(url).map_err(|_| FetchError::InvalidScheme)?;
    for _ in 0..=opts.max_redirects {
        if current.scheme() != "http" && current.scheme() != "https" {
            return Err(FetchError::InvalidScheme);
        }
        let host = current
            .host_str()
            .ok_or(FetchError::InvalidScheme)?
            .to_string();
        let port = current
            .port_or_known_default()
            .ok_or(FetchError::InvalidScheme)?;
        let addr = resolve_validated(&host, port, opts.allow_private).await?;
        let client = build_client(&host, addr)?;

        let resp = client.get(current.clone()).send().await.map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::Network(e.to_string())
            }
        })?;

        if resp.status().is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| FetchError::Network("redirect without Location".into()))?;
            current = current
                .join(location)
                .map_err(|_| FetchError::Network("invalid redirect location".into()))?;
            continue;
        }

        // An error page must not be stored as if it were the content.
        if !resp.status().is_success() {
            return Err(FetchError::HttpStatus(resp.status().as_u16()));
        }

        return Ok((resp, current.to_string()));
    }
    Err(FetchError::TooManyRedirects)
}

/// Reads up to `max_bytes` of `resp`'s body, erroring out the moment that
/// is exceeded instead of buffering an unbounded amount first.
async fn read_capped_body(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    use futures_util::StreamExt;
    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::Network(e.to_string())
            }
        })?;
        buf.extend_from_slice(&chunk);
        if buf.len() > max_bytes {
            return Err(FetchError::TooLarge);
        }
    }
    Ok(buf)
}

/// Decodes a response body as text, honouring the charset in
/// `content_type` (falling back to a `<meta charset>`/`http-equiv`
/// sniff for HTML, then UTF-8).
fn decode_body(bytes: &[u8], content_type: &str) -> String {
    if let Some(label) = content_type.split("charset=").nth(1) {
        let label = label.trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    // Sniff a small prefix for an HTML meta charset before falling back
    // to UTF-8 (good enough: real meta tags sit in the first KB or so).
    let prefix = &bytes[..bytes.len().min(2048)];
    let prefix_text = String::from_utf8_lossy(prefix);
    if let Some(label) = sniff_meta_charset(&prefix_text) {
        if let Some(encoding) = encoding_rs::Encoding::for_label(label.as_bytes()) {
            let (text, _, _) = encoding.decode(bytes);
            return text.into_owned();
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn sniff_meta_charset(prefix: &str) -> Option<String> {
    let lower = prefix.to_ascii_lowercase();
    if let Some(idx) = lower.find("charset=") {
        let rest = &prefix[idx + "charset=".len()..];
        let label: String = rest
            .chars()
            .take_while(|c| !matches!(c, '"' | '\'' | ' ' | '>' | ';'))
            .collect();
        if !label.is_empty() {
            return Some(label);
        }
    }
    None
}

/// Strips boilerplate tags (`nav`, `footer`, `header`, `aside`, `script`,
/// `style`, `form`, `noscript`, `iframe`, `svg`) and keeps the `<article>`
/// or `<main>` element's content when there is one, otherwise the whole
/// `<body>`. A lightweight stand-in for a full readability algorithm.
fn extract_main_html(document: &str) -> String {
    let html = Html::parse_document(document);

    let boilerplate =
        Selector::parse("nav, footer, header, aside, script, style, form, noscript, iframe, svg")
            .unwrap();
    let boilerplate_ids: std::collections::HashSet<ego_tree::NodeId> = html
        .select(&boilerplate)
        .flat_map(|el| el.descendants().map(|d| d.id()))
        .collect();

    let main_selector = Selector::parse("article, main").unwrap();
    let root = html
        .select(&main_selector)
        .next()
        .map(|el| el.id())
        .or_else(|| {
            html.select(&Selector::parse("body").unwrap())
                .next()
                .map(|el| el.id())
        })
        .unwrap_or_else(|| html.tree.root().id());

    let mut out = String::new();
    if let Some(node) = html.tree.get(root) {
        render_excluding(node, &boilerplate_ids, &mut out);
    }
    out
}

fn render_excluding(
    node: ego_tree::NodeRef<scraper::node::Node>,
    excluded: &std::collections::HashSet<ego_tree::NodeId>,
    out: &mut String,
) {
    if excluded.contains(&node.id()) {
        return;
    }
    match node.value() {
        scraper::node::Node::Element(el) => {
            out.push('<');
            out.push_str(el.name());
            for (name, value) in el.attrs() {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                out.push_str(value);
                out.push('"');
            }
            out.push('>');
            for child in node.children() {
                render_excluding(child, excluded, out);
            }
            out.push_str("</");
            out.push_str(el.name());
            out.push('>');
        }
        scraper::node::Node::Text(text) => {
            out.push_str(text);
        }
        _ => {
            for child in node.children() {
                render_excluding(child, excluded, out);
            }
        }
    }
}

/// Converts an HTML fragment to plain(ish) text, the same way page
/// content is converted before chunking. Shared with the case law
/// client, which has no notion of boilerplate to strip first.
pub(crate) fn html_to_text(html: &str) -> String {
    htmd::convert(html).unwrap_or_default()
}

/// Splits markdown text into headings/paragraphs the same way the
/// fallback ingestor does, so the existing chunker can be reused for web
/// pages (which have no notion of page numbers).
pub(crate) fn markdown_to_document(title: Option<String>, markdown: &str) -> ExtractedDocument {
    let blocks = crate::sources::fallback::markdown_blocks(markdown);
    ExtractedDocument {
        title,
        pages: vec![ExtractedPage {
            page_no: None,
            blocks,
        }],
        ingestor_used: None,
    }
}

fn html_title(document: &str) -> Option<String> {
    let html = Html::parse_document(document);
    let selector = Selector::parse("title").ok()?;
    html.select(&selector)
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Fetches `url` and turns it into a `FetchedPage`. See module docs on
/// `FetchOptions` for the SSRF guard and `FetchError` for the error
/// cases a caller needs to handle (notably `IsPdf`, which should be
/// handed to the PDF ingest path instead).
pub async fn fetch_page(url: &str, opts: &FetchOptions) -> Result<FetchedPage, FetchError> {
    let (resp, final_url) = get_following_redirects(url, opts).await?;

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if media_type == "application/pdf" {
        return Err(FetchError::IsPdf { url: final_url });
    }
    if media_type != "text/html" && media_type != "text/plain" && media_type != "text/markdown" {
        return Err(FetchError::UnsupportedContentType(media_type));
    }

    let bytes = read_capped_body(resp, MAX_HTML_BYTES).await?;
    let body = decode_body(&bytes, &content_type);

    let (title, markdown) = if media_type == "text/html" {
        let title = html_title(&body);
        let main_html = extract_main_html(&body);
        let converted = htmd::convert(&main_html).unwrap_or_default();
        let markdown = if converted.trim().chars().count() < 40 {
            // Extraction yielded too little: fall back to the whole body.
            htmd::convert(&body).unwrap_or(converted)
        } else {
            converted
        };
        (title, markdown)
    } else {
        (None, body)
    };

    if markdown.trim().is_empty() {
        return Err(FetchError::NoContent);
    }

    let text_blocks = markdown_to_document(title.clone(), &markdown);
    if text_blocks.pages[0].blocks.is_empty() {
        return Err(FetchError::NoContent);
    }

    Ok(FetchedPage {
        final_url,
        title,
        markdown,
        text_blocks,
        fetched_at: now_rfc3339(),
        content_type: media_type,
    })
}

/// Downloads a PDF at `url` under the same redirect/SSRF rules as
/// `fetch_page`, but with the larger size ceiling PDFs need.
pub async fn download_pdf(url: &str, opts: &FetchOptions) -> Result<(Vec<u8>, String), FetchError> {
    let (resp, final_url) = get_following_redirects(url, opts).await?;
    let bytes = read_capped_body(resp, MAX_PDF_BYTES).await?;
    Ok((bytes, final_url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_ipv4_ranges() {
        assert_eq!(classify_ip("8.8.8.8".parse().unwrap()), IpClass::Public);
        assert_eq!(classify_ip("127.0.0.1".parse().unwrap()), IpClass::Loopback);
        assert_eq!(classify_ip("10.0.0.5".parse().unwrap()), IpClass::Private);
        assert_eq!(classify_ip("172.16.0.1".parse().unwrap()), IpClass::Private);
        assert_eq!(
            classify_ip("172.31.255.255".parse().unwrap()),
            IpClass::Private
        );
        assert_eq!(classify_ip("172.32.0.1".parse().unwrap()), IpClass::Public);
        assert_eq!(
            classify_ip("192.168.1.1".parse().unwrap()),
            IpClass::Private
        );
        assert_eq!(
            classify_ip("169.254.1.1".parse().unwrap()),
            IpClass::LinkLocal
        );
        assert_eq!(
            classify_ip("100.64.0.1".parse().unwrap()),
            IpClass::CarrierGradeNat
        );
        assert_eq!(
            classify_ip("100.127.255.255".parse().unwrap()),
            IpClass::CarrierGradeNat
        );
        assert_eq!(classify_ip("100.128.0.1".parse().unwrap()), IpClass::Public);
        assert_eq!(
            classify_ip("0.0.0.0".parse().unwrap()),
            IpClass::Unspecified
        );
        assert_eq!(
            classify_ip("224.0.0.1".parse().unwrap()),
            IpClass::Multicast
        );
    }

    #[test]
    fn classify_ipv6_ranges() {
        assert_eq!(classify_ip("::1".parse().unwrap()), IpClass::Loopback);
        assert_eq!(classify_ip("::".parse().unwrap()), IpClass::Unspecified);
        assert_eq!(classify_ip("fc00::1".parse().unwrap()), IpClass::Private);
        assert_eq!(classify_ip("fe80::1".parse().unwrap()), IpClass::LinkLocal);
        assert_eq!(classify_ip("ff02::1".parse().unwrap()), IpClass::Multicast);
        assert_eq!(
            classify_ip("2001:4860:4860::8888".parse().unwrap()),
            IpClass::Public
        );
    }

    #[test]
    fn classify_ipv4_mapped_ipv6() {
        assert_eq!(
            classify_ip("::ffff:127.0.0.1".parse().unwrap()),
            IpClass::Loopback
        );
        assert_eq!(
            classify_ip("::ffff:10.0.0.1".parse().unwrap()),
            IpClass::Private
        );
        assert_eq!(
            classify_ip("::ffff:8.8.8.8".parse().unwrap()),
            IpClass::Public
        );
    }

    #[test]
    fn classify_ipv4_compatible_ipv6() {
        assert_eq!(
            classify_ip("::127.0.0.1".parse().unwrap()),
            IpClass::Loopback
        );
        assert_eq!(classify_ip("::10.0.0.1".parse().unwrap()), IpClass::Private);
        assert_eq!(
            classify_ip("::0.0.0.0".parse().unwrap()),
            IpClass::Unspecified
        );
        assert_eq!(classify_ip("::8.8.8.8".parse().unwrap()), IpClass::Public);
    }

    #[test]
    fn classify_6to4_and_nat64_embedding_private_ipv4() {
        // 6to4: 2002:AAAA:BBBB::/48 embeds AAAA:BBBB as the IPv4 address,
        // here 7f00:0001 -> 127.0.0.1.
        assert_eq!(
            classify_ip("2002:7f00:0001::".parse().unwrap()),
            IpClass::Loopback
        );
        // NAT64 well-known prefix, embedding 127.0.0.1 in the last 32 bits.
        assert_eq!(
            classify_ip("64:ff9b::7f00:1".parse().unwrap()),
            IpClass::Loopback
        );
        assert_eq!(
            classify_ip("64:ff9b::8.8.8.8".parse().unwrap()),
            IpClass::Public
        );
    }

    #[test]
    fn is_blocked_only_for_non_public() {
        assert!(!IpClass::Public.is_blocked());
        assert!(IpClass::Loopback.is_blocked());
        assert!(IpClass::Private.is_blocked());
        assert!(IpClass::LinkLocal.is_blocked());
        assert!(IpClass::CarrierGradeNat.is_blocked());
        assert!(IpClass::Unspecified.is_blocked());
        assert!(IpClass::Multicast.is_blocked());
    }

    #[tokio::test]
    async fn non_http_scheme_is_rejected() {
        let err = fetch_page("ftp://example.com/file", &FetchOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::InvalidScheme));
    }

    #[tokio::test]
    async fn private_host_is_blocked_without_allow_private() {
        let err = fetch_page("http://127.0.0.1:1/x", &FetchOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Blocked));
    }

    #[test]
    fn extracts_article_text_without_navigation() {
        let html = r#"<html><head><title>Hello</title></head><body>
            <nav>Home | About</nav>
            <article><h1>Main heading</h1><p>Real article body text.</p></article>
            <footer>copyright 2024</footer>
            <script>var x = 1;</script>
        </body></html>"#;
        let main = extract_main_html(html);
        assert!(main.contains("Real article body text"));
        assert!(!main.contains("Home | About"));
        assert!(!main.contains("copyright 2024"));
        assert!(!main.contains("var x = 1"));
    }

    #[test]
    fn decode_body_honours_charset_header() {
        // "ü" in ISO-8859-1 is byte 0xFC.
        let bytes = b"\xFCbung";
        let text = decode_body(bytes, "text/html; charset=ISO-8859-1");
        assert_eq!(text, "übung");
    }
}

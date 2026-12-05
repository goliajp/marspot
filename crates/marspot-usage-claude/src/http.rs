//! One authenticated GET through `/usr/bin/curl`.
//!
//! The token goes to curl in a config read from its stdin and nowhere
//! else: an argument is visible to every process on the machine through
//! `ps`, and a file outlives the request.  curl starts with an empty
//! environment and no descriptor of ours but its stdin, stdout and
//! stderr, so nothing else of the process reaches it either.

use std::io::{Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::process::Command;

pub const TIMEOUT_SECS: &str = "20";

#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    /// The `retry-after` header, in seconds.
    pub retry_after: Option<i64>,
    pub body: String,
}

/// What Anthropic's usage endpoint asks an OAuth client to send.
const ANTHROPIC_BETA: &str = "anthropic-beta: oauth-2025-04-20";

/// The curl config for one request.  None for a token or an address
/// that could not sit inside a quoted config value: both can come out
/// of a file, and a line break in one would be read as further curl
/// options.
fn config(url: &str, token: &str, extra: &[&str]) -> Option<String> {
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() && c != '"' && c != '\\');
    if !plain(token) || !plain(url) {
        return None;
    }
    let mut out = format!("url = \"{url}\"\nheader = \"authorization: Bearer {token}\"\n");
    for header in extra {
        out.push_str(&format!("header = \"{header}\"\n"));
    }
    out.push_str("header = \"accept: application/json\"\n");
    Some(out)
}

pub fn curl_config(url: &str, token: &str) -> Option<String> {
    config(url, token, &[ANTHROPIC_BETA])
}

/// Split what `curl -i -w '\n%{http_code}'` printed: header blocks, the
/// body, then the status on a line of its own.  A proxy puts its own
/// header block ahead of the server's; the last one is the answer's.
pub fn parse_response(out: &str) -> Option<Response> {
    let (mut rest, code) = out.rsplit_once('\n')?;
    let status = code.trim().parse().ok()?;
    let mut headers = "";
    while rest.starts_with("HTTP/") {
        let Some((head, tail)) = rest.split_once("\r\n\r\n") else {
            (headers, rest) = (rest, "");
            break;
        };
        (headers, rest) = (head, tail);
    }
    let retry_after = headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("retry-after").then(|| value.trim().parse().ok())?
    });
    Some(Response { status, retry_after, body: rest.to_string() })
}

/// GET `url` with the account's token.  None when curl could not be
/// run or gave no answer (no network, timeout).
pub fn get(url: &str, token: &str) -> Option<Response> {
    run(&curl_config(url, token)?)
}

/// The same request without the header only Anthropic asks for.
pub fn get_bare(url: &str, token: &str) -> Option<Response> {
    run(&config(url, token, &[])?)
}

#[cfg(any(test, feature = "seams"))]
pub use crate::seams::with_curl;

fn curl() -> std::path::PathBuf {
    crate::seams::program(crate::seams::Prog::Curl)
}

/// What curl may still read from the environment: where a proxy is and
/// which CA bundle to trust, none of which is a secret.
const PASSED_ENV: [&str; 8] =
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "SSL_CERT_FILE", "CURL_CA_BUNDLE"];

fn run(config: &str) -> Option<Response> {
    let mut cmd = Command::new(curl());
    // -q first: the user's ~/.curlrc is not part of this request;
    // an absolute path and a config on stdin need no other variable
    cmd.args(["-q", "-sS", "-i", "--max-time", TIMEOUT_SECS, "-w", "\\n%{http_code}", "-K", "-"])
        .envs(PASSED_ENV.iter().filter_map(|k| std::env::var_os(k).map(|v| (*k, v))));
    // never a fork: the process asking has other threads.  The child
    // gets the two pipes and /dev/null, no other descriptor of ours
    // (one opened through libc or handed over by a parent may lack the
    // close-on-exec mark), and only the variables above
    let (stdin_r, mut stdin_w) = std::io::pipe().ok()?;
    let (mut stdout_r, stdout_w) = std::io::pipe().ok()?;
    let null = std::fs::File::open("/dev/null").ok()?;
    let fds = [(stdin_r.as_raw_fd(), 0), (stdout_w.as_raw_fd(), 1), (null.as_raw_fd(), 2)];
    let mut child = marspot_term::launch::spawn(&cmd, &marspot_term::launch::Opts { fds: &fds, clear_env: true, ..Default::default() }).ok()?;
    drop((stdin_r, stdout_w, null));
    let wrote = stdin_w.write_all(config.as_bytes());
    drop(stdin_w);
    let mut out = Vec::new();
    let read = stdout_r.read_to_end(&mut out);
    let status = child.wait().ok()?;
    wrote.ok()?;
    read.ok()?;
    if !status.success() {
        return None;
    }
    parse_response(&String::from_utf8_lossy(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_reaches_curl_only_as_a_quoted_header() {
        let c = curl_config("https://example.test/u", "sk-ant-oat01-Ab_c-9").unwrap();
        assert_eq!(
            c,
            "url = \"https://example.test/u\"\n\
             header = \"authorization: Bearer sk-ant-oat01-Ab_c-9\"\n\
             header = \"anthropic-beta: oauth-2025-04-20\"\n\
             header = \"accept: application/json\"\n"
        );
    }

    #[test]
    fn a_token_that_would_break_out_of_its_line_is_refused() {
        for bad in ["", "a\nurl = \"https://evil.test\"", "a\"b", "a\\b", "a b", "a\tb", "é"] {
            assert_eq!(curl_config("https://example.test/u", bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_bare_request_carries_the_token_and_nothing_of_another_provider() {
        let c = config("http://127.0.0.1:8123/coding/v1/usages", "tok-1", &[]).unwrap();
        assert_eq!(
            c,
            "url = \"http://127.0.0.1:8123/coding/v1/usages\"\n\
             header = \"authorization: Bearer tok-1\"\n\
             header = \"accept: application/json\"\n"
        );
        for bad in ["", "https://x.test/\"\nheader = \"x: y", "https://x.test/a b"] {
            assert_eq!(config(bad, "tok-1", &[]), None, "{bad:?}");
        }
    }

    #[test]
    fn an_answer_splits_into_status_headers_and_body() {
        let out = "HTTP/2 200 \r\ncontent-type: application/json\r\n\r\n{\"limits\":[]}\n200";
        assert_eq!(
            parse_response(out),
            Some(Response { status: 200, retry_after: None, body: "{\"limits\":[]}".into() })
        );
    }

    #[test]
    fn a_refusal_carries_how_long_to_wait() {
        let out = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\ncontent-length: 2\r\n\r\n{}\n429";
        let r = parse_response(out).unwrap();
        assert_eq!((r.status, r.retry_after, r.body.as_str()), (429, Some(120), "{}"));
        let dated = "HTTP/1.1 429 Too Many Requests\r\nretry-after: Wed, 21 Oct 2026 07:28:00 GMT\r\n\r\n\n429";
        assert_eq!(parse_response(dated).unwrap().retry_after, None, "only a number of seconds is read");
    }

    #[test]
    fn a_proxys_own_header_block_is_not_the_answer() {
        let out = "HTTP/1.1 200 Connection established\r\nretry-after: 9\r\n\r\n\
                   HTTP/2 401 \r\ncontent-type: application/json\r\n\r\n{\"error\":1}\n401";
        let r = parse_response(out).unwrap();
        assert_eq!((r.status, r.retry_after, r.body.as_str()), (401, None, "{\"error\":1}"));
    }

    #[test]
    fn output_without_a_status_line_is_no_answer() {
        assert_eq!(parse_response(""), None);
        assert_eq!(parse_response("garbage"), None);
        assert_eq!(parse_response("HTTP/2 200 \r\n\r\n{}\nnot-a-code"), None);
    }
}

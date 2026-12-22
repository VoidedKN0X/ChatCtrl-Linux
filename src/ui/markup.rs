// SPDX-License-Identifier: GPL-3.0-only
//! Message text for GTK labels (formatText in MessageViews.kt): Matrix HTML (bold, italics,
//! code, quotes, lists, links) turned into Pango markup, plain text with its links made
//! tappable. Only http(s), mailto: and matrix: links stay links; anything else loses its link.

use gtk::glib;

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

fn safe_href(href: &str) -> Option<String> {
    let h = href.trim();
    let lower = h.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") || lower.starts_with("matrix:")).then(|| h.to_string())
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e < 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let pos = lower.find(&format!("{name}="))?;
    let rest = &tag[pos + name.len() + 1..];
    let (q, body) = match rest.chars().next()? {
        '"' => ('"', &rest[1..]),
        '\'' => ('\'', &rest[1..]),
        _ => (' ', rest),
    };
    let end = body.find(|c| c == q || (q == ' ' && c == '>')).unwrap_or(body.len());
    Some(decode_entities(&body[..end]))
}

/// Plain text with URLs turned into links, escaped for Pango.
pub fn linkify(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let next = ["https://", "http://"].iter().filter_map(|p| rest.find(p)).min();
        let Some(i) = next else {
            out.push_str(&esc(rest));
            break;
        };
        out.push_str(&esc(&rest[..i]));
        let tail = &rest[i..];
        let mut end = tail.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(tail.len());
        while end > 0 && ".,;:!?)]'".contains(tail[..end].chars().last().unwrap()) {
            // Keep a closing bracket that belongs to the URL.
            let last = tail[..end].chars().last().unwrap();
            if last == ')' && tail[..end].contains('(') {
                break;
            }
            end -= last.len_utf8();
        }
        let url = &tail[..end];
        out.push_str(&format!("<a href=\"{}\">{}</a>", esc(url), esc(url)));
        rest = &tail[end..];
    }
    out
}

/// The first http(s) link in a message, for its preview.
pub fn first_url(text: &str) -> Option<String> {
    let i = ["https://", "http://"].iter().filter_map(|p| text.find(p)).min()?;
    let tail = &text[i..];
    let mut end = tail.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(tail.len());
    while end > 0 && ".,;:!?)]'".contains(tail[..end].chars().last().unwrap()) {
        end -= 1;
    }
    (end > 8).then(|| tail[..end].to_string())
}

/// Matrix HTML (`formatted_body`) to Pango markup. Unknown tags are dropped, their text kept.
pub fn html_to_pango(html: &str) -> String {
    let mut out = String::new();
    let mut stack: Vec<&'static str> = Vec::new();
    let mut list: Vec<(bool, u32)> = Vec::new();
    let mut skip_depth = 0usize; // inside <mx-reply>
    let mut rest = html;
    let mut in_pre = false;
    while !rest.is_empty() {
        if let Some(stripped) = rest.strip_prefix('<') {
            let Some(end) = stripped.find('>') else {
                out.push_str(&esc(rest));
                break;
            };
            let tag_full = &stripped[..end];
            rest = &stripped[end + 1..];
            let closing = tag_full.starts_with('/');
            let tag_body = tag_full.trim_start_matches('/').trim_end_matches('/').trim();
            let name = tag_body.split(|c: char| c.is_whitespace()).next().unwrap_or("").to_ascii_lowercase();
            if name == "mx-reply" {
                if closing {
                    skip_depth = skip_depth.saturating_sub(1);
                } else {
                    skip_depth += 1;
                }
                continue;
            }
            if skip_depth > 0 {
                continue;
            }
            let open = |out: &mut String, stack: &mut Vec<&'static str>, o: &str, c: &'static str| {
                out.push_str(o);
                stack.push(c);
            };
            let close = |out: &mut String, stack: &mut Vec<&'static str>, c: &'static str| {
                if let Some(pos) = stack.iter().rposition(|x| *x == c) {
                    // Close everything opened after it too, so the markup stays balanced.
                    while stack.len() > pos {
                        out.push_str(stack.pop().unwrap());
                    }
                }
            };
            match (name.as_str(), closing) {
                ("b" | "strong", false) => open(&mut out, &mut stack, "<b>", "</b>"),
                ("b" | "strong", true) => close(&mut out, &mut stack, "</b>"),
                ("i" | "em", false) => open(&mut out, &mut stack, "<i>", "</i>"),
                ("i" | "em", true) => close(&mut out, &mut stack, "</i>"),
                ("u", false) => open(&mut out, &mut stack, "<u>", "</u>"),
                ("u", true) => close(&mut out, &mut stack, "</u>"),
                ("s" | "del" | "strike", false) => open(&mut out, &mut stack, "<s>", "</s>"),
                ("s" | "del" | "strike", true) => close(&mut out, &mut stack, "</s>"),
                ("code", false) => open(&mut out, &mut stack, "<tt>", "</tt>"),
                ("code", true) => {
                    // A code block's last line break isn't a line of its own.
                    if in_pre {
                        out.truncate(out.trim_end_matches('\n').len());
                    }
                    close(&mut out, &mut stack, "</tt>");
                }
                ("pre", false) => {
                    in_pre = true;
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    open(&mut out, &mut stack, "<tt>", "</tt>");
                }
                ("pre", true) => {
                    in_pre = false;
                    out.truncate(out.trim_end_matches('\n').len());
                    close(&mut out, &mut stack, "</tt>");
                    out.push('\n');
                }
                ("sup", false) => open(&mut out, &mut stack, "<sup>", "</sup>"),
                ("sup", true) => close(&mut out, &mut stack, "</sup>"),
                ("sub", false) => open(&mut out, &mut stack, "<sub>", "</sub>"),
                ("sub", true) => close(&mut out, &mut stack, "</sub>"),
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    open(&mut out, &mut stack, "<b><big>", "</big></b>");
                }
                ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                    close(&mut out, &mut stack, "</big></b>");
                    out.push('\n');
                }
                ("a", false) => match attr(tag_body, "href").and_then(|h| safe_href(&h)) {
                    Some(h) => open(&mut out, &mut stack, &format!("<a href=\"{}\">", esc(&h)), "</a>"),
                    None => stack.push(""),
                },
                ("a", true) => {
                    if let Some(pos) = stack.iter().rposition(|x| *x == "</a>" || x.is_empty()) {
                        while stack.len() > pos {
                            out.push_str(stack.pop().unwrap());
                        }
                    }
                }
                ("span", false) => {
                    if tag_body.contains("data-mx-spoiler") {
                        open(&mut out, &mut stack, "<span background=\"#808080\" foreground=\"#808080\">", "</span>");
                    } else {
                        stack.push("");
                    }
                }
                ("span" | "font", true) => {
                    if let Some(pos) = stack.iter().rposition(|x| *x == "</span>" || x.is_empty()) {
                        while stack.len() > pos {
                            out.push_str(stack.pop().unwrap());
                        }
                    }
                }
                ("font", false) => stack.push(""),
                ("br", _) => out.push('\n'),
                ("p" | "div", false) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                ("p" | "div", true) => {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                ("blockquote", false) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str("<span foreground=\"#8E929B\">▎ ");
                    stack.push("</span>");
                }
                ("blockquote", true) => {
                    close(&mut out, &mut stack, "</span>");
                    out.push('\n');
                }
                ("ul", false) => list.push((false, 0)),
                ("ol", false) => list.push((true, attr(tag_body, "start").and_then(|s| s.parse::<u32>().ok()).map(|n| n.saturating_sub(1)).unwrap_or(0))),
                ("ul" | "ol", true) => {
                    list.pop();
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                ("li", false) => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    let indent = "  ".repeat(list.len().saturating_sub(1));
                    match list.last_mut() {
                        Some((true, n)) => {
                            *n += 1;
                            out.push_str(&format!("{indent}{n}. "));
                        }
                        _ => out.push_str(&format!("{indent}• ")),
                    }
                }
                ("li", true) => {}
                ("hr", _) => out.push_str("\n――――――\n"),
                ("img", _) => {
                    let alt = attr(tag_body, "alt").or_else(|| attr(tag_body, "title")).unwrap_or_default();
                    out.push_str(&esc(&alt));
                }
                _ => {}
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            if skip_depth == 0 {
                let text = decode_entities(&rest[..end]);
                let text = if in_pre { text } else { text.replace('\n', " ") };
                // Bare URLs in formatted text are links too, unless already inside a link.
                if stack.iter().any(|x| *x == "</a>") {
                    out.push_str(&esc(&text));
                } else {
                    out.push_str(&linkify(&text));
                }
            }
            rest = &rest[end..];
        }
    }
    while let Some(c) = stack.pop() {
        out.push_str(c);
    }
    out.trim_matches('\n').to_string()
}

/// Whether [text] is only emoji (then it's drawn big, as on Android).
pub fn is_only_emoji(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 24 {
        return false;
    }
    t.chars().all(|c| {
        let u = c as u32;
        c.is_whitespace()
            || (0x1F000..=0x1FAFF).contains(&u)
            || (0x2600..=0x27BF).contains(&u)
            || (0x2B00..=0x2BFF).contains(&u)
            || (0x1F1E6..=0x1F1FF).contains(&u)
            || u == 0x200D
            || (0xFE00..=0xFE0F).contains(&u)
            || (0x1F3FB..=0x1F3FF).contains(&u)
            || u == 0x20E3
            || (0xE0020..=0xE007F).contains(&u)
            || u == 0x00A9
            || u == 0x00AE
            || (0x2190..=0x21FF).contains(&u)
            || (0x2300..=0x23FF).contains(&u)
    }) && t.chars().any(|c| (c as u32) > 0x2000)
}

/// The host a piece of visible link text claims to point at, if it looks like an address.
fn shown_host(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let host = t.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    (host.contains('.') && !host.contains(' ') && host.len() > 3).then_some(host)
}

/// A link whose text shows a different address than where it goes: (real URL, shown text).
pub fn suspicious(markup: &str, uri: &str) -> Option<String> {
    let needle = format!("<a href=\"{}\">", esc(uri));
    let start = markup.find(&needle)? + needle.len();
    let end = markup[start..].find("</a>")? + start;
    let shown = decode_entities(&markup[start..end]);
    let shown_host = shown_host(&shown)?;
    let real = url::Url::parse(uri).ok()?.host_str()?.to_ascii_lowercase();
    (shown_host != real && !real.ends_with(&format!(".{shown_host}"))).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_html() {
        assert_eq!(html_to_pango("<b>hi</b> <i>there</i>"), "<b>hi</b> <i>there</i>");
        assert_eq!(html_to_pango("<mx-reply><blockquote>x</blockquote></mx-reply>ok"), "ok");
        assert_eq!(html_to_pango("<a href=\"javascript:x\">bad</a>"), "bad");
        assert_eq!(html_to_pango("<a href=\"https://a.b/\">x</a>"), "<a href=\"https://a.b/\">x</a>");
        assert_eq!(html_to_pango("<ul><li>a</li><li>b</li></ul>"), "• a\n• b");
        assert_eq!(html_to_pango("1 &lt; 2 &amp; <code>x</code>"), "1 &lt; 2 &amp; <tt>x</tt>");
        assert_eq!(html_to_pango("<p>a</p><pre><code>b\nc\n</code></pre>"), "a\n<tt><tt>b\nc</tt></tt>");
        assert!(html_to_pango("<b>unclosed").ends_with("</b>"));
    }

    #[test]
    fn links_and_emoji() {
        assert_eq!(linkify("see https://x.org/a."), "see <a href=\"https://x.org/a\">https://x.org/a</a>.");
        assert_eq!(first_url("a http://b.cd/e, f").as_deref(), Some("http://b.cd/e"));
        assert!(is_only_emoji("👍"));
        assert!(is_only_emoji("❤️ 🎉"));
        assert!(!is_only_emoji("ok 👍"));
        let m = "<a href=\"https://evil.com/\">paypal.com</a>";
        assert_eq!(suspicious(m, "https://evil.com/").as_deref(), Some("paypal.com"));
    }
}

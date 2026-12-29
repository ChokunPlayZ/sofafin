//! Parses GitHub-flavored Markdown (such as release notes) into structured blocks
//! with `slint::StyledText` inline formatting.

use crate::ui::{BlockKind, MarkdownBlock};
use slint::StyledText;

/// A parsed block before conversion to Slint's `MarkdownBlock`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    /// Sanitized inline Markdown (for `StyledText::from_markdown`), or raw code for `Code`.
    pub inline: String,
    /// Plain text fallback / code content.
    pub plain: String,
    /// Bullet or ordered list marker (e.g. "•", "1.", "☑").
    pub marker: String,
    /// Nesting level for list items (0..=3).
    pub indent: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Heading1,
    Heading2,
    Heading3,
    Paragraph,
    Bullet,
    Ordered,
    Quote,
    Code,
    Rule,
}

/// Parses Markdown text into Slint UI blocks ready for rendering.
pub fn render(input: &str) -> Vec<MarkdownBlock> {
    parse(input)
        .into_iter()
        .map(|block| {
            let text = match block.kind {
                Kind::Code | Kind::Rule => StyledText::default(),
                _ => StyledText::from_markdown(&block.inline)
                    .unwrap_or_else(|_| StyledText::from_plain_text(&block.plain)),
            };
            MarkdownBlock {
                kind: match block.kind {
                    Kind::Heading1 => BlockKind::Heading1,
                    Kind::Heading2 => BlockKind::Heading2,
                    Kind::Heading3 => BlockKind::Heading3,
                    Kind::Paragraph => BlockKind::Paragraph,
                    Kind::Bullet => BlockKind::Bullet,
                    Kind::Ordered => BlockKind::Ordered,
                    Kind::Quote => BlockKind::Quote,
                    Kind::Code => BlockKind::Code,
                    Kind::Rule => BlockKind::Rule,
                },
                text,
                plain: block.plain.into(),
                marker: block.marker.into(),
                indent: block.indent,
            }
        })
        .collect()
}

/// Parses Markdown text into structured blocks.
pub fn parse(input: &str) -> Vec<Block> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned = strip_html_comments(&normalized);
    let lines: Vec<&str> = cleaned.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~).
        if let Some((fence_char, fence_len)) = parse_fence_open(line) {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if is_fence_close(lines[i], fence_char, fence_len) {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            let code = code_lines.join("\n").trim_end_matches('\n').to_string();
            if !code.is_empty() {
                blocks.push(Block {
                    kind: Kind::Code,
                    inline: String::new(),
                    plain: code,
                    marker: String::new(),
                    indent: 0,
                });
            }
            continue;
        }

        // ATX heading (# .. ######).
        if let Some((level, content)) = parse_atx_heading(line) {
            if !content.is_empty() {
                let kind = match level {
                    1 => Kind::Heading1,
                    2 => Kind::Heading2,
                    _ => Kind::Heading3,
                };
                push_styled(&mut blocks, kind, content, "", 0, true);
            }
            i += 1;
            continue;
        }

        // Horizontal rule (---, ***, ___).
        if is_horizontal_rule(line) {
            blocks.push(Block {
                kind: Kind::Rule,
                inline: String::new(),
                plain: String::new(),
                marker: String::new(),
                indent: 0,
            });
            i += 1;
            continue;
        }

        // Blockquote (> ...).
        if parse_blockquote_line(line).is_some() {
            let mut parts = Vec::new();
            while i < lines.len() {
                let Some(quoted) = parse_blockquote_line(lines[i]) else { break };
                if quoted.trim().is_empty() {
                    if !parts.is_empty() {
                        let joined = join_lines(&parts);
                        push_styled(&mut blocks, Kind::Quote, &joined, "", 0, false);
                        parts.clear();
                    }
                } else {
                    parts.push(quoted);
                }
                i += 1;
            }
            if !parts.is_empty() {
                let joined = join_lines(&parts);
                push_styled(&mut blocks, Kind::Quote, &joined, "", 0, false);
            }
            continue;
        }

        // Unordered or ordered list item.
        if let Some(item) = parse_list_item(line) {
            let mut parts = vec![item.content];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() || starts_block(next) {
                    break;
                }
                parts.push(next.trim_start());
                i += 1;
            }
            let joined = join_lines(&parts);
            push_styled(&mut blocks, item.kind, &joined, &item.marker, item.indent, false);
            continue;
        }

        // Simple pipe table row.
        if is_table_separator(trimmed) {
            i += 1;
            continue;
        }
        if looks_like_table_row(trimmed) && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            let header = format_table_row(trimmed, true);
            if !header.is_empty() {
                push_styled(&mut blocks, Kind::Paragraph, &header, "", 0, false);
            }
            i += 2;
            while i < lines.len() && looks_like_table_row(lines[i].trim()) {
                let row = format_table_row(lines[i].trim(), false);
                if !row.is_empty() {
                    push_styled(&mut blocks, Kind::Paragraph, &row, "", 0, false);
                }
                i += 1;
            }
            continue;
        }

        // Paragraph (or Setext heading if immediately followed by === or ---).
        let mut parts = vec![trimmed];
        i += 1;
        let mut setext = None;
        while i < lines.len() {
            let next = lines[i];
            let next_trimmed = next.trim();
            if next_trimmed.is_empty() {
                break;
            }
            if parts.len() == 1
                && let Some(level) = parse_setext_underline(next)
            {
                setext = Some(level);
                i += 1;
                break;
            }
            if starts_block(next) {
                break;
            }
            parts.push(next_trimmed);
            i += 1;
        }
        let joined = join_lines(&parts);
        match setext {
            Some(1) => push_styled(&mut blocks, Kind::Heading1, &joined, "", 0, true),
            Some(2) => push_styled(&mut blocks, Kind::Heading2, &joined, "", 0, true),
            _ => push_styled(&mut blocks, Kind::Paragraph, &joined, "", 0, false),
        }
    }

    blocks
}

fn push_styled(blocks: &mut Vec<Block>, kind: Kind, raw: &str, marker: &str, indent: i32, bold_all: bool) {
    let sanitized = sanitize_inline(raw, bold_all);
    let plain = strip_inline_markup(raw);
    if sanitized.trim().is_empty() && plain.trim().is_empty() {
        return;
    }
    blocks.push(Block { kind, inline: sanitized, plain, marker: marker.into(), indent });
}

struct ListStart<'a> {
    kind: Kind,
    marker: String,
    indent: i32,
    content: &'a str,
}

fn starts_block(line: &str) -> bool {
    parse_fence_open(line).is_some()
        || parse_atx_heading(line).is_some()
        || is_horizontal_rule(line)
        || parse_blockquote_line(line).is_some()
        || parse_list_item(line).is_some()
        || is_table_separator(line.trim())
}

fn parse_fence_open(line: &str) -> Option<(char, usize)> {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    // Backtick info strings cannot contain backticks.
    if first == '`' && rest[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return false;
    }
    let rest = line[spaces..].trim_end();
    let count = rest.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && count == rest.len()
}

fn parse_atx_heading(line: &str) -> Option<(usize, &str)> {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let level = rest.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let mut content = after.trim();
    // Strip optional closing sequence of `#` preceded by whitespace.
    let trimmed_hashes = content.trim_end_matches('#');
    if trimmed_hashes.len() < content.len() && (trimmed_hashes.is_empty() || trimmed_hashes.ends_with([' ', '\t'])) {
        content = trimmed_hashes.trim_end();
    }
    Some((level, content))
}

fn parse_setext_underline(line: &str) -> Option<usize> {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let rest = line[spaces..].trim_end();
    if rest.len() < 3 {
        return None;
    }
    if rest.bytes().all(|b| b == b'=') {
        Some(1)
    } else if rest.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return false;
    }
    let rest = line[spaces..].trim();
    let Some(first) = rest.chars().next() else { return false };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0;
    for ch in rest.chars() {
        if ch == first {
            count += 1;
        } else if ch != ' ' && ch != '\t' {
            return false;
        }
    }
    count >= 3
}

fn parse_blockquote_line(line: &str) -> Option<&str> {
    let spaces = leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let rest = line[spaces..].strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn parse_list_item(line: &str) -> Option<ListStart<'_>> {
    let spaces = leading_spaces(line);
    let rest = &line[spaces..];
    let indent = ((spaces / 2) as i32).min(3);

    // Unordered: -, *, + followed by space or tab.
    if let Some(after) = rest.strip_prefix(['-', '*', '+'])
        && after.starts_with([' ', '\t'])
    {
        let content = after.trim_start();
        if let Some(task) = content.strip_prefix("[ ] ").or_else(|| content.strip_prefix("[ ]\t")) {
            return Some(ListStart { kind: Kind::Bullet, marker: "☐".into(), indent, content: task.trim_start() });
        }
        if let Some(task) = content
            .strip_prefix("[x] ")
            .or_else(|| content.strip_prefix("[X] "))
            .or_else(|| content.strip_prefix("[x]\t"))
            .or_else(|| content.strip_prefix("[X]\t"))
        {
            return Some(ListStart { kind: Kind::Bullet, marker: "☑".into(), indent, content: task.trim_start() });
        }
        let marker = match indent {
            0 => "•",
            1 => "◦",
            _ => "▪",
        };
        return Some(ListStart { kind: Kind::Bullet, marker: marker.into(), indent, content });
    }

    // Ordered: 1..9 digits followed by '.' or ')' and space/tab.
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let after_digits = &rest[digits..];
        if let Some(after_delim) = after_digits.strip_prefix(['.', ')'])
            && after_delim.starts_with([' ', '\t'])
        {
            return Some(ListStart {
                kind: Kind::Ordered,
                marker: format!("{}.", &rest[..digits]),
                indent,
                content: after_delim.trim_start(),
            });
        }
    }

    None
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|') && trimmed.len() >= 3
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return false;
    }
    trimmed.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn format_table_row(trimmed: &str, header: bool) -> String {
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let cells: Vec<String> = inner
        .split('|')
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .map(|cell| if header { format!("**{}**", strip_bold_markers(cell)) } else { cell.to_string() })
        .collect();
    cells.join("  ·  ")
}

fn leading_spaces(line: &str) -> usize {
    let mut width = 0;
    for b in line.bytes() {
        match b {
            b' ' => width += 1,
            b'\t' => width += 2,
            _ => break,
        }
    }
    width
}

/// Joins wrapped lines of a single paragraph or list item, honoring hard breaks
/// (trailing two spaces or trailing backslash) while turning soft wraps into spaces.
fn join_lines(parts: &[&str]) -> String {
    let mut out = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            let prev = parts[idx - 1];
            if prev.ends_with("  ") || prev.ends_with('\\') {
                if out.ends_with('\\') {
                    out.pop();
                } else {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                }
                out.push('\n');
            } else if !out.ends_with('\n') && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(part.trim_start());
    }
    out.trim().to_string()
}

/// Strips HTML comments (`<!-- ... -->`) outside fenced code blocks.
fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_fence: Option<(char, usize)> = None;
    let mut in_comment = false;

    for line in input.split_inclusive('\n') {
        let stripped = line.strip_suffix('\n').unwrap_or(line);
        if let Some((fc, fl)) = in_fence {
            out.push_str(line);
            if is_fence_close(stripped, fc, fl) {
                in_fence = None;
            }
            continue;
        }
        if !in_comment && let Some(fence) = parse_fence_open(stripped) {
            in_fence = Some(fence);
            out.push_str(line);
            continue;
        }

        let mut rest = line;
        while !rest.is_empty() {
            if in_comment {
                if let Some(end) = rest.find("-->") {
                    rest = &rest[end + 3..];
                    in_comment = false;
                } else {
                    break;
                }
            } else if let Some(start) = rest.find("<!--") {
                out.push_str(&rest[..start]);
                rest = &rest[start + 4..];
                in_comment = true;
            } else {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

/// Sanitizes inline Markdown so `slint::StyledText::from_markdown` always renders cleanly
/// without rejecting unsupported HTML tags, images, or accidental block syntax.
fn sanitize_inline(raw: &str, bold_all: bool) -> String {
    let mut processed = String::with_capacity(raw.len() + 16);
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Slint reserves U+E541 for @markdown interpolation.
        if raw[i..].starts_with('\u{e541}') {
            i += '\u{e541}'.len_utf8();
            continue;
        }

        // Preserve inline code spans verbatim.
        if bytes[i] == b'`' {
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let after_open = i + tick_count;
            if let Some(close_rel) = find_closing_backticks(&raw[after_open..], tick_count) {
                let end = after_open + close_rel + tick_count;
                let span = &raw[i..end];
                processed.push_str(&span.replace('\u{e541}', ""));
                i = end;
                continue;
            }
            // Unmatched backtick: escape it so it stays literal.
            processed.push_str("\\`");
            i += 1;
            continue;
        }

        // Escaped character: keep as-is.
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let ch = raw[i + 1..].chars().next().unwrap();
            processed.push('\\');
            processed.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }

        // Markdown image ![alt](url) -> alt text (Slint StyledText rejects images).
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && let Some((alt, _url, consumed)) = parse_md_link(&raw[i + 1..])
        {
            processed.push_str(&sanitize_inline(alt, false));
            i += 1 + consumed;
            continue;
        }

        // Markdown link [label](url): keep clickable only for http/https URLs.
        if bytes[i] == b'['
            && let Some((label, url, consumed)) = parse_md_link(&raw[i..])
        {
            let clean_label = sanitize_inline(label, false);
            let clean_url = extract_link_url(url);
            if is_http_url(clean_url) && !clean_label.trim().is_empty() {
                processed.push('[');
                processed.push_str(&clean_label);
                processed.push_str("](");
                processed.push_str(clean_url);
                processed.push(')');
            } else {
                processed.push_str(&clean_label);
            }
            i += consumed;
            continue;
        }

        // Bare URLs (http:// or https://).
        if (raw[i..].starts_with("https://") || raw[i..].starts_with("http://"))
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let end = scan_bare_url(&raw[i..]);
            let url = &raw[i..i + end];
            if url.len() > "https://".len() {
                processed.push('[');
                processed.push_str(url);
                processed.push_str("](");
                processed.push_str(url);
                processed.push(')');
                i += end;
                continue;
            }
        }

        // Inline HTML or autolink starting with '<'.
        if bytes[i] == b'<'
            && let Some(close_rel) = raw[i + 1..].find('>')
        {
            let tag_body = &raw[i + 1..i + 1 + close_rel];
            if is_http_url(tag_body) {
                processed.push('<');
                processed.push_str(tag_body);
                processed.push('>');
                i += close_rel + 2;
                continue;
            }
            if let Some(replacement) = translate_html_tag(tag_body) {
                processed.push_str(&replacement);
                i += close_rel + 2;
                continue;
            }
            // Unknown `<foo>` (e.g. `<prefix>/bin`): escape `<` so StyledText renders it literally.
            if tag_body.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'/') {
                processed.push_str("\\<");
                i += 1;
                continue;
            }
        }

        let ch = raw[i..].chars().next().unwrap();
        processed.push(ch);
        i += ch.len_utf8();
    }

    // Apply per-line block-trigger escaping and optional whole-heading bolding.
    let mut lines = Vec::new();
    for line in processed.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let safe = if bold_all {
            let flat = strip_bold_markers(trimmed);
            let flat = flat.trim();
            if flat.is_empty() {
                continue;
            }
            format!("**{}**", escape_block_prefix(flat))
        } else {
            escape_block_prefix(trimmed)
        };
        lines.push(safe);
    }
    lines.join("\n")
}

fn find_closing_backticks(text: &str, count: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == count {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// Parses `[label](url)` starting at `text[0] == '['`, returning `(label, url, bytes_consumed)`.
fn parse_md_link(text: &str) -> Option<(&str, &str, usize)> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = 0;
    let mut label_end = None;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'`' => {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                if let Some(close) = find_closing_backticks(&text[i + run..], run) {
                    i += run + close + run;
                } else {
                    i += run;
                }
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    label_end = Some(i);
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let label_end = label_end?;
    if bytes.get(label_end + 1) != Some(&b'(') {
        return None;
    }
    let mut paren_depth = 1usize;
    let mut j = label_end + 2;
    while j < bytes.len() && paren_depth > 0 {
        match bytes[j] {
            b'\\' if j + 1 < bytes.len() => j += 2,
            b'(' => {
                paren_depth += 1;
                j += 1;
            }
            b')' => {
                paren_depth -= 1;
                j += 1;
            }
            _ => j += 1,
        }
    }
    if paren_depth != 0 {
        return None;
    }
    let label = &text[1..label_end];
    let url = &text[label_end + 2..j - 1];
    Some((label, url, j))
}

fn extract_link_url(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('<')
        && let Some(end) = rest.find('>')
    {
        return &rest[..end];
    }
    trimmed.split_whitespace().next().unwrap_or("")
}

fn is_http_url(text: &str) -> bool {
    (text.starts_with("https://") || text.starts_with("http://")) && !text.contains(char::is_whitespace)
}

fn scan_bare_url(text: &str) -> usize {
    let mut end = 0;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '\'') {
            break;
        }
        end = idx + ch.len_utf8();
    }
    let mut slice = &text[..end];
    loop {
        if let Some(trimmed) = slice.strip_suffix(['.', ',', ';', ':', '!', '?']) {
            slice = trimmed;
        } else if (slice.ends_with(')') && slice.matches(')').count() > slice.matches('(').count())
            || (slice.ends_with(']') && slice.matches(']').count() > slice.matches('[').count())
        {
            slice = &slice[..slice.len() - 1];
        } else {
            break;
        }
    }
    slice.len()
}

/// Translates known inline HTML tags to Markdown (or strips structural tags).
/// Returns `None` for non-HTML `<placeholders>` so they can be escaped and shown literally.
fn translate_html_tag(tag_body: &str) -> Option<String> {
    let trimmed = tag_body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let closing = trimmed.starts_with('/');
    let rest = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
    let name_len = rest.bytes().take_while(|b| b.is_ascii_alphanumeric()).count();
    if name_len == 0 {
        return None;
    }
    let name = rest[..name_len].to_ascii_lowercase();
    match name.as_str() {
        "br" => Some("\n".into()),
        "b" | "strong" => Some("**".into()),
        "i" | "em" => Some("*".into()),
        "code" | "kbd" => Some("`".into()),
        "s" | "del" => Some("~~".into()),
        "img" => Some(extract_html_attr(rest, "alt").unwrap_or_default()),
        "p" | "div" | "span" | "details" | "summary" | "u" | "sub" | "sup" | "small" | "mark" | "ins" | "font"
        | "center" | "picture" | "source" | "hr" | "a" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
        | "li" | "blockquote" | "pre" | "table" | "thead" | "tbody" | "tr" | "th" | "td" => {
            if closing && matches!(name.as_str(), "p" | "div" | "summary" | "li") {
                Some("\n".into())
            } else {
                Some(String::new())
            }
        }
        _ => None,
    }
}

fn extract_html_attr(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr}=");
    let pos = lower.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let inner = &rest[1..];
        let end = inner.find(quote)?;
        Some(inner[..end].to_string())
    } else {
        None
    }
}

/// Strips `**` and `__` outside inline code spans so wrapping a heading in `**...**` never nests.
fn strip_bold_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if let Some(close) = find_closing_backticks(&text[i + run..], run) {
                let end = i + run + close + run;
                out.push_str(&text[i..end]);
                i = end;
                continue;
            }
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let ch = text[i + 1..].chars().next().unwrap();
            out.push('\\');
            out.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if text[i..].starts_with("**") || text[i..].starts_with("__") {
            i += 2;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Escapes leading block-level Markdown markers so `StyledText::from_markdown` never
/// interprets an inline line as a heading, blockquote, list, fence, or rule.
fn escape_block_prefix(line: &str) -> String {
    if line.starts_with(['#', '>']) || is_horizontal_rule(line) || parse_fence_open(line).is_some() {
        return format!("\\{line}");
    }
    if let Some(after) = line.strip_prefix(['-', '*', '+'])
        && (after.is_empty() || after.starts_with([' ', '\t']))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if rest.starts_with(". ") || rest.starts_with(") ") || rest.starts_with(".\t") || rest.starts_with(")\t") {
            return format!("{}\\{}", &line[..digits], rest);
        }
    }
    line.to_string()
}

/// Best-effort plain-text fallback when `StyledText::from_markdown` cannot parse an input.
fn strip_inline_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let ch = raw[i + 1..].chars().next().unwrap();
            out.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if bytes[i] == b'!'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'['
            && let Some((alt, _, consumed)) = parse_md_link(&raw[i + 1..])
        {
            out.push_str(&strip_inline_markup(alt));
            i += 1 + consumed;
            continue;
        }
        if bytes[i] == b'['
            && let Some((label, _, consumed)) = parse_md_link(&raw[i..])
        {
            out.push_str(&strip_inline_markup(label));
            i += consumed;
            continue;
        }
        if raw[i..].starts_with("**") || raw[i..].starts_with("__") || raw[i..].starts_with("~~") {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            i += 1;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_all_parse_cleanly(input: &str) -> Vec<Block> {
        let blocks = parse(input);
        for block in &blocks {
            if !matches!(block.kind, Kind::Code | Kind::Rule) {
                StyledText::from_markdown(&block.inline).unwrap_or_else(|error| {
                    panic!("StyledText failed on {:?} ({:?}): {error}", block.kind, block.inline)
                });
            }
        }
        blocks
    }

    #[test]
    fn parses_real_changelog_without_styled_text_errors() {
        let changelog = include_str!("../CHANGELOG.md");
        let blocks = assert_all_parse_cleanly(changelog);
        assert!(blocks.iter().any(|b| b.kind == Kind::Heading1 && b.plain == "Changelog"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Heading2 && b.plain.starts_with("0.2.0")));
        assert!(blocks.iter().any(|b| b.kind == Kind::Heading3 && b.plain == "Added"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Heading3 && b.plain == "Fixed"));
        // Wrapped bullet lines are joined smoothly into a single block.
        let stats = blocks.iter().find(|b| b.kind == Kind::Bullet && b.plain.contains("Stats for Nerds")).unwrap();
        assert!(!stats.inline.contains('\n'), "soft wraps should join: {:?}", stats.inline);
        assert!(stats.inline.contains("**Stats for Nerds**"));
        assert!(stats.inline.contains("`N`"));
        // Inline code containing HTML stays untouched.
        let html_fix = blocks.iter().find(|b| b.kind == Kind::Bullet && b.plain.contains("<br>")).unwrap();
        assert!(html_fix.inline.contains("`<br>`"));
        // Relative links in CHANGELOG become readable text without dead links.
        let footer = blocks.iter().find(|b| b.plain.contains("release gates")).unwrap();
        assert!(!footer.inline.contains("docs/releasing.md"));
        assert!(footer.inline.contains("release gates"));
    }

    #[test]
    fn handles_headings_lists_quotes_code_rules_and_inline_html() {
        let md = "\
<!-- hidden release note comment -->
# Release 1.0

## What's Changed

- **Bold** and *italic* and ~~old~~ and `code`
  continued smoothly on next line
  - Nested bullet with [GitHub](https://github.com/ChokunPlayZ/sofafin)
- [x] Done task
- [ ] Pending task

1. First ordered step
2. Second step with <kbd>Enter</kbd> and <b>HTML bold</b>

> Quoted callout with <prefix>/bin placeholder

---

```sh
sofafin --fullscreen
```

![ignored badge](https://img.shields.io/badge/ok-green)
Full Changelog: https://github.com/ChokunPlayZ/sofafin/compare/v0.1.0...v0.2.0.
";
        let blocks = assert_all_parse_cleanly(md);
        assert_eq!(blocks[0].kind, Kind::Heading1);
        assert_eq!(blocks[0].inline, "**Release 1.0**");
        assert_eq!(blocks[1].kind, Kind::Heading2);
        assert!(blocks.iter().any(|b| b.kind == Kind::Bullet && b.indent == 0 && b.marker == "•"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Bullet && b.indent == 1 && b.marker == "◦"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Bullet && b.marker == "☑"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Bullet && b.marker == "☐"));
        assert!(blocks.iter().any(|b| b.kind == Kind::Ordered && b.marker == "1."));
        assert!(blocks.iter().any(|b| b.kind == Kind::Ordered && b.inline.contains("`Enter`")));
        assert!(blocks.iter().any(|b| b.kind == Kind::Quote && b.inline.contains("\\<prefix>/bin")));
        assert!(blocks.iter().any(|b| b.kind == Kind::Rule));
        assert!(blocks.iter().any(|b| b.kind == Kind::Code && b.plain == "sofafin --fullscreen"));
        let compare = blocks.iter().find(|b| b.plain.contains("Full Changelog")).unwrap();
        assert!(
            compare.inline.contains("[https://github.com/ChokunPlayZ/sofafin/compare/v0.1.0...v0.2.0](https://github.com/ChokunPlayZ/sofafin/compare/v0.1.0...v0.2.0)"),
            "bare URL should linkify cleanly without trailing period: {}",
            compare.inline
        );
    }

    #[test]
    fn escapes_tricky_inline_block_triggers_and_preserves_headings() {
        let md = "\
### #1 **Priority** `Fix`

- > Not a nested blockquote
- ---
- 1. Literal numbering inside bullet

Setext Heading
--------------
";
        let blocks = assert_all_parse_cleanly(md);
        assert_eq!(blocks[0].kind, Kind::Heading3);
        assert_eq!(blocks[0].inline, "**\\#1 Priority `Fix`**");
        assert!(blocks.iter().any(|b| b.kind == Kind::Heading2 && b.plain == "Setext Heading"));
    }
}

//! Markdown → an owned block tree that the renderer can walk every frame without re-parsing.

use std::collections::HashMap;
use std::iter::Peekable;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Clone, Debug)]
pub enum Inline {
    Text {
        text: String,
        style: Style,
        link: Option<String>,
    },
    LineBreak,
    Image {
        url: String,
        alt: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        slug: String,
    },
    Paragraph(Vec<Inline>),
    Code {
        lang: String,
        text: String,
    },
    Mermaid(String),
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Quote(Vec<Block>),
    Table {
        aligns: Vec<Align>,
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Rule,
    /// A GitHub-style `<details>` section. Markdown between the tags becomes `blocks`.
    Details {
        summary: String,
        open: bool,
        blocks: Vec<Block>,
    },
    Html(String),
}

#[derive(Clone, Debug)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
pub struct OutlineEntry {
    pub level: u8,
    pub text: String,
    pub slug: String,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub outline: Vec<OutlineEntry>,
    pub word_count: usize,
}

impl Document {
    pub fn parse(source: &str) -> Self {
        let options = Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
            | Options::ENABLE_GFM;
        let mut events = Parser::new_ext(source, options).peekable();
        let mut blocks = fold_details(parse_blocks(&mut events));

        let mut outline = Vec::new();
        let mut slug_counts = HashMap::new();
        assign_slugs(&mut blocks, &mut outline, &mut slug_counts);

        Self {
            blocks,
            outline,
            word_count: source.split_whitespace().count(),
        }
    }
}

type Events<'a> = Peekable<Parser<'a>>;

fn parse_blocks(events: &mut Events<'_>) -> Vec<Block> {
    let mut blocks = Vec::new();
    while let Some(event) = events.peek() {
        if matches!(event, Event::End(_)) {
            break;
        }
        if starts_inline(event) {
            let inlines = parse_inlines(events);
            if !inlines.is_empty() {
                blocks.push(Block::Paragraph(inlines));
            }
            continue;
        }

        let event = events.next().expect("peeked");
        match event {
            Event::Start(Tag::Paragraph) => {
                let inlines = parse_inlines(events);
                skip_end(events);
                if !inlines.is_empty() {
                    blocks.push(Block::Paragraph(inlines));
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let inlines = parse_inlines(events);
                skip_end(events);
                blocks.push(Block::Heading {
                    level: level as u8,
                    inlines,
                    slug: String::new(),
                });
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_lowercase()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let text = collect_text_until_end(events);
                if lang == "mermaid" {
                    blocks.push(Block::Mermaid(text));
                } else {
                    blocks.push(Block::Code {
                        lang,
                        text: text.trim_end_matches('\n').to_owned(),
                    });
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                let inner = parse_blocks(events);
                skip_end(events);
                blocks.push(Block::Quote(inner));
            }
            Event::Start(Tag::List(start)) => {
                let mut items = Vec::new();
                loop {
                    match events.next() {
                        Some(Event::Start(Tag::Item)) => {
                            let checked = match events.peek() {
                                Some(Event::TaskListMarker(checked)) => {
                                    let checked = *checked;
                                    events.next();
                                    Some(checked)
                                }
                                _ => None,
                            };
                            let blocks = parse_blocks(events);
                            skip_end(events);
                            items.push(ListItem { checked, blocks });
                        }
                        Some(Event::End(TagEnd::List(_))) | None => break,
                        Some(_) => {}
                    }
                }
                blocks.push(Block::List { start, items });
            }
            Event::Start(Tag::Table(aligns)) => {
                let aligns = aligns
                    .into_iter()
                    .map(|a| match a {
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                        Alignment::Left | Alignment::None => Align::Left,
                    })
                    .collect();
                let mut header = Vec::new();
                let mut rows = Vec::new();
                loop {
                    match events.next() {
                        Some(Event::Start(Tag::TableHead)) => header = parse_cells(events),
                        Some(Event::Start(Tag::TableRow)) => rows.push(parse_cells(events)),
                        Some(Event::End(TagEnd::Table)) | None => break,
                        Some(_) => {}
                    }
                }
                blocks.push(Block::Table {
                    aligns,
                    header,
                    rows,
                });
            }
            Event::Start(Tag::HtmlBlock) => {
                let html = collect_text_until_end(events);
                let trimmed = html.trim();
                let is_comment = trimmed.starts_with("<!--") && trimmed.ends_with("-->");
                if !trimmed.is_empty() && !is_comment {
                    blocks.push(Block::Html(trimmed.to_owned()));
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                let mut inner = parse_blocks(events);
                skip_end(events);
                let marker = Inline::Text {
                    text: format!("[{label}] "),
                    style: Style {
                        bold: true,
                        ..Style::default()
                    },
                    link: None,
                };
                match inner.first_mut() {
                    Some(Block::Paragraph(inlines)) => inlines.insert(0, marker),
                    _ => inner.insert(0, Block::Paragraph(vec![marker])),
                }
                blocks.push(Block::Quote(inner));
            }
            Event::Start(Tag::MetadataBlock(_)) => {
                collect_text_until_end(events);
            }
            Event::Rule => blocks.push(Block::Rule),
            Event::Start(_) => {
                // Unsupported container: render its children inline with the parent.
                blocks.extend(parse_blocks(events));
                skip_end(events);
            }
            _ => {}
        }
    }
    blocks
}

fn parse_cells(events: &mut Events<'_>) -> Vec<Vec<Inline>> {
    let mut cells = Vec::new();
    loop {
        match events.next() {
            Some(Event::Start(Tag::TableCell)) => {
                cells.push(parse_inlines(events));
                skip_end(events);
            }
            Some(Event::End(TagEnd::TableHead | TagEnd::TableRow)) | None => break,
            Some(_) => {}
        }
    }
    cells
}

fn starts_inline(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_)
            | Event::SoftBreak
            | Event::HardBreak
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::Start(
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
                    | Tag::Superscript
                    | Tag::Subscript
            )
    )
}

enum Modifier {
    Bold,
    Italic,
    Strike,
    Link(String),
    Plain,
}

/// Consumes a run of inline events, stopping (without consuming) at the first block-level event
/// or at the `End` of the enclosing block.
fn parse_inlines(events: &mut Events<'_>) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut stack: Vec<Modifier> = Vec::new();

    loop {
        let Some(event) = events.peek() else { break };
        if stack.is_empty() && !starts_inline(event) {
            break;
        }
        let event = events.next().expect("peeked");

        let (style, link) = current_style(&stack);
        let mut push_text = |text: String, style: Style| {
            if let Some(Inline::Text {
                text: prev,
                style: prev_style,
                link: prev_link,
            }) = out.last_mut()
                && *prev_style == style
                && *prev_link == link
            {
                prev.push_str(&text);
                return;
            }
            out.push(Inline::Text {
                text,
                style,
                link: link.clone(),
            });
        };

        match event {
            Event::Text(text) => push_text(text.into_string(), style),
            Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => push_text(
                text.into_string(),
                Style {
                    code: true,
                    ..style
                },
            ),
            Event::SoftBreak => push_text(" ".to_owned(), style),
            Event::HardBreak => out.push(Inline::LineBreak),
            Event::InlineHtml(html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag.starts_with("<br") {
                    out.push(Inline::LineBreak);
                }
            }
            Event::FootnoteReference(label) => push_text(
                format!("[{label}]"),
                Style {
                    bold: true,
                    ..style
                },
            ),
            Event::Start(Tag::Emphasis) => stack.push(Modifier::Italic),
            Event::Start(Tag::Strong) => stack.push(Modifier::Bold),
            Event::Start(Tag::Strikethrough) => stack.push(Modifier::Strike),
            Event::Start(Tag::Link { dest_url, .. }) => {
                stack.push(Modifier::Link(dest_url.into_string()));
            }
            Event::Start(Tag::Superscript | Tag::Subscript) => stack.push(Modifier::Plain),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = collect_text_until_end(events);
                out.push(Inline::Image {
                    url: dest_url.into_string(),
                    alt,
                });
            }
            Event::End(_) => {
                stack.pop();
            }
            _ => {}
        }
    }
    out
}

fn current_style(stack: &[Modifier]) -> (Style, Option<String>) {
    let mut style = Style::default();
    let mut link = None;
    for modifier in stack {
        match modifier {
            Modifier::Bold => style.bold = true,
            Modifier::Italic => style.italic = true,
            Modifier::Strike => style.strike = true,
            Modifier::Link(url) => link = Some(url.clone()),
            Modifier::Plain => {}
        }
    }
    (style, link)
}

/// Collects all text inside the current container and consumes its `End`.
fn collect_text_until_end(events: &mut Events<'_>) -> String {
    let mut text = String::new();
    let mut depth = 0usize;
    for event in events.by_ref() {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) if depth == 0 => break,
            Event::End(_) => depth -= 1,
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                text.push_str(&t)
            }
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            _ => {}
        }
    }
    text
}

fn skip_end(events: &mut Events<'_>) {
    if matches!(events.peek(), Some(Event::End(_))) {
        events.next();
    }
}

/// Fold raw `<details>` / `</details>` HTML blocks into [`Block::Details`].
///
/// pulldown-cmark emits the open and close tags as HTML blocks and parses the
/// Markdown between them normally — same shape GitHub uses.
fn fold_details(blocks: Vec<Block>) -> Vec<Block> {
    let mut out = Vec::new();
    let mut iter = blocks.into_iter().peekable();
    while let Some(block) = iter.next() {
        match block {
            Block::Html(html) => {
                if let Some((summary, open)) = parse_details_open(&html) {
                    let mut inner = Vec::new();
                    let mut depth = 1usize;
                    while depth > 0 {
                        match iter.next() {
                            Some(Block::Html(h)) if parse_details_open(&h).is_some() => {
                                depth += 1;
                                inner.push(Block::Html(h));
                            }
                            Some(Block::Html(h)) if is_details_close(&h) => {
                                depth -= 1;
                                if depth > 0 {
                                    inner.push(Block::Html(h));
                                }
                            }
                            Some(b) => inner.push(b),
                            None => break,
                        }
                    }
                    out.push(Block::Details {
                        summary,
                        open,
                        blocks: fold_details(inner),
                    });
                } else if !is_details_close(&html) {
                    out.push(Block::Html(html));
                }
            }
            Block::Quote(inner) => out.push(Block::Quote(fold_details(inner))),
            Block::List { start, items } => out.push(Block::List {
                start,
                items: items
                    .into_iter()
                    .map(|item| ListItem {
                        checked: item.checked,
                        blocks: fold_details(item.blocks),
                    })
                    .collect(),
            }),
            Block::Details {
                summary,
                open,
                blocks,
            } => out.push(Block::Details {
                summary,
                open,
                blocks: fold_details(blocks),
            }),
            other => out.push(other),
        }
    }
    out
}

fn is_details_close(html: &str) -> bool {
    let trimmed = html.trim();
    trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("</details")
}

/// Parses a `<details…>` HTML block, returning `(summary text, open attribute)`.
fn parse_details_open(html: &str) -> Option<(String, bool)> {
    let trimmed = html.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() < 8 || !trimmed[..8].eq_ignore_ascii_case("<details") {
        return None;
    }
    let after = &trimmed[8..];
    // Next char must end the tag name: whitespace, `/`, or `>`.
    let first = after.chars().next()?;
    if !first.is_whitespace() && first != '>' && first != '/' {
        return None;
    }

    let open = has_boolean_attr(trimmed, "open");
    let summary = extract_summary(trimmed).unwrap_or_else(|| "Details".to_owned());
    Some((summary, open))
}

fn has_boolean_attr(html: &str, name: &str) -> bool {
    let lower: String = html
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let name = name.to_ascii_lowercase();
    for (idx, _) in lower.match_indices(&name) {
        let before_ok = idx == 0
            || lower
                .as_bytes()
                .get(idx - 1)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'<');
        if !before_ok {
            continue;
        }
        let after = &lower[idx + name.len()..];
        let next = after.chars().next();
        if next.is_none()
            || matches!(next, Some(c) if c.is_whitespace() || c == '>' || c == '/')
            || after.starts_with("=\"\"")
            || after.starts_with("=''")
            || after.starts_with("=open")
            || after.starts_with("=\"open\"")
            || after.starts_with("='open'")
        {
            return true;
        }
    }
    false
}

fn extract_summary(html: &str) -> Option<String> {
    let lower: String = html
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let start = lower.find("<summary")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end_rel = lower[after_open..].find("</summary>")?;
    let raw = html[after_open..after_open + end_rel].trim();
    let text = strip_tags(raw);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn strip_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for c in input.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn plain_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text: t, .. } => text.push_str(t),
            Inline::LineBreak => text.push(' '),
            Inline::Image { alt, .. } => text.push_str(alt),
        }
    }
    text
}

/// GitHub-compatible heading anchors, so `[x](#some-heading)` links written for GitHub work here.
pub fn slugify(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            ' ' => Some('-'),
            _ => None,
        })
        .collect()
}

fn assign_slugs(
    blocks: &mut [Block],
    outline: &mut Vec<OutlineEntry>,
    counts: &mut HashMap<String, usize>,
) {
    for block in blocks {
        match block {
            Block::Heading {
                level,
                inlines,
                slug,
            } => {
                let text = plain_text(inlines);
                let base = slugify(&text);
                let n = counts.entry(base.clone()).or_insert(0);
                *slug = if *n == 0 { base } else { format!("{base}-{n}") };
                *n += 1;
                outline.push(OutlineEntry {
                    level: *level,
                    text,
                    slug: slug.clone(),
                });
            }
            Block::Quote(inner) | Block::Details { blocks: inner, .. } => {
                assign_slugs(inner, outline, counts)
            }
            Block::List { items, .. } => {
                for item in items {
                    assign_slugs(&mut item.blocks, outline, counts);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_github() {
        assert_eq!(
            slugify("6.2 The forms engine (Abbey)"),
            "62-the-forms-engine-abbey"
        );
        assert_eq!(slugify("Step 1 — The \"up\""), "step-1--the-up");
    }

    #[test]
    fn tight_list_items_become_paragraphs() {
        let doc = Document::parse("- one **two**\n- [x] done\n");
        let Block::List { items, .. } = &doc.blocks[0] else {
            panic!("expected list")
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].checked, Some(true));
        assert!(matches!(items[0].blocks[0], Block::Paragraph(_)));
    }

    #[test]
    fn mermaid_fences_are_detected() {
        let doc = Document::parse("```mermaid\nflowchart LR\nA-->B\n```\n");
        assert!(matches!(doc.blocks[0], Block::Mermaid(_)));
    }

    #[test]
    fn duplicate_headings_get_suffixes() {
        let doc = Document::parse("# A\n## A\n");
        let slugs: Vec<_> = doc.outline.iter().map(|o| o.slug.as_str()).collect();
        assert_eq!(slugs, ["a", "a-1"]);
    }

    #[test]
    fn tables_parse() {
        let doc = Document::parse("| a | b |\n|---|--:|\n| 1 | **2** |\n");
        let Block::Table {
            aligns,
            header,
            rows,
        } = &doc.blocks[0]
        else {
            panic!("expected table")
        };
        assert_eq!(aligns, &[Align::Left, Align::Right]);
        assert_eq!(header.len(), 2);
        assert_eq!(rows[0].len(), 2);
    }

    #[test]
    fn details_wrap_markdown_body() {
        let doc = Document::parse(
            "Before\n\n<details><summary>KQL</summary>\n\n```kusto\nlet x = 1\n```\nTotals.\n\n</details>\n\nAfter\n",
        );
        assert!(matches!(doc.blocks[0], Block::Paragraph(_)));
        let Block::Details {
            summary,
            open,
            blocks,
        } = &doc.blocks[1]
        else {
            panic!("expected details, got {:?}", doc.blocks[1])
        };
        assert_eq!(summary, "KQL");
        assert!(!open);
        assert!(matches!(blocks[0], Block::Code { .. }));
        assert!(matches!(blocks[1], Block::Paragraph(_)));
        assert!(matches!(doc.blocks[2], Block::Paragraph(_)));
    }

    #[test]
    fn details_open_attribute() {
        let doc = Document::parse(
            "<details open>\n<summary>Shown</summary>\n\nHi\n\n</details>\n",
        );
        let Block::Details {
            summary, open, ..
        } = &doc.blocks[0]
        else {
            panic!("expected details")
        };
        assert_eq!(summary, "Shown");
        assert!(open);
    }
}

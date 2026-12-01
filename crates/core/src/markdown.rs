//! The part of Markdown the plugin system's changelog uses, as blocks the window draws:
//! headings, list items (nested by indentation) and paragraphs, with bold, inline code and
//! links inside. Everything else is shown as plain text.

/// A run of text inside a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Strong(String),
    Code(String),
    /// A link's text and its address (only `https://` addresses are kept as links).
    Link(String, String),
}

/// One block of the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A heading of level 1 to 6.
    Heading(u8, Vec<Span>),
    /// A list item; `depth` 0 is the outermost list.
    Item {
        depth: u8,
        spans: Vec<Span>,
    },
    Paragraph(Vec<Span>),
}

/// The deepest list nesting kept; deeper items are drawn at this depth.
const MAX_DEPTH: u8 = 4;

/// Splits `text` into blocks. Blank lines end a paragraph.
pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let flush = |paragraph: &mut String, blocks: &mut Vec<Block>| {
        if !paragraph.trim().is_empty() {
            blocks.push(Block::Paragraph(spans(paragraph.trim())));
        }
        paragraph.clear();
    };
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(hashes as u8, spans(trimmed.get(hashes + 1..).unwrap_or_default().trim())));
            continue;
        }
        let bullet = ["- ", "* ", "+ "].iter().find_map(|marker| trimmed.strip_prefix(marker));
        if let Some(rest) = bullet {
            flush(&mut paragraph, &mut blocks);
            let depth = u8::try_from(indent / 2).unwrap_or(MAX_DEPTH).min(MAX_DEPTH);
            blocks.push(Block::Item { depth, spans: spans(rest.trim()) });
            continue;
        }
        // A line indented under a list item continues it.
        if indent > 0
            && paragraph.is_empty()
            && let Some(Block::Item { spans: last, .. }) = blocks.last_mut()
        {
            last.push(Span::Text(" ".to_owned()));
            last.extend(spans(trimmed));
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(trimmed);
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

/// The inline runs of one block's text.
pub fn spans(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let taken = match c {
            '*' if rest.starts_with("**") => rest
                .get(2..)
                .and_then(|after| after.find("**").map(|end| (after, end)))
                .map(|(after, end)| (Span::Strong(after.get(..end).unwrap_or_default().to_owned()), 2 + end + 2)),
            '`' => rest.get(1..).and_then(|after| after.find('`').map(|end| (Span::Code(after.get(..end).unwrap_or_default().to_owned()), end + 2))),
            '[' => link(rest),
            _ => None,
        };
        match taken {
            Some((span, used)) => {
                if !plain.is_empty() {
                    out.push(Span::Text(std::mem::take(&mut plain)));
                }
                out.push(span);
                rest = rest.get(used..).unwrap_or_default();
            }
            None => {
                plain.push(c);
                rest = rest.get(c.len_utf8()..).unwrap_or_default();
            }
        }
    }
    if !plain.is_empty() {
        out.push(Span::Text(plain));
    }
    out
}

/// `[text](address)` at the start of `rest`: the span and the bytes it uses.
fn link(rest: &str) -> Option<(Span, usize)> {
    let close = rest.find("](")?;
    let text = rest.get(1..close)?;
    let after = rest.get(close + 2..)?;
    let end = after.find(')')?;
    let address = after.get(..end)?;
    if text.contains('[') || address.contains(char::is_whitespace) {
        return None;
    }
    let span = if address.starts_with("https://") { Span::Link(text.to_owned(), address.to_owned()) } else { Span::Text(text.to_owned()) };
    Some((span, close + 2 + end + 1))
}

/// The text of a block without its markup, for searching and for accessible names.
pub fn plain(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| match span {
            Span::Text(text) | Span::Strong(text) | Span::Code(text) | Span::Link(text, _) => text.as_str(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changelog_shape_is_understood() {
        let text = "# Changelog\n\n## v2.10.96\n\n- feat: add a **helper** [#116](https://github.com/x/y/issues/116)\n\n- **Settings**\n  - fix(`core`): clear badges\n    after turning off checks\n\nA plain\nparagraph.";
        let blocks = parse(text);
        assert_eq!(blocks[0], Block::Heading(1, vec![Span::Text("Changelog".into())]));
        assert_eq!(blocks[1], Block::Heading(2, vec![Span::Text("v2.10.96".into())]));
        assert_eq!(
            blocks[2],
            Block::Item {
                depth: 0,
                spans: vec![
                    Span::Text("feat: add a ".into()),
                    Span::Strong("helper".into()),
                    Span::Text(" ".into()),
                    Span::Link("#116".into(), "https://github.com/x/y/issues/116".into())
                ]
            }
        );
        let Block::Item { depth, spans } = &blocks[4] else { panic!("{:?}", blocks[4]) };
        assert_eq!(*depth, 1);
        assert_eq!(plain(spans), "fix(core): clear badges after turning off checks");
        assert_eq!(blocks[5], Block::Paragraph(vec![Span::Text("A plain paragraph.".into())]));
    }

    #[test]
    fn unclosed_markup_and_odd_links_stay_text() {
        assert_eq!(spans("a **b `c [d](e"), vec![Span::Text("a **b `c [d](e".into())]);
        assert_eq!(spans("[x](javascript:alert)"), vec![Span::Text("x".into())]);
        for text in ["#", "-", "******", "[](", "`", "ü**ä**"] {
            let _ = parse(text);
        }
    }
}

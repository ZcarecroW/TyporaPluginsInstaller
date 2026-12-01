//! The loader hook: the one `<script>` tag in Typora's `window.html` that makes Typora load the
//! community plugin system at start.
//!
//! The tag is the same one the project's own installer writes:
//! `<script src="typora://app/userData/plugins/loader.js" type="module"></script>`, placed right
//! before `</body></html>` at the end of the file. Typora 1.1 and 1.2 spell the user-data URL
//! `typora://userData`, later versions `typora://app/userData`; the file itself says which one it
//! uses, so the tag is written with the spelling found in it.
//!
//! Every function here works on text only. Reading and writing the file is the caller's job.

/// The two spellings of Typora's user-data URL, the longer first so it wins where both match.
const SCHEMES: [&str; 2] = ["typora://app/userData", "typora://userData"];
/// The end of the loader's address, after the user-data URL.
const LOADER: &str = "/plugins/loader.js";

/// What `window.html` says about the hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookState {
    /// The loader tag is there (exactly once).
    Present,
    /// The loader tag is there more than once (an old installer's mistake). Typora works, but a
    /// repair writes it once.
    Duplicated,
    /// No loader tag: Typora starts without the plugin system.
    Missing,
}

/// Why the hook could not be written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HookError {
    #[error("window.html does not name Typora's user-data folder, so the loader's address is unknown")]
    NoUserDataUrl,
}

/// The user-data URL as `window.html` spells it, if it names one.
pub fn user_data_url(html: &str) -> Option<&'static str> {
    // The loader tag itself names the URL too; look only at the rest of the file.
    let without = remove(html);
    SCHEMES.into_iter().find(|scheme| without.contains(scheme)).or_else(|| SCHEMES.into_iter().find(|scheme| html.contains(scheme)))
}

/// The loader tag for a user-data URL.
pub fn tag(user_data_url: &str) -> String {
    format!(r#"<script src="{user_data_url}{LOADER}" type="module"></script>"#)
}

/// Whether the hook is in `html`.
pub fn state(html: &str) -> HookState {
    match loader_tags(html).len() {
        0 => HookState::Missing,
        1 => HookState::Present,
        _ => HookState::Duplicated,
    }
}

/// `html` with exactly one loader tag, right before the closing `</body>` (before
/// `</body></html>` at the end of the file where the file ends that way). Every loader tag
/// that was there before is removed first, so this is safe to run again and again.
pub fn insert(html: &str) -> Result<String, HookError> {
    let url = user_data_url(html).ok_or(HookError::NoUserDataUrl)?;
    let script = tag(url);
    let mut text = remove(html);
    match last_index_ci(&text, "</body>") {
        Some(at) => text.insert_str(at, &script),
        None => {
            text.push_str("\r\n");
            text.push_str(&script);
        }
    }
    Ok(text)
}

/// `html` without any loader tag (and the white space right after each).
pub fn remove(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut from = 0;
    for (start, end) in loader_tags(html) {
        text.push_str(html.get(from..start).unwrap_or_default());
        from = end;
    }
    text.push_str(html.get(from..).unwrap_or_default());
    text
}

/// The byte ranges of every loader tag in `html`, each with the white space that follows it.
fn loader_tags(html: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut search = 0;
    while let Some(offset) = html.get(search..).and_then(|rest| index_ci(rest, "<script")) {
        let start = search + offset;
        search = start + "<script".len();
        // The opening tag ends at the next `>`.
        let Some(open_end) = html.get(start..).and_then(|rest| rest.find('>')).map(|at| start + at) else { break };
        let opening = html.get(start..open_end).unwrap_or_default();
        let Some(src) = attribute(opening, "src") else { continue };
        if !(src.contains("userData") && src.ends_with("plugins/loader.js")) {
            continue;
        }
        // Only white space may stand between the opening and the closing tag.
        let after_open = html.get(open_end + 1..).unwrap_or_default();
        let body = after_open.len() - after_open.trim_start().len();
        let close_at = open_end + 1 + body;
        if !html.get(close_at..).is_some_and(|rest| starts_with_ci(rest, "</script>")) {
            continue;
        }
        let mut end = close_at + "</script>".len();
        let rest = html.get(end..).unwrap_or_default();
        end += rest.len() - rest.trim_start().len();
        found.push((start, end));
        search = end;
    }
    found
}

/// The value of attribute `name` in an opening tag (`<script src="…" …`), quoted with `"` or `'`.
fn attribute<'a>(opening: &'a str, name: &str) -> Option<&'a str> {
    let lower = opening.to_ascii_lowercase();
    let mut search = 0;
    while let Some(offset) = lower.get(search..).and_then(|rest| rest.find(name)) {
        let at = search + offset;
        search = at + name.len();
        // A whole attribute name: white space before it, `=` after it (spaces allowed).
        let before_ok = lower.get(..at).and_then(|before| before.chars().last()).is_some_and(char::is_whitespace);
        let after = opening.get(at + name.len()..)?.trim_start();
        let Some(value) = after.strip_prefix('=').map(str::trim_start) else { continue };
        if !before_ok {
            continue;
        }
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let inner = value.get(1..)?;
        return inner.find(quote).and_then(|end| inner.get(..end));
    }
    None
}

fn index_ci(haystack: &str, needle: &str) -> Option<usize> {
    haystack.as_bytes().windows(needle.len()).position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn last_index_ci(haystack: &str, needle: &str) -> Option<usize> {
    haystack.as_bytes().windows(needle.len()).rposition(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn starts_with_ci(text: &str, prefix: &str) -> bool {
    text.as_bytes().get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The end of Typora 1.14's `window.html`, shortened.
    const TYPORA_1_14: &str = concat!(
        "<html><head><link href=\"typora://app/userData/themes/x.css\"></head><body>",
        "<script>SystemJS.import(\"./appsrc/window/frame.js\");</script>",
        "<script src=\"./lib.asar/pdf/pdf-lib.min.js\" defer=\"defer\" async></script></body></html>"
    );

    #[test]
    fn inserting_adds_one_tag_before_the_closing_body_with_the_files_own_url() {
        assert_eq!(state(TYPORA_1_14), HookState::Missing);
        let hooked = insert(TYPORA_1_14).unwrap();
        assert_eq!(state(&hooked), HookState::Present);
        assert!(hooked.ends_with(r#"<script src="typora://app/userData/plugins/loader.js" type="module"></script></body></html>"#));
        // Everything else is untouched.
        assert_eq!(remove(&hooked), TYPORA_1_14);
    }

    #[test]
    fn inserting_twice_changes_nothing_more_and_duplicates_are_repaired() {
        let once = insert(TYPORA_1_14).unwrap();
        assert_eq!(insert(&once).unwrap(), once);
        let script = tag("typora://app/userData");
        let doubled = TYPORA_1_14.replace("</body>", &format!("{script}\n  {script}</body>"));
        assert_eq!(state(&doubled), HookState::Duplicated);
        assert_eq!(insert(&doubled).unwrap(), once);
    }

    #[test]
    fn the_older_url_spelling_is_kept() {
        let old = "<html><body><link href=\"typora://userData/x.css\"></body></html>";
        let hooked = insert(old).unwrap();
        assert!(hooked.contains(r#"src="typora://userData/plugins/loader.js""#), "{hooked}");
    }

    #[test]
    fn a_file_without_a_user_data_url_is_refused() {
        assert_eq!(insert("<html><body></body></html>"), Err(HookError::NoUserDataUrl));
    }

    #[test]
    fn tags_written_by_hand_are_recognised_and_removed() {
        for variant in [
            "<SCRIPT type='module' src='typora://app/userData/plugins/loader.js'></SCRIPT>",
            "<script  src = \"typora://userData/plugins/loader.js\" type=\"module\" >  </script>",
        ] {
            let html = TYPORA_1_14.replace("</body>", &format!("{variant}\r\n</body>"));
            assert_eq!(state(&html), HookState::Present, "{variant}");
            assert_eq!(remove(&html), TYPORA_1_14, "{variant}");
        }
    }

    #[test]
    fn other_scripts_and_lookalikes_stay() {
        for other in [
            "<script src=\"typora://app/userData/plugins/other.js\"></script>",
            "<script data-src=\"typora://app/userData/plugins/loader.js\"></script>",
            "<script src=\"typora://app/userData/plugins/loader.js\">alert(1)</script>",
        ] {
            let html = TYPORA_1_14.replace("</body>", &format!("{other}</body>"));
            assert_eq!(state(&html), HookState::Missing, "{other}");
            assert_eq!(remove(&html), html, "{other}");
        }
    }

    #[test]
    fn a_file_without_a_closing_body_gets_the_tag_at_the_end() {
        let html = "<link href=\"typora://app/userData/x.css\">";
        let hooked = insert(html).unwrap();
        assert!(hooked.starts_with(html) && hooked.ends_with("</script>"));
        assert_eq!(state(&hooked), HookState::Present);
    }

    #[test]
    fn hostile_text_does_not_panic() {
        for text in ["", "<script", "<script src=\"", "<script src='typora://app/userData/plugins/loader.js'", "ü<script>ä", "</body"] {
            let _ = state(text);
            let _ = remove(text);
            let _ = insert(text);
        }
    }
}

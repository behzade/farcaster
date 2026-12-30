use std::path::{Component, Path, PathBuf};

use markdown::mdast::Node;
use serde_json::{Map, Value};
use url::Url;

use super::{GitActions, Presentation};

const BROWSER: &str = "::browser-complete{";
const STAGE: &str = "::git-stage{";
const COMMIT: &str = "::git-commit{";
const REVIEW: &str = "::code-comment{";
const INBOX: &str = "::inbox-item{";
const FILE_CITATION: &str = ":codex-file-citation{";
const VISUAL: &str = "\u{e200}visualize\u{e202}";
const CITE: &str = "\u{e200}cite\u{e202}";
const END: char = '\u{e201}';

pub(super) fn candidate(text: &str) -> bool {
    text.contains('\u{e200}')
        || text.contains(FILE_CITATION)
        || partial_file_prefix(text).is_some()
        || text.starts_with("::")
        || text.contains("\n::")
}

fn partial_file_prefix(text: &str) -> Option<usize> {
    let pos = text.rfind(':')?;
    (FILE_CITATION.starts_with(&text[pos..]) && file_boundary(&text[..pos])).then_some(pos)
}

fn file_boundary(before: &str) -> bool {
    before.is_empty() || before.ends_with(char::is_whitespace) || before.ends_with(['(', '[', '*'])
}

// Follow the enclosing Markdown nodes so code, links and quotes stay literal.
fn in_prose(node: &Node, offset: usize) -> bool {
    match node {
        Node::Text(text) => text
            .position
            .as_ref()
            .is_some_and(|p| (p.start.offset..p.end.offset).contains(&offset)),
        Node::Link(_) | Node::LinkReference(_) | Node::Blockquote(_) => false,
        _ => node.children().is_some_and(|children| {
            let index =
                children.partition_point(|n| n.position().is_some_and(|p| p.end.offset <= offset));
            children
                .get(index)
                .is_some_and(|child| in_prose(child, offset))
        }),
    }
}

pub(super) fn project(source: &str, streaming: bool) -> Option<Presentation> {
    let root = markdown::to_mdast(source, &markdown::ParseOptions::gfm()).ok()?;
    let allowed = |offset| in_prose(&root, offset);
    let text = if streaming {
        visible_prefix(source, &allowed)
    } else {
        source
    };
    if allowed(0)
        && let Some(title) = single_field(text.trim_end(), BROWSER, "title")
    {
        return Some(Presentation::Activity(title));
    }

    let (body, git) = git_footer(text, &allowed);
    let mut text = render_body(body, &allowed);
    if git.is_some() && text.is_empty() {
        text.push_str("Git");
    }
    (git.is_some() || text != source).then_some(Presentation::Reply { text, git })
}

fn render_body(body: &str, allowed: &impl Fn(usize) -> bool) -> String {
    let mut text = String::with_capacity(body.len());
    let mut offset = 0;
    for raw in body.split_inclusive('\n') {
        let line = raw.trim_end();
        if (line.starts_with("::") || line.starts_with(VISUAL))
            && allowed(offset)
            && let Some(replacement) = line_display(line, line == body.trim_end())
        {
            text.push_str(&replacement);
            if raw.ends_with('\n') {
                text.push('\n');
            }
        } else {
            let mut start = 0;
            for (pos, _) in raw.match_indices([':', '\u{e200}']) {
                if pos >= start
                    && allowed(offset + pos)
                    && let Some((replacement, tail)) = inline_citation(raw, pos)
                {
                    text.push_str(&raw[start..pos]);
                    text.push_str(&replacement);
                    start = raw.len() - tail.len();
                }
            }
            text.push_str(&raw[start..]);
        }
        offset += raw.len();
    }
    text
}

fn last_line(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('\n').map_or(0, |i| i + 1))
}

fn visible_prefix<'a>(source: &'a str, allowed: &impl Fn(usize) -> bool) -> &'a str {
    let (body, last) = last_line(source);
    // A closing brace can also be part of a quoted filename.
    let unfinished_file = last.rfind(FILE_CITATION).filter(|&pos| {
        file_boundary(&last[..pos]) && take_attributes(&last[pos..], FILE_CITATION).is_none()
    });
    if let Some(pos) = unfinished_file.or_else(|| partial_file_prefix(last))
        && allowed(body.len() + pos)
    {
        return &source[..body.len() + pos];
    }
    if !last.is_empty()
        && allowed(body.len())
        && [BROWSER, STAGE, COMMIT, REVIEW, INBOX]
            .iter()
            .any(|prefix| {
                prefix.starts_with(last)
                    || (last.starts_with(prefix) && !last.trim_end().ends_with('}'))
            })
    {
        return body;
    }
    if let Some(offset) = source.rfind('\u{e200}')
        && allowed(offset)
        && !source[offset..].contains(END)
        && [CITE, VISUAL].iter().any(|prefix| {
            prefix.starts_with(&source[offset..]) || source[offset..].starts_with(prefix)
        })
    {
        return &source[..offset];
    }
    source
}

fn git_footer<'a>(
    mut text: &'a str,
    allowed: &impl Fn(usize) -> bool,
) -> (&'a str, Option<GitActions>) {
    let mut cwd = None;
    let mut staged = false;
    let mut committed = false;
    loop {
        let (body, line) = last_line(text.trim_end());
        let stage = line.starts_with(STAGE);
        let Some(path) = single_field(line, if stage { STAGE } else { COMMIT }, "cwd") else {
            break;
        };
        let path = PathBuf::from(path);
        if !allowed(body.len())
            || !path.is_absolute()
            || cwd.as_ref().is_some_and(|dir| dir != &path)
        {
            break;
        }
        cwd = Some(path);
        staged |= stage;
        committed |= !stage;
        text = body.trim_end();
    }
    // Historical replies must never fall back to the current HEAD.
    let git = cwd.map(|cwd| GitActions {
        cwd,
        staged,
        commits: committed.then(|| revisions(text)),
    });
    (text, git)
}

// Commit replies often contain other IDs. Keep hashes as whole words, never
// fragments of paths, UUIDs, addresses or version strings. An all-digit short
// hash needs a commit cue to distinguish it from a ticket or account number.
fn revisions(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    for line in text.lines() {
        let mut offset = 0;
        for token in line.split_inclusive(|c: char| c.is_whitespace() || "`*()[],;:".contains(c)) {
            let prefix = &line[..offset];
            offset += token.len();
            let word = token.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if !matches!(word.len(), 7..=40 | 64) || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            if word.bytes().all(|b| b.is_ascii_digit())
                || word.bytes().all(|b| b.is_ascii_alphabetic())
            {
                let cue = prefix
                    .trim_end_matches([' ', '`', '(', ':', '*'])
                    .to_ascii_lowercase();
                if !cue.is_empty()
                    && !cue.ends_with(" as")
                    && !cue.contains("commit")
                    && !cue.ends_with("sha")
                {
                    continue;
                }
            }
            if !result.iter().any(|r| r == word) {
                result.push(word.to_owned());
                if result.len() == 16 {
                    return result;
                }
            }
        }
    }
    result
}

fn inline_citation(line: &str, pos: usize) -> Option<(String, &str)> {
    let (before, rest) = line.split_at(pos);
    if let Some(payload) = rest.strip_prefix(CITE) {
        // Saved messages contain opaque search IDs without URLs.
        let (refs, tail) = payload.split_once(END)?;
        return refs
            .split('\u{e202}')
            .all(valid_reference)
            .then(|| ("*(source unavailable)*".into(), tail));
    }
    if !file_boundary(before) {
        return None;
    }
    let (fields, tail) = take_attributes(rest, FILE_CITATION)?;
    Some((file_citation(fields)?, tail))
}

fn valid_reference(id: &str) -> bool {
    id.strip_prefix("turn").is_some_and(|suffix| {
        suffix.starts_with(|c: char| c.is_ascii_digit())
            && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn line_display(line: &str, standalone: bool) -> Option<String> {
    if let Some(payload) = line.strip_prefix(VISUAL).and_then(|s| s.strip_suffix(END)) {
        let mut fields = serde_json::from_str::<Map<String, Value>>(payload).ok()?;
        let path = string(&mut fields, "path")?;
        let title = string(&mut fields, "title").unwrap_or_else(|| "Open visualization".into());
        return file_link(&title, &path, None);
    }
    if let Some(mut fields) = attributes(line, INBOX) {
        let title = string(&mut fields, "title")?;
        let summary = string(&mut fields, "summary")?;
        return fields.is_empty().then(|| {
            if standalone {
                format!("**{title}**\n\n{summary}")
            } else {
                String::new()
            }
        });
    }
    review_comment(attributes(line, REVIEW)?)
}

fn review_comment(mut fields: Map<String, Value>) -> Option<String> {
    let title = string(&mut fields, "title")?;
    let body = fields.remove("body")?;
    let body = body.as_str().filter(|body| !body.trim().is_empty())?;
    let file = string(&mut fields, "file")?;
    let start = fields.remove("start")?.as_u64().filter(|n| *n > 0)?;
    let end = match fields.remove("end") {
        Some(end) => end.as_u64().filter(|n| *n >= start)?,
        None => start,
    };
    let mut label = format!("{file}:{start}");
    if end > start {
        label.push_str(&format!("–{end}"));
    }
    let link = file_link(&label, &file, Some(start))?;
    let priority = match fields.remove("priority") {
        Some(value) => format!("P{} · ", value.as_u64()?),
        None => String::new(),
    };
    fields.remove("confidence");
    fields.is_empty().then(|| {
        format!(
            "> **{priority}{title}**  \n> {link}  \n> {}\n",
            body.replace('\n', "\n> ")
        )
    })
}

fn file_citation(mut fields: Map<String, Value>) -> Option<String> {
    let path = string(&mut fields, "path")?;
    let name = Path::new(&path).file_name()?.to_str()?;
    if fields.contains_key("artifact_kind") {
        string(&mut fields, "artifact_kind")?;
    }
    let label = match string(&mut fields, "purpose")?.as_str() {
        "source" if fields.contains_key("page_number") => {
            let page = string(&mut fields, "page_number")?
                .parse::<std::num::NonZeroU32>()
                .ok()?;
            format!("{name} · p. {page}")
        }
        "source" if fields.contains_key("sheet") => {
            let sheet = string(&mut fields, "sheet")?;
            let range = string(&mut fields, "range")?;
            format!("{name} · {sheet}!{range}")
        }
        "output" | "source" => name.to_owned(),
        _ => return None,
    };
    if !fields.is_empty() {
        return None;
    }
    file_link(&label, &path, None)
}

fn file_link(label: &str, path: &str, line: Option<u64>) -> Option<String> {
    // Keep local paths usable in Markdown renderers which strip file: URLs.
    // Relative review paths resolve against the session project.
    let relative = Path::new(path).is_relative();
    if path.starts_with("//")
        || (relative && (line.is_none() || path.contains(':')))
        || Path::new(path)
            .components()
            .any(|c| c == Component::ParentDir)
    {
        return None;
    }
    let mut url = Url::from_file_path(Path::new("/").join(path)).ok()?;
    if let Some(line) = line {
        url.set_fragment(Some(&format!("L{line}")));
    }
    let label = label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let target = &url[url::Position::BeforePath..];
    let target = if relative {
        target.strip_prefix('/')?
    } else {
        target
    };
    Some(format!("[{label}](<{target}>)"))
}

fn single_field(line: &str, prefix: &str, key: &str) -> Option<String> {
    let mut fields = attributes(line, prefix)?;
    if fields.len() != 1 {
        return None;
    }
    string(&mut fields, key)
}

fn string(fields: &mut Map<String, Value>, key: &str) -> Option<String> {
    let Value::String(value) = fields.remove(key)? else {
        return None;
    };
    (!value.trim().is_empty() && !value.contains(['\0', '\r', '\n'])).then_some(value)
}

fn attributes(line: &str, prefix: &str) -> Option<Map<String, Value>> {
    let (fields, tail) = take_attributes(line, prefix)?;
    tail.is_empty().then_some(fields)
}

// Values use JSON string escaping. Splitting on whitespace or '}' loses quoted
// paths, braces in code examples, and escaped quotes in review comments.
fn take_attributes<'a>(line: &'a str, prefix: &str) -> Option<(Map<String, Value>, &'a str)> {
    let mut rest = line.strip_prefix(prefix)?.trim_start();
    let mut fields = Map::new();
    loop {
        if let Some(tail) = rest.strip_prefix('}') {
            return Some((fields, tail));
        }
        let (key, tail) = rest.split_once('=')?;
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_') {
            return None;
        }
        let mut values = serde_json::Deserializer::from_str(tail).into_iter::<Value>();
        let value = values.next()?.ok()?;
        if !(value.is_number() || value.is_string()) || fields.insert(key.into(), value).is_some() {
            return None;
        }
        rest = &tail[values.byte_offset()..];
        if !rest.starts_with([' ', '}']) {
            return None;
        }
        rest = rest.trim_start();
    }
}

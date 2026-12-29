use crate::runtime::NotificationKind;
use markdown::mdast::Node;

pub(super) fn title(name: &str) -> String {
    compact_line(name, 120)
}

pub(super) fn desktop_lines(
    kind: NotificationKind,
    name: Option<&str>,
    fallback: String,
    preview: String,
) -> (String, String) {
    if kind.input_id().is_some() && preview.is_empty() {
        return (title(name.unwrap_or("Untitled session")), fallback);
    }
    let name = title(name.unwrap_or(&fallback));
    match kind {
        NotificationKind::Failed if preview.is_empty() => (name, "Turn failed".into()),
        NotificationKind::Failed => (format!("Failed · {name}"), preview),
        NotificationKind::Completed if preview.is_empty() => (name, "Turn completed".into()),
        _ => (name, preview),
    }
}

pub(super) fn preview(kind: NotificationKind, body: &str) -> String {
    // Keep approval prompts literal. Only parse a bounded prefix of replies
    // so long link destinations don't crowd out the text.
    let start = &body[..body.floor_char_boundary(2048)];
    let mut plain = String::new();
    if kind == NotificationKind::Completed
        && start.contains(['[', '*', '`', '#', '_'])
        && let Ok(root) = markdown::to_mdast(start, &markdown::ParseOptions::gfm())
    {
        append_text(&root, &mut plain);
    }
    if plain.trim().is_empty() {
        return compact_line(body, 240);
    }
    if start.len() < body.len() {
        plain.push('…');
    }
    compact_line(&plain, 240)
}

fn append_text(node: &Node, text: &mut String) {
    if let Some(children) = node.children() {
        for child in children {
            append_text(child, text);
        }
    } else {
        match node {
            Node::Image(image) => text.push_str(&image.alt),
            Node::ImageReference(image) => text.push_str(&image.alt),
            _ => text.push_str(&node.to_string()),
        }
    }
    if matches!(
        node,
        Node::Paragraph(_) | Node::Heading(_) | Node::Code(_) | Node::TableCell(_) | Node::Break(_)
    ) {
        text.push(' ');
    }
}

fn compact_line(text: &str, limit: usize) -> String {
    let mut chars = text
        .split_whitespace()
        .flat_map(|word| std::iter::once(' ').chain(word.chars()))
        .skip(1);
    let mut line: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        line.pop();
        line.push('…');
    }
    line
}

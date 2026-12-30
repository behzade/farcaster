use crate::protocol::{SlashCommand, SlashCommandSource};
pub(crate) use farcaster_conversation::invocations::invocation_token;

const SOURCES: &[(&str, &str)] = &[
    ("commit", include_str!("../../../prompts/commit.md")),
    ("simplify", include_str!("../../../prompts/simplify.md")),
    (
        "simplify-commit",
        include_str!("../../../prompts/simplify-commit.md"),
    ),
    ("show", include_str!("../../../prompts/show.md")),
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Expansion {
    pub(crate) display: String,
    pub(crate) message: String,
    pub(crate) resolution: String,
}

pub(crate) fn commands() -> Vec<SlashCommand> {
    SOURCES
        .iter()
        .map(|(name, source)| {
            let (description, _) = parse(source);
            SlashCommand {
                name: (*name).into(),
                description,
                source: SlashCommandSource::Prompt,
            }
        })
        .collect()
}

pub(crate) fn expand(input: &str) -> Option<Expansion> {
    let resolution = expand_body(input, SOURCES, &mut Vec::new())?;
    Some(Expansion {
        display: input.into(),
        message: resolution.clone(),
        resolution,
    })
}

fn expand_body(
    input: &str,
    sources: &[(&str, &'static str)],
    active: &mut Vec<usize>,
) -> Option<String> {
    let mut resolution = String::new();
    let mut cursor = 0;
    for (start, _, token) in tokens(input) {
        let token = invocation_token(token);
        let Some(name) = token.strip_prefix('$') else {
            continue;
        };
        let name = name.strip_prefix("prompt:").unwrap_or(name);
        let Some(index) = sources.iter().position(|(candidate, _)| *candidate == name) else {
            continue;
        };
        if active.contains(&index) {
            continue;
        }
        active.push(index);
        let body = parse(sources[index].1).1;
        let expanded = expand_body(&body, sources, active).unwrap_or(body);
        active.pop();
        resolution.push_str(&input[cursor..start]);
        resolution.push_str(&expanded);
        cursor = start + token.len();
    }
    if cursor == 0 {
        return None;
    }
    resolution.push_str(&input[cursor..]);
    Some(resolution)
}

fn parse(source: &'static str) -> (Option<String>, String) {
    let Some(rest) = source.strip_prefix("---\n") else {
        return (None, source.trim().into());
    };
    let Some((frontmatter, body)) = rest.split_once("\n---\n") else {
        return (None, source.trim().into());
    };
    let description = frontmatter.lines().find_map(|line| {
        line.strip_prefix("description:")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    });
    (description, body.trim().into())
}

pub(super) fn tokens(input: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    use farcaster_conversation::markdown_chunks::{markdown_fence, markdown_fence_closes};

    // Quoted replies and pasted terminal output are literal, even if they
    // contain a prompt name such as $commit.
    let mut fence = None;
    input
        .lines()
        .filter(move |line| {
            if let Some(open) = fence {
                if markdown_fence_closes(line, open) {
                    fence = None;
                }
                return false;
            }
            fence = markdown_fence(line, 0, line.len());
            fence.is_none() && !line.trim_start().starts_with('>')
        })
        .flat_map(str::split_whitespace)
        .map(|token| {
            let range = input.substr_range(token).expect("token from input");
            (range.start, range.end, token)
        })
}

#[cfg(test)]
#[path = "prompt_fragments_tests.rs"]
mod tests;

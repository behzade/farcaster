use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
};

use crate::{
    app::composer::prompt_fragments,
    protocol::{SlashCommand, SlashCommandSource},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComposerSuggestion {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) sigil: char,
}

thread_local! {
    static SUGGESTION_MATCHER: RefCell<Matcher> = RefCell::new(Matcher::new(Config::DEFAULT));
}

pub(super) fn fuzzy_suggestions(
    suggestions: impl IntoIterator<Item = ComposerSuggestion>,
    query: &str,
) -> Vec<ComposerSuggestion> {
    if query.is_empty() {
        return suggestions.into_iter().collect();
    }
    let pattern = Atom::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
        false,
    );
    SUGGESTION_MATCHER.with(|matcher| {
        let mut matcher = matcher.borrow_mut();
        let mut buffer = Vec::new();
        let mut matches = suggestions
            .into_iter()
            .filter_map(|suggestion| {
                let score =
                    pattern.score(Utf32Str::new(&suggestion.name, &mut buffer), &mut matcher)?;
                Some((suggestion, score))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(suggestion, score)| {
            std::cmp::Reverse((suggestion.name.eq_ignore_ascii_case(query), *score))
        });
        matches
            .into_iter()
            .map(|(suggestion, _)| suggestion)
            .collect()
    })
}

pub(crate) fn contains_invocation(input: &str, commands: &[SlashCommand]) -> bool {
    recognized_invocations(input, commands).next().is_some()
}

pub(crate) fn recognized_invocations(
    input: &str,
    commands: &[SlashCommand],
) -> impl Iterator<Item = (std::ops::Range<usize>, SlashCommandSource)> {
    let aliases = invocable_commands(commands);
    prompt_fragments::tokens(input).filter_map(move |(start, _, token)| {
        let token = prompt_fragments::invocation_token(token);
        let name = token.strip_prefix('$')?;
        let (_, command) = aliases.iter().find(|(alias, _)| alias == name)?;
        Some((start..start + token.len(), command.source))
    })
}

pub(crate) fn suggestions(input: &str, commands: &[SlashCommand]) -> Vec<ComposerSuggestion> {
    let Some(query) = invocation_query(input) else {
        return Vec::new();
    };
    let mut ordered = invocable_commands(commands);
    if query.is_empty()
        && !ordered
            .iter()
            .take(8)
            .any(|(_, command)| command.source == SlashCommandSource::Skill)
        && let Some(index) = ordered
            .iter()
            .position(|(_, command)| command.source == SlashCommandSource::Skill)
    {
        let skill = ordered.remove(index);
        let index = 7.min(ordered.len());
        ordered.insert(index, skill);
    }
    let suggestions = ordered.into_iter().map(|(name, command)| {
        let kind = if command.source == SlashCommandSource::Prompt {
            "Prompt"
        } else {
            "Skill"
        };
        ComposerSuggestion {
            name,
            description: Some(match &command.description {
                Some(description) => format!("{kind} · {description}"),
                None => kind.into(),
            }),
            sigil: '$',
        }
    });
    fuzzy_suggestions(suggestions, query)
}

pub(crate) fn complete(input: &str, cursor: usize, sigil: char, name: &str) -> (String, usize) {
    let token_start = input[..cursor]
        .rfind(char::is_whitespace)
        .map_or(0, |index| index + 1);
    let replacement = format!("{sigil}{name} ");
    let suffix = input[cursor..]
        .strip_prefix(' ')
        .unwrap_or(&input[cursor..]);
    let text = format!("{}{}{}", &input[..token_start], replacement, suffix);
    let cursor = token_start + replacement.len();
    (text, cursor)
}

pub(in crate::app) fn invocation_query(input: &str) -> Option<&str> {
    let token = input
        .rsplit_once(char::is_whitespace)
        .map_or(input, |(_, token)| token);
    let name = token.strip_prefix('$')?;
    name.chars()
        .all(|character| {
            character.is_alphabetic()
                || character.is_ascii_digit()
                || matches!(character, ':' | '_' | '-')
        })
        .then_some(name)
}

pub(in crate::app) fn invocable_commands(
    commands: &[SlashCommand],
) -> Vec<(String, &SlashCommand)> {
    static BUILTINS: LazyLock<Vec<SlashCommand>> = LazyLock::new(prompt_fragments::commands);
    let mut invocable = Vec::new();
    let mut seen = HashSet::new();
    let mut counts = HashMap::new();
    for command in BUILTINS.iter().chain(commands).filter(|command| {
        matches!(
            command.source,
            SlashCommandSource::Prompt | SlashCommandSource::Skill
        )
    }) {
        if seen.insert((invocation_source_name(command.source), &command.name)) {
            *counts.entry(invocation_name(command)).or_insert(0usize) += 1;
            invocable.push(command);
        }
    }
    invocable
        .into_iter()
        .map(|command| {
            let bare = invocation_name(command);
            let alias = if counts[bare] == 1 {
                bare.to_owned()
            } else {
                format!("{}:{bare}", invocation_source_name(command.source))
            };
            (alias, command)
        })
        .collect()
}

fn invocation_name(command: &SlashCommand) -> &str {
    if command.source == SlashCommandSource::Skill {
        command.name.strip_prefix("skill:").unwrap_or(&command.name)
    } else {
        &command.name
    }
}

fn invocation_source_name(source: SlashCommandSource) -> &'static str {
    match source {
        SlashCommandSource::Prompt => "prompt",
        SlashCommandSource::Skill => "skill",
        SlashCommandSource::Extension => "extension",
    }
}

#[cfg(test)]
#[path = "user_invocations_tests.rs"]
mod tests;

pub fn invocation_token(token: &str) -> &str {
    token.trim_end_matches(['.', ',', ';', ':', '!', '?'])
}

pub fn resolved_contains_skill(resolved: &str) -> bool {
    resolved.contains("<skill name=")
}

fn skill_name(token: &str) -> Option<&str> {
    token
        .strip_prefix('$')
        .map(|name| name.strip_prefix("skill:").unwrap_or(name))
        .or_else(|| token.strip_prefix("/skill:"))
}

fn is_prompt(token: &str) -> bool {
    token
        .strip_prefix('$')
        .is_some_and(|name| is_name(name) && name.bytes().any(|byte| byte.is_ascii_lowercase()))
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b':' | b'_' | b'-')
        })
}

pub fn is_mixed_invocation_message(display: &str, resolved: &str) -> bool {
    let has_skill = resolved_contains_skill(resolved);
    display
        .split_whitespace()
        .map(invocation_token)
        .any(|token| {
            if has_skill {
                !skill_name(token).is_some_and(is_name)
            } else {
                !is_prompt(token)
            }
        })
}

pub fn highlighted_invocation_markdown(display: &str, resolved: &str) -> String {
    let skills = resolved_contains_skill(resolved).then(|| {
        resolved
            .split("<skill name=\"")
            .skip(1)
            .filter_map(|part| part.split_once('"').map(|(name, _)| name))
            .collect::<Vec<_>>()
    });
    let mut markdown = String::with_capacity(display.len());
    for chunk in display.split_inclusive(char::is_whitespace) {
        let token = invocation_token(chunk.trim_end());
        let recognized = match &skills {
            Some(names) => skill_name(token).is_some_and(|name| names.contains(&name)),
            None => is_prompt(token),
        };
        if recognized {
            markdown.push('`');
            markdown.push_str(token);
            markdown.push('`');
            markdown.push_str(&chunk[token.len()..]);
        } else {
            markdown.push_str(chunk);
        }
    }
    markdown
}

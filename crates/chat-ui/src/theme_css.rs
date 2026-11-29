use gpui::{Pixels, px};

pub const THEME_FILES: [&str; 5] = [
    include_str!("../../../assets/themes/farcaster.css"),
    include_str!("../../../assets/themes/everforest-dark.css"),
    include_str!("../../../assets/themes/everforest-light.css"),
    include_str!("../../../assets/themes/rose-pine.css"),
    include_str!("../../../assets/themes/rose-pine-dawn.css"),
];

#[derive(Clone, Copy)]
pub enum Appearance {
    Dark,
    Light,
}

pub struct ThemeBlock {
    pub name: String,
    pub appearance: Appearance,
    pub declarations: Vec<(String, String)>,
}

pub fn parse(css: &str) -> Result<Vec<ThemeBlock>, String> {
    let css = strip_comments(css)?;
    let mut themes = Vec::new();
    let mut rest = css.as_str();
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].trim();
        let Some(close) = rest[open..].find('}') else {
            return Err("A theme block is missing its closing brace.".to_owned());
        };
        let body = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        if !selector.is_empty() {
            themes.push(parse_block(selector, body)?);
        }
    }
    if !rest.trim().is_empty() {
        return Err("Unexpected text outside a theme block.".to_owned());
    }
    Ok(themes)
}

fn parse_block(selector: &str, body: &str) -> Result<ThemeBlock, String> {
    let name = attribute(selector, "data-theme")
        .ok_or_else(|| "Every theme block needs data-theme=\"Name\".".to_owned())?;
    let appearance = match attribute(selector, "data-appearance").as_deref() {
        None | Some("dark") => Appearance::Dark,
        Some("light") => Appearance::Light,
        Some(other) => {
            return Err(format!(
                "{name} has an unknown data-appearance: {other}. Use dark or light."
            ));
        }
    };
    let declarations = body
        .split(';')
        .filter(|declaration| !declaration.trim().is_empty())
        .map(|declaration| {
            let (key, value) = declaration
                .split_once(':')
                .ok_or_else(|| format!("{name} has a declaration without a value."))?;
            let key = key.trim().strip_prefix("--").ok_or_else(|| {
                format!(
                    "{name} uses {}. Only --color-token declarations are read.",
                    key.trim()
                )
            })?;
            Ok((key.to_owned(), value.trim().to_owned()))
        })
        .collect::<Result<_, String>>()?;
    Ok(ThemeBlock {
        name,
        appearance,
        declarations,
    })
}

pub fn parse_length(value: &str) -> Option<Pixels> {
    let number = value
        .trim()
        .strip_suffix("px")?
        .trim()
        .parse::<f32>()
        .ok()?;
    (number.is_finite() && number >= 0.0).then(|| px(number))
}

fn attribute(selector: &str, name: &str) -> Option<String> {
    let mut rest = selector;
    while let Some(start) = rest.find('[') {
        let (key, value) = rest[start + 1..].split_once('=')?;
        let value = value.trim_start();
        let mut chars = value.char_indices();
        let (_, quote @ ('"' | '\'')) = chars.next()? else {
            return None;
        };
        let mut parsed = String::new();
        loop {
            let (index, character) = chars.next()?;
            if character == quote {
                rest = value[index + character.len_utf8()..]
                    .trim_start()
                    .strip_prefix(']')?;
                break;
            }
            if character == '\\' {
                parsed.push(chars.next()?.1);
            } else {
                parsed.push(character);
            }
        }
        if key.trim() == name {
            return Some(parsed);
        }
    }
    None
}

fn strip_comments(css: &str) -> Result<String, String> {
    let mut stripped = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let mut quote = None;
    while let Some(character) = chars.next() {
        if let Some(delimiter) = quote {
            stripped.push(character);
            if character == '\\' {
                let escaped = chars.next().ok_or("A quoted theme value is incomplete.")?;
                stripped.push(escaped);
            } else if character == delimiter {
                quote = None;
            }
        } else if character == '/' && chars.peek() == Some(&'*') {
            chars.next();
            loop {
                let next = chars
                    .next()
                    .ok_or("A CSS comment is missing its closing */.")?;
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else {
            if character == '"' || character == '\'' {
                quote = Some(character);
            }
            stripped.push(character);
        }
    }
    if quote.is_some() {
        return Err("A quoted theme value is incomplete.".to_owned());
    }
    Ok(stripped)
}

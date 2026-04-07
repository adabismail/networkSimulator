#[derive(Debug, Clone)]
pub struct Tok {
    pub text: String,
    pub quoted: bool,
}

// Splits one line into words. "double quotes" keep spaces, \" and \n work
// inside them, and key="some value" stays a single word. '#' starts a comment.
pub fn tokenize(line: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '#' {
            break;
        }
        let quoted = c == '"';
        let mut text = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            chars.next();
            if c != '"' {
                text.push(c);
                continue;
            }
            loop {
                match chars.next() {
                    None => return Err("unterminated string".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('n') => text.push('\n'),
                        Some(c) => text.push(c),
                        None => return Err("unterminated string".into()),
                    },
                    Some(c) => text.push(c),
                }
            }
        }
        out.push(Tok { text, quoted });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::tokenize;

    #[test]
    fn words_quotes_and_options() {
        let t = tokenize(r#"at 1ms send PC1 PC2 "hello there" replies="a b|c" # comment"#).unwrap();
        let words: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(words, ["at", "1ms", "send", "PC1", "PC2", "hello there", "replies=a b|c"]);
        assert!(t[5].quoted);
        assert!(!t[6].quoted);
        assert!(tokenize("send \"oops").is_err());
    }
}

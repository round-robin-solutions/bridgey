//! Names and paths that come from another machine: which ones are taken, when two of them are one name, and the
//! `--exclude` patterns. Text only, nothing here looks at the disk.

use unicode_normalization::UnicodeNormalization;

pub const MAX_PATH: usize = 1024;
pub const MAX_DEPTH: usize = 64;
pub const MAX_GLOBS: usize = 64;
pub const MAX_GLOB: usize = 256;

/// One name of a path: what every file system here can hold, and nothing that could mean another place.
pub fn component(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name != "." && name != ".." && !name.contains('/') && !name.chars().any(char::is_control)
}

/// A path beneath the folder a batch lands in, `/` between its names.
pub fn valid(path: &str) -> bool {
    path.len() <= MAX_PATH && path.split('/').count() <= MAX_DEPTH && path.split('/').all(component)
}

/// The folder part (empty at the top) and the last name.
pub fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// 16 bytes for a path, so a batch remembers 200,000 of them in little room.
pub type Mark = [u8; 16];

pub fn mark(path: &str) -> Mark {
    ring::digest::digest(&ring::digest::SHA256, path.as_bytes()).as_ref()[..16].try_into().expect("16 bytes")
}

/// The same for every spelling some file system takes for one name: letter case, and composed or decomposed letters. The
/// other machine's file system may keep them apart and this one not, so they always count as one.
pub fn folded(path: &str) -> Mark {
    let text: String = path.nfd().flat_map(char::to_uppercase).flat_map(char::to_lowercase).nfc().collect();
    mark(&text)
}

/// What a source asked for by path is called where it lands. Both ends work it out from the same text, so the machine
/// that is asked cannot choose the name. The home folder itself becomes `home`.
pub fn source_name(text: &str) -> Option<String> {
    let last = text.split('/').rfind(|p| !p.is_empty() && *p != ".");
    match last {
        None | Some("~") => Some("home".into()),
        Some(name) => component(name).then(|| name.to_string()),
    }
}

enum Token {
    One(char),
    Any,
    /// `*`: any run of characters inside one name.
    Run,
    /// `**`: any run, `/` included.
    Deep,
    Set { not: bool, ranges: Vec<(char, char)> },
}

struct Glob {
    tokens: Vec<Token>,
    /// It has a `/`, so it is compared with the path and not with the name alone.
    path: bool,
    folders_only: bool,
}

/// The `--exclude` patterns: `*`, `**`, `?` and `[a-z]`. Without a `/` a pattern is compared with the name of each file
/// and folder, with one with the path inside the source (or from the source's own name on). `name/` is for folders.
#[derive(Default)]
pub struct Exclude(Vec<Glob>);

impl Exclude {
    pub fn new(globs: &[String]) -> Result<Exclude, String> {
        if globs.len() > MAX_GLOBS {
            return Err(format!("at most {MAX_GLOBS} patterns to exclude"));
        }
        globs.iter().map(|g| parse(g)).collect::<Result<_, _>>().map(Exclude)
    }

    /// `path` begins with its source's name.
    pub fn matches(&self, path: &str, folder: bool) -> bool {
        let name = split(path).1;
        let inside = path.split_once('/').map(|p| p.1);
        self.0.iter().filter(|g| folder || !g.folders_only).any(|g| if g.path { matches(&g.tokens, path) || inside.is_some_and(|i| matches(&g.tokens, i)) } else { matches(&g.tokens, name) })
    }
}

fn parse(text: &str) -> Result<Glob, String> {
    if text.len() > MAX_GLOB {
        return Err(format!("a pattern to exclude is at most {MAX_GLOB} bytes"));
    }
    let folders_only = text.ends_with('/');
    let body = text.trim_end_matches('/');
    let path = body.contains('/');
    let chars: Vec<char> = body.trim_start_matches('/').chars().collect();
    if chars.is_empty() {
        return Err(format!("{text:?} is not a pattern"));
    }
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' if chars.get(i + 1) == Some(&'*') => {
                tokens.push(Token::Deep);
                i += 1;
            }
            '*' => tokens.push(Token::Run),
            '?' => tokens.push(Token::Any),
            '\\' if i + 1 < chars.len() => {
                i += 1;
                tokens.push(Token::One(chars[i]));
            }
            '[' => {
                let not = matches!(chars.get(i + 1), Some('!' | '^'));
                let start = i + 1 + usize::from(not);
                // A `]` right after the opening is one of the characters.
                let Some(end) = (start + 1..chars.len()).find(|j| chars[*j] == ']') else { return Err(format!("{text:?} has a [ without its ]")) };
                let (mut j, mut ranges) = (start, Vec::new());
                while j < end {
                    if j + 2 < end && chars[j + 1] == '-' {
                        ranges.push((chars[j], chars[j + 2]));
                        j += 3;
                    } else {
                        ranges.push((chars[j], chars[j]));
                        j += 1;
                    }
                }
                tokens.push(Token::Set { not, ranges });
                i = end;
            }
            c => tokens.push(Token::One(c)),
        }
        i += 1;
    }
    Ok(Glob { tokens, path, folders_only })
}

/// Every position in the text a pattern can have reached, one token at a time: the work is the pattern's length times the
/// text's, whatever another machine writes in it.
fn matches(tokens: &[Token], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let mut at = vec![false; text.len() + 1];
    at[0] = true;
    for t in tokens {
        let mut next = vec![false; text.len() + 1];
        match t {
            Token::Run | Token::Deep => {
                let mut on = false;
                for i in 0..=text.len() {
                    on = at[i] || (on && (matches!(t, Token::Deep) || text[i - 1] != '/'));
                    next[i] = on;
                }
            }
            one => {
                for (i, c) in text.iter().enumerate().filter(|(i, _)| at[*i]) {
                    next[i + 1] = match one {
                        Token::One(o) => o == c,
                        Token::Set { not, ranges } => *c != '/' && ranges.iter().any(|(a, b)| a <= c && c <= b) != *not,
                        _ => *c != '/',
                    };
                }
            }
        }
        at = next;
    }
    at[text.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_relative_paths_are_taken() {
        for good in ["a", "a/b.txt", "café/x y", ".hidden/..twodots", "a\\b", &"d/".repeat(63).trim_end_matches('/')] {
            assert!(valid(good), "{good}");
        }
        let long = ["x".repeat(200).as_str(); 6].join("/");
        for bad in ["", "/a", "a/", "a//b", ".", "a/./b", "..", "a/../b", "a\0b", "a\nb", "a\u{7f}", long.as_str(), &"x".repeat(256), &["d"; 65].join("/")] {
            assert!(!valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn spellings_of_one_name_fold_together() {
        assert_eq!(folded("Photos/Café.JPG"), folded("photos/cafe\u{301}.jpg"));
        assert_eq!(folded("ΣΑΣ"), folded("σας"));
        assert_ne!(folded("a"), folded("b"));
        assert_ne!(mark("a"), mark("A"));
    }

    #[test]
    fn both_ends_name_a_source_the_same() {
        for (text, name) in [("~/photos", "photos"), ("photos/", "photos"), ("~/a/./", "a"), ("~", "home"), ("~/", "home"), ("", "home"), ("/srv/x.txt", "x.txt")] {
            assert_eq!(source_name(text).as_deref(), Some(name), "{text}");
        }
        assert_eq!(source_name("a/.."), None);
    }

    #[test]
    fn exclude_patterns() {
        let hit = |glob: &str, path: &str, folder: bool| Exclude::new(&[glob.to_string()]).unwrap().matches(path, folder);
        assert!(hit("*.log", "src/deep/a.log", false) && !hit("*.log", "src/a.log.txt", false));
        assert!(hit("node_modules", "src/node_modules", true) && hit("node_modules/", "src/node_modules", true) && !hit("node_modules/", "src/node_modules", false));
        assert!(hit("build/*.o", "src/build/a.o", false) && hit("src/build/*.o", "src/build/a.o", false) && !hit("build/*.o", "src/build/x/a.o", false));
        assert!(hit("**/a.o", "src/x/y/a.o", false) && hit("[a-c]?.[!t]xt", "src/b1.dxt", false) && !hit("[a-c]?.[!t]xt", "src/b1.txt", false));
        assert!(hit("\\*", "src/*", false) && !hit("\\*", "src/a", false));
        // A pattern made to be slow is not.
        assert!(!hit(&"*a".repeat(100), &format!("src/{}b", "a".repeat(250)), false));
        assert!(Exclude::new(&["[a".into()]).is_err() && Exclude::new(&["".into()]).is_err() && Exclude::new(&vec!["a".to_string(); 65]).is_err());
    }
}

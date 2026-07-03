//! The A2L parser (ISSUE_0008, REQ_0010): a hand-rolled,
//! zero-dependency reader for the A2L surface syntax.
//!
//! The lexer understands `/begin`/`/end`, identifiers/keywords,
//! quoted strings (backslash escapes and `""` doubling), numbers as
//! raw words, and `//` line and `/* */` block comments. The block
//! parser builds a generic tree of balanced `/begin KEYWORD … /end
//! KEYWORD` blocks; anything the extraction layer does not model —
//! vendor IF_DATA, unknown keywords, unknown blocks — stays in the
//! tree and is simply ignored, never an error. Only genuinely
//! malformed input (unterminated strings/comments, unbalanced or
//! mismatched `/begin`/`/end`) produces a [`ParseError`].

/// The input is not well-formed A2L surface syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    line: usize,
    message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }

    /// 1-based line the error was detected on.
    pub fn line(&self) -> usize {
        self.line
    }
}

impl core::fmt::Display for ParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl core::error::Error for ParseError {}

/// One lexical token (with the line it starts on).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// `/begin` (any case).
    Begin,
    /// `/end` (any case).
    End,
    /// An unquoted word: keyword, identifier, or number.
    Word(String),
    /// A quoted string, unescaped.
    Str(String),
}

/// Lexes the whole input; comments and whitespace vanish here.
fn lex(text: &str) -> Result<Vec<(Tok, usize)>, ParseError> {
    let mut toks = Vec::new();
    let mut chars = text.chars().peekable();
    let mut line = 1usize;
    while let Some(&c) = chars.peek() {
        if c == '\n' {
            line += 1;
            chars.next();
        } else if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            toks.push((Tok::Str(lex_string(&mut chars, &mut line)?), line));
        } else if c == '/' {
            let start = line;
            chars.next();
            match chars.peek() {
                Some('/') => {
                    // Line comment: skip to end of line.
                    for c in chars.by_ref() {
                        if c == '\n' {
                            line += 1;
                            break;
                        }
                    }
                }
                Some('*') => {
                    chars.next();
                    skip_block_comment(&mut chars, &mut line, start)?;
                }
                _ => toks.push((lex_word(&mut chars, '/'), start)),
            }
        } else {
            let start = line;
            chars.next();
            toks.push((lex_word(&mut chars, c), start));
        }
    }
    Ok(toks)
}

/// Reads the rest of a word whose first char was already consumed;
/// classifies `/begin` and `/end` case-insensitively.
fn lex_word(chars: &mut core::iter::Peekable<core::str::Chars<'_>>, first: char) -> Tok {
    let mut word = String::from(first);
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == '"' {
            break;
        }
        word.push(c);
        chars.next();
    }
    if word.eq_ignore_ascii_case("/begin") {
        Tok::Begin
    } else if word.eq_ignore_ascii_case("/end") {
        Tok::End
    } else {
        Tok::Word(word)
    }
}

/// Reads a quoted string body (opening quote already consumed):
/// backslash escapes (`\"`, `\\`, `\n`, `\t`, `\r`) and doubled
/// quotes (`""`) both mean a literal character.
fn lex_string(
    chars: &mut core::iter::Peekable<core::str::Chars<'_>>,
    line: &mut usize,
) -> Result<String, ParseError> {
    let start = *line;
    let mut s = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                // A doubled quote is an embedded literal quote.
                if chars.peek() == Some(&'"') {
                    chars.next();
                    s.push('"');
                } else {
                    return Ok(s);
                }
            }
            '\\' => match chars.next() {
                Some('n') => s.push('\n'),
                Some('t') => s.push('\t'),
                Some('r') => s.push('\r'),
                Some(other) => s.push(other),
                None => break,
            },
            '\n' => {
                *line += 1;
                s.push('\n');
            }
            other => s.push(other),
        }
    }
    Err(ParseError::new(start, "unterminated string"))
}

/// Skips a `/* … */` block comment (opening already consumed).
fn skip_block_comment(
    chars: &mut core::iter::Peekable<core::str::Chars<'_>>,
    line: &mut usize,
    start: usize,
) -> Result<(), ParseError> {
    let mut prev = '\0';
    for c in chars.by_ref() {
        if c == '\n' {
            *line += 1;
        }
        if prev == '*' && c == '/' {
            return Ok(());
        }
        prev = c;
    }
    Err(ParseError::new(start, "unterminated block comment"))
}

/// One item inside a block: a scalar token or a nested block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// An unquoted word (keyword, identifier, number).
    Word(String),
    /// A quoted string.
    Str(String),
    /// A nested `/begin … /end` block.
    Block(Block),
}

/// One `/begin KEYWORD … /end KEYWORD` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    /// The block keyword after `/begin`.
    pub keyword: String,
    /// Everything between keyword and `/end`, in order.
    pub items: Vec<Item>,
    /// Line of the `/begin`.
    pub line: usize,
}

impl Block {
    /// Direct child blocks with the given keyword, in order.
    pub fn blocks<'a>(&'a self, keyword: &'a str) -> impl Iterator<Item = &'a Block> {
        self.items.iter().filter_map(move |item| match item {
            Item::Block(b) if b.keyword == keyword => Some(b),
            _ => None,
        })
    }

    /// First direct child block with the given keyword.
    pub fn block(&self, keyword: &str) -> Option<&Block> {
        self.items.iter().find_map(|item| match item {
            Item::Block(b) if b.keyword == keyword => Some(b),
            _ => None,
        })
    }

    /// First block with the given keyword anywhere below this one
    /// (depth-first) — how modeled sub-blocks are found inside
    /// vendor-wrapped IF_DATA without modeling the wrapper.
    pub fn find(&self, keyword: &str) -> Option<&Block> {
        for item in &self.items {
            if let Item::Block(b) = item {
                if b.keyword == keyword {
                    return Some(b);
                }
                if let Some(found) = b.find(keyword) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// The scalar (non-block) item texts in order: the positional
    /// parameters, followed by any keyword parameters.
    pub fn scalars(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Word(w) => Some(w.as_str()),
                Item::Str(s) => Some(s.as_str()),
                Item::Block(_) => None,
            })
            .collect()
    }
}

/// Parses the whole input into the top-level item sequence, checking
/// `/begin`/`/end` balance and keyword matching.
pub(crate) fn parse_items(text: &str) -> Result<Vec<Item>, ParseError> {
    let toks = lex(text)?;
    let mut toks = toks.into_iter().peekable();
    // (open block, line of its /begin); index 0 is the virtual root.
    let mut stack: Vec<Block> = vec![Block {
        keyword: String::new(),
        items: Vec::new(),
        line: 0,
    }];
    while let Some((tok, line)) = toks.next() {
        match tok {
            Tok::Begin => match toks.next() {
                Some((Tok::Word(keyword), _)) => stack.push(Block {
                    keyword,
                    items: Vec::new(),
                    line,
                }),
                _ => return Err(ParseError::new(line, "expected a keyword after /begin")),
            },
            Tok::End => {
                let keyword = match toks.next() {
                    Some((Tok::Word(keyword), _)) => keyword,
                    _ => return Err(ParseError::new(line, "expected a keyword after /end")),
                };
                if stack.len() == 1 {
                    return Err(ParseError::new(
                        line,
                        format!("/end {keyword} without a matching /begin"),
                    ));
                }
                let block = stack.pop().expect("stack holds the root and the block");
                if block.keyword != keyword {
                    return Err(ParseError::new(
                        line,
                        format!(
                            "/end {keyword} does not match /begin {} on line {}",
                            block.keyword, block.line
                        ),
                    ));
                }
                let parent = stack.last_mut().expect("root always remains");
                parent.items.push(Item::Block(block));
            }
            Tok::Word(w) => {
                let top = stack.last_mut().expect("root always remains");
                top.items.push(Item::Word(w));
            }
            Tok::Str(s) => {
                let top = stack.last_mut().expect("root always remains");
                top.items.push(Item::Str(s));
            }
        }
    }
    if stack.len() > 1 {
        let open = stack.pop().expect("more than the root is open");
        return Err(ParseError::new(
            open.line,
            format!("/begin {} is never closed", open.keyword),
        ));
    }
    Ok(stack.pop().expect("the root remains").items)
}

// ---- extraction: block tree -> description model ----

use crate::{A2l, MemorySegment, Page};

/// MAX_CTO assumed when the file carries no PROTOCOL_LAYER.
const DEFAULT_MAX_CTO: u8 = 8;
/// MAX_DTO assumed when the file carries no PROTOCOL_LAYER.
const DEFAULT_MAX_DTO: u16 = 8;

impl A2l {
    /// Parses A2L text into the description model (REQ_0010).
    ///
    /// Extraction is scoped to what ruxcp models: PROJECT/MODULE
    /// names, MOD_PAR MEMORY_SEGMENTs (address, length, and — where
    /// a nested IF_DATA SEGMENT block exists at any wrapper depth —
    /// segment number and PAGE write permissions). A segment without
    /// IF_DATA SEGMENT info gets its declaration index as number and
    /// one writable page. Everything else in the file — vendor
    /// IF_DATA, unknown blocks and keywords — is skipped, never an
    /// error; [`ParseError`] is reserved for malformed surface
    /// syntax and unusable MEMORY_SEGMENT declarations.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let items = parse_items(text)?;
        let project = find_block(&items, "PROJECT")
            .ok_or_else(|| ParseError::new(1, "no /begin PROJECT block"))?;
        let module = project
            .block("MODULE")
            .ok_or_else(|| ParseError::new(project.line, "PROJECT has no MODULE block"))?;
        let segments = match module.block("MOD_PAR") {
            Some(mod_par) => mod_par
                .blocks("MEMORY_SEGMENT")
                .enumerate()
                .map(|(index, ms)| memory_segment(ms, index))
                .collect::<Result<_, _>>()?,
            None => Vec::new(),
        };
        Ok(Self {
            project: ident(project, "PROJECT")?,
            module: ident(module, "MODULE")?,
            segments,
            events: Vec::new(),
            measurements: Vec::new(),
            characteristics: Vec::new(),
            max_cto: DEFAULT_MAX_CTO,
            max_dto: DEFAULT_MAX_DTO,
            udp: None,
            tcp: None,
        })
    }
}

/// First top-level block with the given keyword.
fn find_block<'a>(items: &'a [Item], keyword: &str) -> Option<&'a Block> {
    items.iter().find_map(|item| match item {
        Item::Block(b) if b.keyword == keyword => Some(b),
        _ => None,
    })
}

/// The block's first positional parameter, its identifier.
fn ident(block: &Block, what: &str) -> Result<String, ParseError> {
    block
        .scalars()
        .first()
        .map(|s| (*s).to_string())
        .ok_or_else(|| ParseError::new(block.line, format!("{what} has no name")))
}

/// One MEMORY_SEGMENT: positional parameters are
/// `name "desc" prgtype memtype attr address size offset*5`; the
/// nested IF_DATA SEGMENT/PAGE blocks carry number and permissions.
fn memory_segment(ms: &Block, index: usize) -> Result<MemorySegment, ParseError> {
    let scalars = ms.scalars();
    let name = ident(ms, "MEMORY_SEGMENT")?;
    let field = |at: usize, what: &str| {
        scalars.get(at).copied().and_then(u32_of).ok_or_else(|| {
            ParseError::new(ms.line, format!("MEMORY_SEGMENT {name}: unreadable {what}"))
        })
    };
    let address = field(5, "address")?;
    let length = field(6, "size")?;
    let segment = ms.find("SEGMENT");
    let number = segment
        .and_then(|s| s.scalars().first().copied().and_then(u8_of))
        .unwrap_or(index as u8);
    let mut pages: Vec<Page> = segment
        .map(|s| {
            s.blocks("PAGE")
                .map(|p| Page {
                    writable: p.scalars().get(3).copied() != Some("XCP_WRITE_ACCESS_NOT_ALLOWED"),
                })
                .collect()
        })
        .unwrap_or_default();
    if pages.is_empty() {
        pages.push(Page { writable: true });
    }
    Ok(MemorySegment {
        name,
        number,
        address,
        length,
        pages,
    })
}

/// Hex (`0x…`) or decimal unsigned number.
fn u64_of(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

fn u32_of(s: &str) -> Option<u32> {
    u64_of(s)?.try_into().ok()
}

fn u8_of(s: &str) -> Option<u8> {
    u64_of(s)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(items: &[Item]) -> Vec<&str> {
        items
            .iter()
            .map(|i| match i {
                Item::Word(w) => w.as_str(),
                Item::Str(s) => s.as_str(),
                Item::Block(_) => panic!("expected a scalar"),
            })
            .collect()
    }

    #[test]
    fn lexes_words_strings_numbers_and_comments() {
        let items = parse_items(
            "ASAP2_VERSION 1 71 // trailing comment\n\
             /* block\n comment */ NAME \"quoted \\\"str\\\"\" 0x1F -1 2.5e-3",
        )
        .unwrap();
        assert_eq!(
            words(&items),
            vec![
                "ASAP2_VERSION",
                "1",
                "71",
                "NAME",
                "quoted \"str\"",
                "0x1F",
                "-1",
                "2.5e-3"
            ]
        );
    }

    #[test]
    fn doubled_quotes_embed_a_literal_quote() {
        let items = parse_items("\"a \"\" b\"").unwrap();
        assert_eq!(items, vec![Item::Str("a \" b".into())]);
    }

    #[test]
    fn builds_a_nested_block_tree() {
        let items = parse_items(
            "/begin PROJECT p \"\"\n\
               /begin MODULE m \"\"\n\
                 KEY 1\n\
               /end MODULE\n\
             /end PROJECT",
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        let Item::Block(project) = &items[0] else {
            panic!("expected a block");
        };
        assert_eq!(project.keyword, "PROJECT");
        assert_eq!(project.scalars(), vec!["p", ""]);
        let module = project.block("MODULE").unwrap();
        assert_eq!(module.scalars(), vec!["m", "", "KEY", "1"]);
    }

    #[test]
    fn single_line_blocks_and_tabs_parse() {
        let items =
            parse_items("/begin A x\t/begin B\ty /end B\t/end A").expect("compact layout parses");
        let Item::Block(a) = &items[0] else {
            panic!("expected a block");
        };
        assert_eq!(a.block("B").unwrap().scalars(), vec!["y"]);
    }

    #[test]
    fn find_descends_through_wrapper_blocks() {
        let items = parse_items(
            "/begin IF_DATA XCPplus /begin XCP /begin SEGMENT 0x01 /end SEGMENT /end XCP /end IF_DATA",
        )
        .unwrap();
        let Item::Block(ifdata) = &items[0] else {
            panic!("expected a block");
        };
        assert_eq!(ifdata.find("SEGMENT").unwrap().scalars(), vec!["0x01"]);
    }

    #[test]
    fn mismatched_end_is_an_error_with_the_line() {
        let err = parse_items("/begin A\n/end B").unwrap_err();
        assert_eq!(err.line(), 2);
        assert!(err.to_string().contains("/end B"), "{err}");
    }

    #[test]
    fn unclosed_begin_is_an_error_at_its_line() {
        let err = parse_items("X\n/begin A\nY").unwrap_err();
        assert_eq!(err.line(), 2);
    }

    #[test]
    fn stray_end_is_an_error() {
        assert!(parse_items("/end A").is_err());
    }

    #[test]
    fn unterminated_string_is_an_error() {
        assert!(parse_items("\"never closed").is_err());
    }

    #[test]
    fn unterminated_block_comment_is_an_error() {
        assert!(parse_items("A /* never closed").is_err());
    }
}

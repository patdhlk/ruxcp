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

    /// The scalar item right after the scalar keyword `key`
    /// (`ECU_ADDRESS 0x1234` style keyword parameters).
    pub fn word_after(&self, key: &str) -> Option<&str> {
        let scalars = self.scalars();
        scalars
            .iter()
            .position(|&s| s == key)
            .and_then(|i| scalars.get(i + 1))
            .copied()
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

use crate::{
    A2l, Characteristic, Conversion, DataType, Event, Measurement, MemorySegment, Page, TransportIp,
};

/// MAX_CTO assumed when the file carries no PROTOCOL_LAYER.
const DEFAULT_MAX_CTO: u8 = 8;
/// MAX_DTO assumed when the file carries no PROTOCOL_LAYER.
const DEFAULT_MAX_DTO: u16 = 8;

impl A2l {
    /// Parses A2L text into the description model (REQ_0010).
    ///
    /// Extraction is scoped to what ruxcp models:
    ///
    /// - PROJECT/MODULE names;
    /// - MOD_PAR MEMORY_SEGMENTs: address, length, and — where a
    ///   nested IF_DATA SEGMENT block exists at any wrapper depth —
    ///   segment number and PAGE write permissions; a segment
    ///   without that info gets its declaration index as number and
    ///   one writable page;
    /// - MEASUREMENTs with a modeled scalar datatype and an
    ///   ECU_ADDRESS, plus their IF_DATA DAQ_EVENT event lists;
    /// - scalar VALUE CHARACTERISTICs whose RECORD_LAYOUT resolves
    ///   to a modeled FNC_VALUES datatype;
    /// - units and conversions through COMPU_METHODs (IDENTICAL,
    ///   RAT_FUNC with linear COEFFS, LINEAR with COEFFS_LINEAR;
    ///   anything else degrades to [`Conversion::Identity`]);
    /// - the module IF_DATA XCP: PROTOCOL_LAYER MAX_CTO/MAX_DTO,
    ///   DAQ EVENT channels, XCP_ON_UDP_IP / XCP_ON_TCP_IP.
    ///
    /// Entries that cannot be modeled are skipped, as is everything
    /// else in the file — vendor IF_DATA, unknown blocks and
    /// keywords. [`ParseError`] is reserved for malformed surface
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

        // Reference tables entries resolve against.
        let layouts: Vec<(String, DataType)> = module
            .blocks("RECORD_LAYOUT")
            .filter_map(record_layout)
            .collect();
        let methods: Vec<(String, (Option<String>, Conversion))> = module
            .blocks("COMPU_METHOD")
            .filter_map(compu_method)
            .collect();
        let lookup = |name: &str| -> (Option<String>, Conversion) {
            methods
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, uc)| uc.clone())
                .unwrap_or((None, Conversion::Identity))
        };

        // Module-level IF_DATA XCP, searched through vendor wrappers.
        let xcp = |keyword: &str| module.blocks("IF_DATA").find_map(|b| b.find(keyword));
        let protocol = xcp("PROTOCOL_LAYER").map(Block::scalars);
        let field = |at: usize| protocol.as_ref().and_then(|s| s.get(at).copied());
        let events = xcp("DAQ")
            .map(|daq| daq.blocks("EVENT").filter_map(event).collect())
            .unwrap_or_default();
        let transport = |keyword: &str| {
            let block = xcp(keyword)?;
            Some(TransportIp {
                port: block.scalars().get(1).copied().and_then(u16_of)?,
                address: block.word_after("ADDRESS")?.to_string(),
            })
        };

        Ok(Self {
            project: ident(project, "PROJECT")?,
            module: ident(module, "MODULE")?,
            segments,
            events,
            measurements: module
                .blocks("MEASUREMENT")
                .filter_map(|m| measurement(m, &lookup))
                .collect(),
            characteristics: module
                .blocks("CHARACTERISTIC")
                .filter_map(|c| characteristic(c, &layouts, &lookup))
                .collect(),
            max_cto: field(8).and_then(u8_of).unwrap_or(DEFAULT_MAX_CTO),
            max_dto: field(9).and_then(u16_of).unwrap_or(DEFAULT_MAX_DTO),
            udp: transport("XCP_ON_UDP_IP"),
            tcp: transport("XCP_ON_TCP_IP"),
        })
    }
}

/// One RECORD_LAYOUT, if it is a scalar FNC_VALUES layout of a
/// modeled datatype: `name … FNC_VALUES pos datatype …`.
fn record_layout(rl: &Block) -> Option<(String, DataType)> {
    let scalars = rl.scalars();
    let fnc = scalars.iter().position(|&s| s == "FNC_VALUES")?;
    let datatype = DataType::from_keyword(scalars.get(fnc + 2)?)?;
    Some(((*scalars.first()?).to_string(), datatype))
}

/// One COMPU_METHOD: `name "desc" type "format" "unit" …`. IDENTICAL
/// is identity; RAT_FUNC with linear COEFFS `0 b c 0 0 f` maps to
/// `phys = (f/b)·raw − c/b`; LINEAR's COEFFS_LINEAR `a b` maps to
/// `phys = a·raw + b`; anything else degrades to identity (with the
/// declared unit kept).
fn compu_method(cm: &Block) -> Option<(String, (Option<String>, Conversion))> {
    let scalars = cm.scalars();
    let name = (*scalars.first()?).to_string();
    let unit = scalars
        .get(4)
        .copied()
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    let numbers_after = |key: &str, n: usize| -> Option<Vec<f64>> {
        let at = scalars.iter().position(|&s| s == key)?;
        let numbers: Vec<f64> = scalars[at + 1..]
            .iter()
            .take(n)
            .filter_map(|s| f64_of(s))
            .collect();
        (numbers.len() == n).then_some(numbers)
    };
    let conversion = match *scalars.get(2)? {
        "RAT_FUNC" => match numbers_after("COEFFS", 6).as_deref() {
            Some(&[0.0, b, c, 0.0, 0.0, f]) if b != 0.0 => Conversion::Linear {
                factor: f / b,
                offset: -c / b,
            },
            _ => Conversion::Identity,
        },
        "LINEAR" => match numbers_after("COEFFS_LINEAR", 2).as_deref() {
            Some(&[a, b]) => Conversion::Linear {
                factor: a,
                offset: b,
            },
            _ => Conversion::Identity,
        },
        _ => Conversion::Identity,
    };
    Some((name, (unit, conversion)))
}

/// One MEASUREMENT, if its datatype is modeled and it carries an
/// ECU_ADDRESS: `name "desc" datatype conversion resolution accuracy
/// lower upper` plus keyword parameters and IF_DATA.
fn measurement(
    m: &Block,
    lookup: &impl Fn(&str) -> (Option<String>, Conversion),
) -> Option<Measurement> {
    let scalars = m.scalars();
    let datatype = DataType::from_keyword(scalars.get(2)?)?;
    let address = m.word_after("ECU_ADDRESS").and_then(u32_of)?;
    let (unit, conversion) = lookup(scalars.get(3)?);
    let events = m
        .find("DAQ_EVENT")
        .map(|de| {
            let scalars = de.scalars();
            scalars
                .iter()
                .zip(scalars.iter().skip(1))
                .filter(|(key, _)| **key == "EVENT")
                .filter_map(|(_, id)| u16_of(id))
                .collect()
        })
        .unwrap_or_default();
    Some(Measurement {
        name: (*scalars.first()?).to_string(),
        datatype,
        address,
        unit,
        lower_limit: scalars.get(6).and_then(|s| f64_of(s)).unwrap_or(0.0),
        upper_limit: scalars.get(7).and_then(|s| f64_of(s)).unwrap_or(0.0),
        conversion,
        events,
    })
}

/// One CHARACTERISTIC, if it is a scalar VALUE whose RECORD_LAYOUT
/// resolves to a modeled datatype: `name "desc" VALUE address
/// record_layout maxdiff conversion lower upper`.
fn characteristic(
    c: &Block,
    layouts: &[(String, DataType)],
    lookup: &impl Fn(&str) -> (Option<String>, Conversion),
) -> Option<Characteristic> {
    let scalars = c.scalars();
    if *scalars.get(2)? != "VALUE" {
        return None;
    }
    let address = scalars.get(3).copied().and_then(u32_of)?;
    let layout = *scalars.get(4)?;
    let datatype = layouts
        .iter()
        .find(|(name, _)| name == layout)
        .map(|(_, dt)| *dt)?;
    let (unit, conversion) = lookup(scalars.get(6)?);
    Some(Characteristic {
        name: (*scalars.first()?).to_string(),
        datatype,
        address,
        unit,
        lower_limit: scalars.get(7).and_then(|s| f64_of(s)).unwrap_or(0.0),
        upper_limit: scalars.get(8).and_then(|s| f64_of(s)).unwrap_or(0.0),
        conversion,
    })
}

/// One DAQ EVENT block: `"name" "short" number …`.
fn event(e: &Block) -> Option<Event> {
    let scalars = e.scalars();
    Some(Event {
        id: scalars.get(2).copied().and_then(u16_of)?,
        name: (*scalars.first()?).to_string(),
    })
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
    let pages = segment.map(pages).unwrap_or_default();
    let pages = if pages.is_empty() {
        vec![Page { writable: true }]
    } else {
        pages
    };
    Ok(MemorySegment {
        name,
        number,
        address,
        length,
        pages,
    })
}

/// The PAGE permissions of a SEGMENT block. Page numbers are vector
/// indices in the model, but files may list pages in any order
/// (FLASH reference page first is common): when the declared PAGE
/// numbers form exactly 0..n, pages are placed by number; otherwise
/// declaration order is kept.
fn pages(segment: &Block) -> Vec<Page> {
    let declared: Vec<(Option<u8>, Page)> = segment
        .blocks("PAGE")
        .map(|p| {
            let scalars = p.scalars();
            (
                scalars.first().copied().and_then(u8_of),
                Page {
                    writable: scalars.get(3).copied() != Some("XCP_WRITE_ACCESS_NOT_ALLOWED"),
                },
            )
        })
        .collect();
    let mut by_number = vec![None; declared.len()];
    for (number, page) in &declared {
        match number.map(usize::from) {
            Some(n) if n < by_number.len() && by_number[n].is_none() => by_number[n] = Some(*page),
            _ => return declared.into_iter().map(|(_, page)| page).collect(),
        }
    }
    by_number.into_iter().flatten().collect()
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

fn u16_of(s: &str) -> Option<u16> {
    u64_of(s)?.try_into().ok()
}

/// Decimal/scientific float, or a hex word.
fn f64_of(s: &str) -> Option<f64> {
    s.parse().ok().or_else(|| u64_of(s).map(|v| v as f64))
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

//! Domain spellings are matched on the source before Thai segmentation.
//! Keep byte spans, so a suggested edit is also a literal Word search target.
use crate::official_dates;
use crate::spellcheck::SpellErrorKind;
use aho_corasick::AhoCorasick;
use regex::Regex;
use std::cmp::Reverse;
use std::ops::Range;
use std::sync::LazyLock;
use strsim::osa_distance;

const NAMES: &str = include_str!("../resources/royal_names.tsv");
const COURT: &str = include_str!("../resources/court_clergy.tsv");
const ADMIN: &str = include_str!("../resources/administration.tsv");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Domain {
    Name,
    Court,
    Office,
    Month,
}

#[derive(Debug)]
pub(crate) struct Hit {
    pub span: Range<usize>,
    domain: Domain,
    // None accepts the literal. Some("") asks the user to check, with no automatic fix.
    pub correction: Option<String>,
}

impl Hit {
    pub fn kind(&self) -> SpellErrorKind {
        match self.domain {
            Domain::Name => SpellErrorKind::RoyalName,
            Domain::Month => SpellErrorKind::Month,
            Domain::Court | Domain::Office => SpellErrorKind::OfficialTerm,
        }
    }

    // An agency can be spelled correctly but conflict with a master profile.
    // Allow that comparison without permitting AI rewrites of a name or month.
    pub fn blocks_ai_edit(&self, spelling: bool) -> bool {
        spelling || self.domain != Domain::Office
    }

    pub fn reason(&self) -> &'static str {
        match self.domain {
            Domain::Name => "เทียบรูปสะกดทั้งช่วงพระนาม โปรดตรวจพระอิสริยยศตามวันที่ของเอกสาร",
            Domain::Court => "เทียบรูปสะกดกับคลังราชาศัพท์และศัพท์ทางพระพุทธศาสนา",
            Domain::Office => "เทียบรูปสะกดกับคลังศัพท์งานราชการและงานสารบรรณ",
            Domain::Month if self.correction.as_deref() == Some("") => {
                "คำย่อนี้ระบุเดือนไม่ชัดเจน โปรดตรวจวันเดือนปีจากต้นฉบับก่อนแก้"
            }
            Domain::Month => "ตรวจรูปสะกดและตำแหน่งจุดตามชื่อเดือนทั้ง 12 เดือน",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Term {
    pattern: &'static str,
    canonical: &'static str,
    domain: Domain,
}

struct Lexicon {
    terms: Vec<Term>,
    matcher: AhoCorasick,
}

impl Lexicon {
    fn new(sources: &[(&'static str, Domain)]) -> Self {
        let mut terms = vec![];
        for &(source, domain) in sources {
            for line in source
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
            {
                let mut forms = line.split('\t').map(str::trim).filter(|s| !s.is_empty());
                let Some(canonical) = forms.next() else {
                    continue;
                };
                for pattern in std::iter::once(canonical).chain(forms) {
                    terms.push(Term {
                        pattern,
                        canonical,
                        domain,
                    });
                }
            }
        }
        let matcher =
            AhoCorasick::new(terms.iter().map(|t| t.pattern)).expect("official spellings");
        Self { terms, matcher }
    }

    fn collect(&self, text: &str, map: Option<&[usize]>, hits: &mut Vec<Hit>) {
        for m in self.matcher.find_overlapping_iter(text) {
            let term = self.terms[m.pattern().as_usize()];
            // e.g. อนุญาต must not protect the prefix of อนุญาติ.
            if text[m.end()..].starts_with(crate::spellcheck::is_thai_combining_mark) {
                continue;
            }
            let span = match map {
                Some(positions) => positions[m.start()]..positions[m.end() - 1] + 1,
                None => m.range(),
            };
            hits.push(Hit {
                span,
                correction: (term.pattern != term.canonical).then(|| term.canonical.to_owned()),
                domain: term.domain,
            });
        }
    }
}

static ROYAL: LazyLock<Lexicon> = LazyLock::new(|| Lexicon::new(&[(NAMES, Domain::Name)]));
static TERMS: LazyLock<Lexicon> =
    LazyLock::new(|| Lexicon::new(&[(COURT, Domain::Court), (ADMIN, Domain::Office)]));

pub(crate) fn words() -> impl Iterator<Item = &'static str> {
    TERMS
        .terms
        .iter()
        .chain(&ROYAL.terms)
        .filter(|t| t.pattern == t.canonical)
        .map(|t| t.canonical)
}

// Only distinctive, long, complete name components may trigger an approximate
// suggestion. Never infer a royal rank, ordinary person's name or office title.
const DISTINCTIVE: &[&str] = &[
    "นเรนทิราเทพยวดี",
    "เจ้าฟ้าพัชรกิติยาภา",
    "พัชรกิติยาภา",
    "มหาวัชรราชธิดา",
    "กรมหลวงราชสาริณีสิริพัชร",
    "กรมพระราชสาริณีสิริพัชร",
    "เจ้าฟ้าทีปังกรรัศมีโชติ",
    "มหาวชิโรตตมางกูร",
    "สิริวิบูลยราชกุมาร",
    "เจ้าฟ้าสิริวัณณวรี",
    "นารีรัตนราชกัญญา",
    "พัชรสุธาพิมลลักษณ",
    "พระวชิรเกล้าเจ้าอยู่หัว",
    "มหาภูมิพลอดุลยเดชมหาราช",
    "พระบรมราชชนนีพันปีหลวง",
    "กรมสมเด็จพระเทพรัตนราชสุดา",
    "เจ้าฟ้ามหาจักรีสิรินธร",
    "เจ้าฟ้าจุฬาภรณวลัยลักษณ์",
    "กรมพระศรีสวางควัฒน",
    "วรขัตติยราชนารี",
    "พระองค์เจ้าสิริภาจุฑาภรณ์",
    "พระองค์เจ้าอทิตยาทรกิติคุณ",
    "สมเด็จพระอริยวงศาคตญาณ",
    "สกลมหาสังฆปริณายก",
];

fn near_names(text: &str, hits: &mut Vec<Hit>) {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ก-ฺเ-๎]{10,}").unwrap());
    for token in TOKEN.find_iter(text) {
        let raw = token.as_str();
        if raw.len() > 100 {
            continue;
        }
        let mut candidates = DISTINCTIVE.iter().copied().filter(|name| {
            raw.len().abs_diff(name.len()) <= 3
                && (raw.starts_with(&name[..12]) || raw.ends_with(&name[name.len() - 12..]))
                && !raw.contains(name)
                && !name.ends_with(raw)
                && osa_distance(raw, name) == 1
        });
        if let Some(name) = candidates.next() {
            if candidates.next().is_none()
                && !hits
                    .iter()
                    .any(|h| h.domain == Domain::Name && h.span == token.range())
            {
                hits.push(Hit {
                    span: token.range(),
                    correction: Some(name.to_owned()),
                    domain: Domain::Name,
                });
            }
        }
    }
}

// Ignore invisible layout marks and spaces inside a royal name copied from a PDF.
// Byte positions allow replacing the exact original text even after normalization.
fn collect_names(text: &str, hits: &mut Vec<Hit>) {
    let space = |c: char| {
        c.is_whitespace() || matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{00ad}')
    };
    if text.contains(space) {
        let mut compact = String::with_capacity(text.len());
        let mut origin = Vec::with_capacity(text.len());
        for (i, c) in text.char_indices().filter(|&(_, c)| !space(c)) {
            compact.push(c);
            origin.extend(i..i + c.len_utf8());
        }
        ROYAL.collect(&compact, Some(&origin), hits);
    } else {
        ROYAL.collect(text, None, hits);
    }
    near_names(text, hits);
}

pub(crate) fn scan(text: &str) -> Vec<Hit> {
    if !text.contains(|c| ('ก'..='ฮ').contains(&c)) {
        return vec![];
    }
    let mut hits = vec![];
    collect_names(text, &mut hits);
    TERMS.collect(text, None, &mut hits);
    let (months, ambiguous) = official_dates::classify(text);
    if !months.is_empty() {
        for (span, fix) in months {
            hits.push(Hit {
                correction: (!fix.is_empty() || ambiguous.contains(&span)).then_some(fix),
                span,
                domain: Domain::Month,
            });
        }
    }

    // A whole form wins over a nested fragment, including a known misspelling
    // inside a longer correct entry. Never propose overlapping edits.
    hits.sort_by_key(|h| {
        (
            h.span.start,
            Reverse(h.span.end),
            h.domain != Domain::Name,
            h.correction.is_some(),
        )
    });
    let mut end = 0;
    hits.retain(|h| {
        if h.span.start < end {
            return false;
        }
        end = h.span.end;
        true
    });
    hits
}

// These are *probable* personal names. Suppress guesses on a syllable here,
// while keeping explicit rules (e.g. a verified misspelling of a name) active.
pub(crate) fn personal_spans(text: &str) -> Vec<(usize, usize)> {
    static TITLED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:พระครู(?:ปลัด|สมุห์|ใบฎีกา)?|พระมหา|พระปลัด|พระสมุห์|พระใบฎีกา|พระอธิการ|",
            r"พระอาจารย์|พระภิกษุ|สามเณร|เจ้าฟ้า|พระองค์เจ้า|หม่อมเจ้า)[ \t]*[ก-ฺเ-๎]{2,32}",
        ))
        .unwrap()
    });
    static MONK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"พระ[ก-ฺเ-๎]{2,30}[ \t]+[(]?[ก-ฺเ-๎]{1,16}ฺ[ก-ฺเ-๎]{1,16}").unwrap());
    static EPITHET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[ \t]+[(]?[ก-ฺเ-๎]{2,22}(?:โญ|โส|โน|โร|โต|โม|โท|โป|โว|โย|โก|โล|โช|โธ|โณ|โฆ|โภ|โห|โข|โค|ธี|สี|วํโส)").unwrap()
    });
    let mut spans = vec![];
    for hit in TITLED.find_iter(text) {
        let after = &text[hit.end()..];
        if after.starts_with(|ch| ('ก'..='๎').contains(&ch)) {
            continue;
        }
        spans.push((hit.start(), hit.end()));
        if hit.as_str().starts_with("พระ") || hit.as_str().starts_with("สามเณร") {
            if let Some(epithet) = EPITHET.find(after) {
                if !after[epithet.end()..].starts_with(|ch| ('ก'..='๎').contains(&ch)) {
                    spans.push((hit.end(), hit.end() + epithet.end()));
                }
            }
        }
    }
    spans.extend(MONK.find_iter(text).map(|m| (m.start(), m.end())));
    spans
}

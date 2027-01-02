//! End-to-end regressions for names, correspondence and date abbreviations.
use doc_checker_th::{
    consistency::{analyze_consistency, AuditMode, IssueCategory, MasterProfile, Severity},
    spellcheck::{SpellErrorKind, ThaiSpellChecker},
    universal_parser::parse_free_text,
    EMBEDDED_THAI_DICT,
};
use std::sync::LazyLock;
static CHECK: LazyLock<ThaiSpellChecker> =
    LazyLock::new(|| ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, vec![]));

const NAME: &str = "สมเด็จพระเจ้าลูกเธอ เจ้าฟ้าพัชรกิติยาภา นเรนทิราเทพยวดี กรมหลวงราชสาริณีสิริพัชร มหาวัชรราชธิดา";
fn check(s: &str) -> Vec<doc_checker_th::spellcheck::SpellingIssue> {
    CHECK
        .check_document(&parse_free_text(s).blocks, None)
        .issues
}

#[test]
fn screenshot_correct_and_incorrect_names_appear_in_the_same_document() {
    let bad = NAME.replace("นเรน", "นเรศน");
    let text = format!("{NAME}\n{bad}\n{NAME}\n{bad}");
    let issues = check(&text);
    assert_eq!(issues.len(), 2, "{issues:#?}");
    for (i, hit) in issues.iter().enumerate() {
        assert_eq!(hit.word, "นเรศนทิราเทพยวดี");
        assert_eq!(hit.suggestions, ["นเรนทิราเทพยวดี"]);
        assert_eq!(hit.kind, SpellErrorKind::RoyalName);
        assert_eq!(hit.occurrence_index, i + 1);
        assert_eq!(hit.block_index, i * 2 + 1);
    }
    assert!(check(&NAME.replace("กรมหลวง", "กรมพระ")).is_empty());
    assert!(check(&NAME.replace("นเรนทิรา", "นเรนทิ\u{200b}รา")).is_empty());
    assert!(check(&NAME.replace("พัชรกิติ", "พัชร กิติ")).is_empty());
    let edited = check("นเรนทิราเทพยวตี");
    assert_eq!(edited[0].suggestions, ["นเรนทิราเทพยวดี"]);
}

#[test]
fn names_do_not_consume_nearby_errors_or_protected_text() {
    let text = format!("ขออนุญาติ{NAME} โอกาศ https://example.org/นเรศนทิราเทพยวดี");
    let issues = check(&text);
    assert_eq!(
        issues.iter().map(|i| i.word.as_str()).collect::<Vec<_>>(),
        ["อนุญาติ", "โอกาศ"]
    );
    let checker =
        ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, vec!["นเรศนทิราเทพยวดี".into()]);
    assert!(checker
        .check_document(&parse_free_text("นเรศนทิราเทพยวดี").blocks, None)
        .issues
        .is_empty());
}

#[test]
fn ecclesiastical_names_and_pali_are_not_fragmented() {
    for s in [
        "นมัสการ พระครูปลัดปัญญา สุปญฺโญ เจ้าอาวาสวัดพระศรีรัตนมหาธาตุ",
        "ขอนิมนต์พระมหากิตติศักดิ์ ธมฺมรโต เป็นประธานฝ่ายสงฆ์",
        "พระมหากิติ กิตฺติปญฺโญ",
        "พระครูสุนทรธรรมาภิรักษ์ เจ้าคณะตำบล",
        "สมเด็จพระอริยวงศาคตญาณ สมเด็จพระสังฆราช สกลมหาสังฆปริณายก",
    ] {
        let issues = check(s);
        assert!(issues.is_empty(), "{s} {issues:?}");
    }
    let issues = check("นมัสกาล พระมหากิติ กิตฺติปญฺโญ ขออนุญาติ");
    assert_eq!(
        issues
            .iter()
            .map(|i| i.suggestions[0].as_str())
            .collect::<Vec<_>>(),
        ["นมัสการ", "อนุญาต"]
    );
}

#[test]
fn each_dictionary_entry_and_all_its_variants_round_trip_in_the_full_checker() {
    let mut failures = vec![];
    for line in [
        include_str!("../resources/royal_names.tsv"),
        include_str!("../resources/court_clergy.tsv"),
        include_str!("../resources/administration.tsv"),
    ]
    .into_iter()
    .flat_map(str::lines)
    .map(str::trim)
    .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let mut forms = line.split('\t');
        let word = forms.next().unwrap();
        let clean = check(word);
        if !clean.is_empty() {
            failures.push(format!(
                "false warning on {word}: {:?}",
                clean[0].suggestions
            ));
        }
        for typo in forms {
            let fixes = check(typo);
            if fixes.len() != 1 || fixes[0].word != typo || fixes[0].suggestions != [word] {
                failures.push(format!(
                    "{typo} → {word} got {:?}",
                    fixes
                        .iter()
                        .map(|i| (&i.word, &i.suggestions))
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn thai_month_abbreviations_in_context() {
    for abbr in [
        "ม.ค.",
        "ก.พ.",
        "มี.ค.",
        "เม.ย.",
        "พ.ค.",
        "มิ.ย.",
        "ก.ค.",
        "ส.ค.",
        "ก.ย.",
        "ต.ค.",
        "พ.ย.",
        "ธ.ค.",
    ] {
        let good = format!("วันที่ ๑๗ {abbr} ๒๕๗๐");
        assert!(check(&good).is_empty(), "{good}");
        let broken = abbr.replacen('.', "", 1);
        let bad = good.replace(abbr, &broken);
        let issues = check(&bad);
        assert_eq!(issues.len(), 1, "{bad} {issues:#?}");
        assert_eq!(issues[0].suggestions, [abbr]);
        assert_eq!(issues[0].word, broken);
        assert_eq!(issues[0].kind, SpellErrorKind::Month);
    }
    assert!(check("หนังสือสำนักงาน ก.พ. ที่ นร ๑๐๐๐/ว ๑ และสำนักงาน ก.พ.ร.").is_empty());
    let issues = check("วันที่ 15 ม.ย. 2570");
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].word, "ม.ย.");
    assert!(issues[0].suggestions.is_empty());
}

#[test]
fn standalone_calendar_dates_and_pure_thai_digits() {
    for (date, invalid) in [
        ("๒๙ ก.พ. ๒๕๖๗", false),
        ("๒๙ ก.พ. ๒๕๖๘", true),
        ("๓๑ เม.ย. ๒๕๖๙", true),
        ("๓๐ เม.ย. ๒๕๖๙", false),
        ("๑๒๓๔ ก.ค. ๒๕๗๐", false),
    ] {
        let report = analyze_consistency(&parse_free_text(date).blocks, None);
        assert!(
            !report
                .issues
                .iter()
                .any(|i| i.category == IssueCategory::NumeralStyle),
            "{date}"
        );
        assert_eq!(
            report
                .issues
                .iter()
                .any(|i| i.category == IssueCategory::Date),
            invalid,
            "{date}"
        );
    }
}

#[test]
fn style_is_only_an_advisory_on_official_date_fields() {
    let text="บันทึกข้อความ\nส่วนราชการ โรงเรียน\nที่ ศธ ๑๒๓/๔ วันที่ ๑๗ มิ.ย. ๒๕๖๙\nเรื่อง การประชุม\nเรียน ผู้อำนวยการ\nนัดวันที่ ๑๘ มิ.ย. ๒๕๖๙";
    let doc = parse_free_text(text);
    for mode in [
        AuditMode::General,
        AuditMode::AgencyMaster,
        AuditMode::ExternalMajority,
    ] {
        let mut profile = MasterProfile::default();
        profile.set_audit_mode(mode);
        let report = analyze_consistency(&doc.blocks, Some(&profile));
        let hints: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.title.contains("วันที่ออกหนังสือควร"))
            .collect();
        if mode == AuditMode::General {
            assert!(hints.is_empty());
            continue;
        }
        assert_eq!(hints.len(), 1, "{report:?}");
        assert_eq!(hints[0].severity, Severity::Info);
        assert_eq!(hints[0].expected.as_deref(), Some("มิถุนายน"));
        assert_eq!(hints[0].replace_target.as_deref(), Some("มิ.ย."));
        assert_eq!(hints[0].occurrences[0].block_index, 2);
    }
    assert!(check(text).iter().all(|i| i.kind != SpellErrorKind::Month));
}

#[test]
fn address_and_closing_follow_identified_rank_and_avoid_guessing() {
    for (who, opening, closing) in [
        ("เจ้าอาวาสวัดทดสอบ", "นมัสการ", None),
        ("สมเด็จพระสังฆราช", "กราบทูล", Some("ควรมิควรแล้วแต่จะโปรดเกล้า")),
        (
            "สมเด็จพระสังฆราชเจ้า",
            "ขอประทานกราบทูล",
            Some("ควรมิควรแล้วแต่จะโปรดเกล้าโปรดกระหม่อม"),
        ),
        ("พระราชาคณะ", "นมัสการ", Some("ขอนมัสการด้วยความเคารพอย่างสูง")),
        ("นายกรัฐมนตรี", "กราบเรียน", Some("ขอแสดงความนับถืออย่างยิ่ง")),
    ] {
        let doc = parse_free_text(&format!("เรียน {who}\nขอแสดงความนับถือ"));
        let report = analyze_consistency(&doc.blocks, None);
        let expected: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.title.contains("ตรงกับผู้รับ"))
            .map(|i| i.expected.as_deref().unwrap())
            .collect();
        assert_eq!(
            expected,
            std::iter::once(opening).chain(closing).collect::<Vec<_>>(),
            "{who}"
        );
    }
    for line in [
        "เรียน ผู้อำนวยการโรงเรียนพระมหาธาตุ",
        "นมัสการ เจ้าอาวาสวัดทดสอบ",
        "เรียนรู้การนมัสการพระสงฆ์",
        "เรียน พระมหากษัตริย์",
        "ขอเรียนเชิญเจ้าอาวาส",
        "เรียน นายกองค์การบริหารส่วนตำบล",
    ] {
        let report = analyze_consistency(&parse_free_text(line).blocks, None);
        assert!(
            !report.issues.iter().any(|i| i.title.contains("ตรงกับผู้รับ")),
            "{line}"
        );
    }
}

#[test]
fn official_phrases_remain_intact_in_context() {
    for text in include_str!("official_examples.txt").lines() {
        let issues = check(text);
        assert!(issues.is_empty(), "{text}: {issues:?}");
    }
}

#[test]
fn title_history_produces_only_dated_advice_without_an_edit() {
    for (date, expected) in [
        ("๖ ธันวาคม ๒๕๖๙", false),
        ("๗ ธันวาคม ๒๕๖๙", true),
        ("1 ม.ค. 2570", true),
        ("ไม่ระบุ", false),
    ] {
        let input = format!("บันทึกข้อความ\nวันที่ {date}\nเรื่อง พิธี\n{NAME}");
        let report = analyze_consistency(&parse_free_text(&input).blocks, None);
        let note = report.issues.iter().find(|i| i.title.contains("พระอิสริยยศ"));
        assert_eq!(note.is_some(), expected, "{input}");
        if let Some(i) = note {
            assert!(
                i.replace_target.is_none() && i.expected.is_none() && i.severity == Severity::Info
            );
        }
    }
}

#[test]
fn weekday_mismatch_has_no_blind_replacement() {
    for (date, wrong) in [
        ("วันจันทร์ที่ ๗ ธันวาคม ๒๕๖๙", false),
        ("วันอังคารที่ ๗ ธ.ค. ๒๕๖๙", true),
        ("วันศุกร์ ที่ 1 ม.ค. 2570", false),
        ("วันพฤหัสบดีที่ ๒๙ ก.พ. ๒๕๖๗", false),
        ("วันจันทร์ที่ 31 เม.ย. 2570", false),
    ] {
        let report = analyze_consistency(&parse_free_text(date).blocks, None);
        let note = report.issues.iter().find(|i| i.title.contains("ชื่อวันไม่ตรง"));
        assert_eq!(note.is_some(), wrong, "{date}");
        if let Some(i) = note {
            assert!(i.replace_target.is_none());
            assert_eq!(i.occurrences[0].original_text, date);
        }
    }
}

#[test]
fn old_syllable_exceptions_do_not_mask_real_errors_in_longer_royal_names() {
    let checker = ThaiSpellChecker::from_static_word_list(
        EMBEDDED_THAI_DICT,
        vec!["นเร".into(), "กิติ".into(), "นทิรา".into(), "ริณี".into()],
    );
    let mixed = format!(
        "{NAME}\n{}\nhttps://example.org/นเรศนทิราเทพยวดี",
        NAME.replace("นเรน", "นเรศน")
    );
    let issues = checker
        .check_document(&parse_free_text(&mixed).blocks, None)
        .issues;
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].kind, SpellErrorKind::RoyalName);
    assert_eq!(issues[0].word, "นเรศนทิราเทพยวดี");
    assert_eq!(issues[0].suggestions, ["นเรนทิราเทพยวดี"]);
}

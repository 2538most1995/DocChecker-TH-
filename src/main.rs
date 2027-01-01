//! Entry point ของ DocChecker TH (100% Pure Rust Native macOS & Windows App)
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 4 && args[1] == "--cross" {
        let engine = doc_checker_th::DocCheckerEngine::initialize_fast();
        let paths: Vec<std::path::PathBuf> = args[2..].iter().map(std::path::PathBuf::from).collect();
        match engine.run_cross_document_audit(&paths) {
            Ok(rep) => {
                println!(
                    "CROSS_AUDIT: docs={} | issues={}",
                    rep.document_count, rep.issue_count
                );
                for p in &rep.profiles {
                    println!(
                        "  DOC: {} | stage={:?} | date={:?} | budget={:?} | codes={:?}",
                        p.file_name,
                        p.stage,
                        p.primary_date.as_ref().map(|d| &d.3),
                        p.max_budget_satang,
                        p.budget_codes
                    );
                }
                for i in &rep.issues {
                    println!("  [L4] {} — {}", i.title, i.message);
                }
            }
            Err(err) => eprintln!("CROSS_ERR: {err}"),
        }
        return;
    }
    if args.len() >= 3 && args[1] == "--check" {
        let engine = doc_checker_th::DocCheckerEngine::initialize_fast();
        for p in &args[2..] {
            let path = std::path::Path::new(p);
            match engine.analyze_path(path) {
                Ok(res) => {
                    println!(
                        "FILE: {} | fmt={:?} | {} | {}ms | consistency={} | spelling={}",
                        res.file_name,
                        res.format,
                        res.summary_label,
                        res.elapsed_ms,
                        res.consistency.issue_count,
                        res.spelling.issue_count
                    );
                    for i in &res.consistency.issues {
                        println!("  [C:{}] {}", i.badge_label, i.title);
                    }
                    for s in &res.spelling.issues {
                        println!(
                            "  [S:{:?}] {} -> {:?} ({})",
                            s.kind, s.word, s.suggestions, s.source_part
                        );
                    }
                }
                Err(err) => eprintln!("ERR ({p}): {err}"),
            }
        }
        return;
    }

    #[cfg(target_os = "macos")]
    doc_checker_th::macos_ui::run_app();

    #[cfg(target_os = "windows")]
    doc_checker_th::windows_ui::run_app();

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        eprintln!("DocChecker TH Native UI รองรับ macOS และ Windows (ใช้ --check / --cross ได้ทุกแพลตฟอร์ม)");
    }
}

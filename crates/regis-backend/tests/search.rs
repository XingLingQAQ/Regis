mod common;
use common::*;
use regis_backend::{
    CancellationToken, MemoryBackend, ParallelSearcher,
    search::{DataPattern, SearchQuery},
};
use regis_core::{
    RegBackend, RegValueData,
    backend::{SearchPattern, SearchScope},
};
fn query(root: regis_core::CanonicalPath, pattern: DataPattern) -> SearchQuery {
    SearchQuery {
        roots: vec![root],
        pattern,
        scope: SearchScope::ValueData,
        types: vec![],
    }
}
fn text(s: &str) -> DataPattern {
    DataPattern::Text(SearchPattern::Literal {
        text: s.into(),
        case_sensitive: false,
    })
}
#[test]
fn binary_hex_and_utf16_search_are_lossless() {
    let b = MemoryBackend::new();
    let p = path("Search");
    b.create_key(&p).unwrap();
    b.set_value(
        &p,
        &value(
            "binary",
            RegValueData::Binary(vec![0xde, 0xad, 65, 0, 0, 0xd8]),
        ),
    )
    .unwrap();
    for pattern in [
        DataPattern::Hex(vec![0xde, 0xad]),
        DataPattern::Utf16(vec![65, 0xd800]),
        text("DE AD"),
        text("A"),
    ] {
        assert_eq!(
            ParallelSearcher::new(&b)
                .search(
                    &query(p.clone(), pattern),
                    &CancellationToken::new(),
                    |_| {}
                )
                .unwrap()
                .hits,
            1
        );
    }
}
#[test]
fn skip_links_and_deduplicate_overlapping_roots() {
    let b = MemoryBackend::new();
    let p = path("Search");
    seed(&b, &path("Search\\Link"));
    b.set_value(
        &path("Search\\Link"),
        &value("SymbolicLinkValue", RegValueData::Link(vec![65])),
    )
    .unwrap();
    b.set_value(&p, &value("a", RegValueData::string("needle")))
        .unwrap();
    let mut q = query(p.clone(), text("needle"));
    q.roots = vec![p.clone(), p, path("Search\\Link")];
    assert_eq!(
        ParallelSearcher::new(&b)
            .search(&q, &CancellationToken::new(), |_| {})
            .unwrap()
            .hits,
        1
    );
}
#[test]
fn cancellation_is_reported_without_hiding_other_errors() {
    let b = MemoryBackend::new();
    let p = path("Search");
    b.create_key(&p).unwrap();
    for n in 0..100 {
        b.set_value(&p, &value(&n.to_string(), RegValueData::string("x")))
            .unwrap();
    }
    let cancel = CancellationToken::new();
    let summary = ParallelSearcher::new(&b)
        .search(&query(p, text("x")), &cancel, |_| cancel.cancel())
        .unwrap();
    assert!(summary.cancelled);
    assert_eq!(summary.hits, 1);
    assert!(
        ParallelSearcher::new(&b)
            .search(
                &query(path("Missing"), text("x")),
                &CancellationToken::new(),
                |_| {}
            )
            .is_err()
    );
}
#[test]
fn all_roots_accepts_only_machine_and_sid_roots() {
    assert!(SearchQuery::all_roots(path("Software"), [], text("x"), SearchScope::All).is_err());
    assert!(SearchQuery::all_roots(path(""), [], text("x"), SearchScope::All).is_ok());
}
#[test]
fn regex_type_filters_and_value_names() {
    let b = MemoryBackend::new();
    let p = path("Search");
    b.create_key(&p).unwrap();
    b.set_value(&p, &value("NAME", RegValueData::string("literal")))
        .unwrap();
    let mut q = query(
        p,
        DataPattern::Text(SearchPattern::Regex {
            expression: "^literal$".into(),
            case_sensitive: true,
        }),
    );
    q.types = vec![regis_core::RegType::Sz];
    assert_eq!(
        ParallelSearcher::new(&b)
            .search(&q, &CancellationToken::new(), |_| {})
            .unwrap()
            .hits,
        1
    );
    q.types = vec![regis_core::RegType::Binary];
    assert_eq!(
        ParallelSearcher::new(&b)
            .search(&q, &CancellationToken::new(), |_| {})
            .unwrap()
            .hits,
        0
    );
}

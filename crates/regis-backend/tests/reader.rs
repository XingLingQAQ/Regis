mod common;
use common::*;
use regis_backend::{
    CancellationToken, KeyFlags, MemoryBackend, ParallelSearcher, RegistryReader,
    capture::capture_read,
    search::{DataPattern, SearchQuery},
};
use regis_core::{
    CanonicalPath, RegBackend, RegError, RegReadBackend, RegResult, RegValueData,
    backend::{CanonicalKeyNode, SearchPattern, SearchScope},
    model::{AclSummary, KeyMeta},
    tx::RawValue,
};
struct Reader {
    inner: MemoryBackend,
    deny_meta: bool,
    deny_values: bool,
    missing_values: std::sync::atomic::AtomicUsize,
}
impl RegReadBackend for Reader {
    fn list_subkeys(&self, p: &CanonicalPath) -> RegResult<Vec<CanonicalKeyNode>> {
        self.inner.list_subkeys(p)
    }
    fn list_values(&self, p: &CanonicalPath) -> RegResult<Vec<RawValue>> {
        let remaining = self
            .missing_values
            .load(std::sync::atomic::Ordering::SeqCst);
        if p == &path(r"Root\Denied")
            && remaining > 0
            && self
                .missing_values
                .compare_exchange(
                    remaining,
                    remaining - 1,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                )
                .is_ok()
        {
            return Err(RegError::NotFound("fixture disappearing value".into()));
        }
        if self.deny_values && p == &path("Root\\Denied") {
            return Err(RegError::AccessDenied(p.to_string()));
        }
        self.inner.list_values(p)
    }
    fn get_key_meta(&self, p: &CanonicalPath) -> RegResult<KeyMeta> {
        if self.deny_meta && p == &path("Root\\Denied") {
            return Err(RegError::AccessDenied(p.to_string()));
        }
        self.inner.get_key_meta(p)
    }
    fn read_value(&self, p: &CanonicalPath, n: &[u16]) -> RegResult<RawValue> {
        self.inner.read_value(p, n)
    }
    fn read_acl(&self, p: &CanonicalPath) -> RegResult<AclSummary> {
        self.inner.read_acl(p)
    }
}
impl RegistryReader for Reader {
    fn subkey_names(&self, p: &CanonicalPath, c: &CancellationToken) -> RegResult<Vec<Vec<u16>>> {
        self.inner.subkey_names(p, c)
    }
    fn is_link(&self, p: &CanonicalPath) -> RegResult<bool> {
        self.inner.is_link(p)
    }
}
fn reader() -> Reader {
    let inner = MemoryBackend::new();
    seed(&inner, &path("Root\\Denied"));
    seed(&inner, &path("Root\\Readable"));
    inner
        .set_value(
            &path("Root\\Denied"),
            &value("data", RegValueData::string("needle")),
        )
        .unwrap();
    Reader {
        inner,
        deny_meta: true,
        deny_values: false,
        missing_values: Default::default(),
    }
}
#[test]
fn a_disappearing_value_never_hides_a_live_subtree() {
    let mut r = reader();
    r.deny_meta = false;
    r.missing_values = 1.into();
    let capture = || {
        regis_backend::capture::capture_read_with_progress(
            &r,
            &[path("Root")],
            &CancellationToken::new(),
            &|| {},
        )
    };
    let state = capture().unwrap();
    assert!(
        state
            .keys
            .iter()
            .any(|k| k.path == path(r"Root\Denied") && k.values.len() == 1)
    );
    r.missing_values
        .store(2, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(capture(), Err(RegError::Conflict(_))));
}

#[test]
fn search_never_opens_child_metadata() {
    let r = reader();
    let q = SearchQuery {
        roots: vec![path("Root")],
        pattern: DataPattern::Text(SearchPattern::Literal {
            text: "needle".into(),
            case_sensitive: true,
        }),
        scope: SearchScope::ValueData,
        types: vec![],
    };
    assert_eq!(
        ParallelSearcher::new(&r)
            .search(&q, &CancellationToken::new(), |_| {})
            .unwrap()
            .hits,
        1
    );
}
#[test]
fn capture_reports_denied_subtree_but_keeps_readable_siblings() {
    let r = reader();
    let state = capture_read(&r, &[path("Root")], &CancellationToken::new()).unwrap();
    assert_eq!(state.keys.len(), 2);
    assert_eq!(
        state.losses.unreadable_subtrees[0].path,
        path("Root\\Denied")
    );
    assert!(state.keys.iter().any(|k| k.path == path("Root\\Readable")));
}
#[test]
fn interactive_search_reports_omissions_and_bounds_binary_preview() {
    let mut r = reader();
    r.deny_values = true;
    let mut blob = vec![0u8; 1024];
    blob.push(53);
    r.inner
        .set_value(
            &path(r"Root\Readable"),
            &value("test", RegValueData::Binary(blob)),
        )
        .unwrap();
    let mut q = SearchQuery {
        roots: vec![path("Root")],
        pattern: DataPattern::Hex(vec![53]),
        scope: SearchScope::ValueData,
        types: vec![],
    };
    let (s, skipped) = ParallelSearcher::new(&r)
        .search_interactive(&q, &CancellationToken::new(), |hit| {
            assert_eq!(hit.path, path(r"Root\Readable"));
            assert!(hit.preview.len() < 768 && hit.preview.contains('…'));
        })
        .unwrap();
    assert_eq!((s.hits, skipped), (1, 1));
    q.scope = SearchScope::Keys;
    q.pattern = DataPattern::Text(SearchPattern::Literal {
        text: "Denied".into(),
        case_sensitive: false,
    });
    let (s, skipped) = ParallelSearcher::new(&r)
        .search_interactive(&q, &CancellationToken::new(), |_| {})
        .unwrap();
    assert_eq!((s.hits, skipped), (1, 0));
}
#[test]
fn read_errors_do_not_become_empty_search_results() {
    let mut r = reader();
    r.deny_values = true;
    let q = SearchQuery {
        roots: vec![path("Root")],
        pattern: DataPattern::Hex(vec![1]),
        scope: SearchScope::All,
        types: vec![],
    };
    assert!(matches!(
        ParallelSearcher::new(&r).search(&q, &CancellationToken::new(), |_| {}),
        Err(RegError::AccessDenied(_))
    ));
}
#[test]
fn uninitialized_memory_link_is_also_skipped() {
    let b = MemoryBackend::new();
    b.create_key_with_flags(
        &path("Link"),
        KeyFlags {
            symbolic_link: true,
            volatile: false,
        },
    )
    .unwrap();
    let q = SearchQuery {
        roots: vec![path("Link")],
        pattern: DataPattern::Text(SearchPattern::Literal {
            text: "".into(),
            case_sensitive: true,
        }),
        scope: SearchScope::Keys,
        types: vec![],
    };
    assert_eq!(
        ParallelSearcher::new(&b)
            .search(&q, &CancellationToken::new(), |_| {})
            .unwrap()
            .hits,
        0
    );
}
#[test]
fn linked_cancellation_observes_either_parent() {
    let a = CancellationToken::new();
    let b = CancellationToken::new();
    let c = a.linked(&b);
    assert!(!c.is_cancelled());
    b.cancel();
    assert!(c.is_cancelled());
    assert!(!a.is_cancelled());
}

#[test]
fn readonly_snapshot_skips_symbolic_links_while_write_capture_rejects_them() {
    let b = MemoryBackend::new();
    let software = path("Software");
    let app = path("Software\\MyApp");
    let classes_link = path("Software\\Classes");
    seed(&b, &app);
    b.set_value(&app, &value("Version", RegValueData::Dword(1)))
        .unwrap();
    b.create_key_with_flags(
        &classes_link,
        KeyFlags {
            symbolic_link: true,
            volatile: false,
        },
    )
    .unwrap();

    // Write/undo capture must stay strict and refuse symbolic links.
    let err = capture_read(
        &b,
        std::slice::from_ref(&software),
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        RegError::Unsupported(ref msg) if msg.contains("core KeyImage cannot preserve symbolic-link flags")
    ));

    // Read-only snapshot capture skips symbolic links and succeeds cleanly.
    let before = regis_backend::capture::capture_read_with_progress(
        &b,
        std::slice::from_ref(&software),
        &CancellationToken::new(),
        &|| {},
    )
    .unwrap();
    assert!(before.losses.unreadable_subtrees.is_empty());
    assert!(before.keys.iter().any(|k| k.path == app));
    assert!(!before.keys.iter().any(|k| k.path == classes_link));

    // Snapshot comparison (diff_states) succeeds after modifying a non-link sibling.
    b.set_value(&app, &value("Version", RegValueData::Dword(2)))
        .unwrap();
    let after = regis_backend::capture::capture_read_with_progress(
        &b,
        std::slice::from_ref(&software),
        &CancellationToken::new(),
        &|| {},
    )
    .unwrap();
    let diff = regis_backend::overlay::diff_states(&before, &after).unwrap();
    assert_eq!(diff.operations.len(), 1);
}

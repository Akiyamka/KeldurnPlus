//! Synthetic installed-resource fixtures. No downloaded game data is included.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use benilla_formats::{Chain, ResolvedFile, ResourceFile};
use serde_json::{json, Value};

static NEXT: AtomicU64 = AtomicU64::new(0);
const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "benilla-content-store-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("objects")).unwrap();
        Self(std::fs::canonicalize(root).unwrap())
    }

    fn manifest(&self, selected: &str, files: Value) {
        self.raw_manifest(selected, &json!({ "schema": 1, "files": files }));
    }

    fn raw_manifest(&self, selected: &str, value: &Value) {
        std::fs::write(
            self.0.join(format!("manifest-{selected}.json")),
            serde_json::to_vec(value).unwrap(),
        )
        .unwrap();
        std::fs::write(self.0.join("keldurn-resources.active"), selected).unwrap();
    }

    fn object(&self, index: u64, name: &str, bytes: &[u8]) -> Value {
        // Synthetic object names exercise metadata lookup; explicit integrity checks use real digests.
        let hash = format!("{index:064x}");
        std::fs::write(self.0.join("objects").join(&hash), bytes).unwrap();
        json!({ "name": name, "bytes": bytes.len(), "sha256": hash })
    }

    fn open(&self) -> Chain {
        Chain::open(&self.0).unwrap()
    }

    fn open_error(&self) -> String {
        match Chain::open(&self.0) {
            Err(error) => format!("{error:#}"),
            Ok(_) => panic!("invalid fixture opened"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mixed_case_and_separators_resolve_one_object_and_list_like_mpq() {
    let f = Fixture::new();
    let entry = f.object(1, "interface/icons/example.blp", b"texture");
    f.manifest(FIRST, json!([entry]));
    let chain = f.open();
    for path in [
        "Interface\\Icons\\EXAMPLE.blp",
        "interface/icons/example.blp",
    ] {
        assert!(chain.contains(path));
        assert_eq!(chain.read(path).unwrap(), b"texture");
    }
    let listed = chain.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "interface\\icons\\example.blp");
    assert_eq!(listed[0].size, 7);
    assert_eq!(chain.texture_scale("interface/icons/example.blp"), 1);
    assert!(!chain.upscale_mounted());
    assert_eq!(
        chain.manifest_path(),
        Some(f.0.join(format!("manifest-{FIRST}.json")).as_path())
    );
    let object = f.0.join("objects").join(format!("{:064x}", 1));
    assert_eq!(
        chain.find_file_archive("INTERFACE/ICONS/EXAMPLE.BLP"),
        Some(object.as_path())
    );
}

#[test]
fn resolved_stream_is_independent_seekable_and_survives_chain_drop() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Chain>();
    send_sync::<ResolvedFile>();
    send_sync::<ResourceFile>();

    let f = Fixture::new();
    let entry = f.object(2, "sound/bed.wav", b"0123456789");
    f.manifest(FIRST, json!([entry]));
    let chain = f.open();
    let resolved = chain.file_for("Sound\\Bed.wav").unwrap();
    drop(chain);
    assert_eq!(resolved.size(), 10);
    assert_eq!(resolved.sha256(), Some(format!("{:064x}", 2).as_str()));
    let mut stream = resolved.open().unwrap();
    assert_eq!(stream.size(), 10);
    let mut prefix = [0; 3];
    stream.read_exact(&mut prefix).unwrap();
    assert_eq!(&prefix, b"012");
    stream.seek(SeekFrom::End(-2)).unwrap();
    let mut tail = Vec::new();
    stream.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, b"89");
    stream.seek(SeekFrom::Start(3)).unwrap();
    assert_eq!(stream.read(&mut prefix).unwrap(), 3);
    assert_eq!(&prefix, b"345");
    assert_eq!(resolved.read().unwrap(), b"0123456789");
}

#[test]
fn active_manifest_is_pinned_and_ignores_delivery_chunks() {
    let f = Fixture::new();
    let mut first = f.object(1, "first.txt", b"first");
    first["deflate_chunks"] = json!([{ "sha256": "not-local", "bytes": 999 }]);
    f.manifest(FIRST, json!([first]));
    let chain = f.open();
    let second = f.object(2, "second.txt", b"second");
    f.manifest(SECOND, json!([second]));
    assert!(chain.contains("first.txt"));
    assert!(!chain.contains("second.txt"));
    assert_eq!(chain.read("first.txt").unwrap(), b"first");
    let reopened = f.open();
    assert!(reopened.contains("second.txt"));
    assert!(!reopened.contains("first.txt"));
}

#[test]
fn locale_comes_from_the_manifest_wow_ini() {
    let f = Fixture::new();
    let ini = f.object(
        1,
        "wow.ini",
        b"[WoW Config]\nLanguage=de\nCountry=DE\nRegion=3\n",
    );
    f.manifest(FIRST, json!([ini]));
    assert_eq!(f.open().locale().name(), "deDE");
    f.manifest(SECOND, json!([]));
    assert_eq!(f.open().locale().tag(), 0);
}

#[test]
fn macro_icon_enumeration_keeps_backslash_and_md5_rules() {
    let f = Fixture::new();
    let entries = [
        f.object(1, "interface/icons/z.blp", b"z"),
        f.object(2, "interface/icons/a.blp", b"a"),
        f.object(3, "interface/icons/a.blp.md5", b"digest"),
        f.object(4, "other/icon.blp", b"other"),
    ];
    f.manifest(FIRST, json!(entries));
    let chain = f.open();
    assert_eq!(
        chain.enumerate_archive_files("INTERFACE\\ICONS\\"),
        ["interface\\icons\\a.blp", "interface\\icons\\z.blp"]
    );
    assert!(chain.enumerate_archive_files("Interface/Icons/").is_empty());
}

#[test]
fn missing_or_wrong_sized_objects_report_the_logical_file_and_backing_path() {
    let f = Fixture::new();
    let entry = f.object(3, "world/map.adt", b"expected");
    let object = f.0.join("objects").join(format!("{:064x}", 3));
    f.manifest(FIRST, json!([entry]));
    let chain = f.open();
    std::fs::write(&object, b"bad").unwrap();
    let wrong_size = chain.read("World\\Map.adt").unwrap_err().to_string();
    assert!(wrong_size.contains("World\\Map.adt"), "{wrong_size}");
    assert!(
        wrong_size.contains("expected a file of 8 bytes"),
        "{wrong_size}"
    );
    assert!(
        wrong_size.contains(&object.display().to_string()),
        "{wrong_size}"
    );
    std::fs::remove_file(&object).unwrap();
    assert!(
        chain.contains("world/map.adt"),
        "contains reflects the pinned manifest"
    );
    let missing = format!("{:#}", chain.read("world/map.adt").unwrap_err());
    assert!(missing.contains("world/map.adt"), "{missing}");
    assert!(missing.contains(&object.display().to_string()), "{missing}");
    let absent = chain.read("not-listed.blp").unwrap_err().to_string();
    assert!(absent.contains("not-listed.blp"), "{absent}");
}

#[test]
fn unsafe_and_ambiguous_manifest_paths_are_rejected() {
    for name in [
        "",
        "/absolute",
        "\\absolute",
        "../parent",
        "a/../b",
        "a/./b",
        "a//b",
        "C:\\file",
        "a\0b",
    ] {
        let f = Fixture::new();
        let entry = f.object(1, name, b"data");
        f.manifest(FIRST, json!([entry]));
        assert!(f.open_error().contains("invalid resource name"), "{name:?}");
    }
    let f = Fixture::new();
    let a = f.object(1, "Interface/Icons/a.blp", b"a");
    let b = f.object(2, "interface\\icons\\A.BLP", b"b");
    f.manifest(FIRST, json!([a, b]));
    assert!(f.open_error().contains("duplicate resource name"));
}

#[test]
fn lookup_cannot_escape_the_manifest_namespace() {
    let f = Fixture::new();
    let entry = f.object(1, "file.txt", b"data");
    f.manifest(FIRST, json!([entry]));
    let chain = f.open();
    for name in ["../file.txt", "/file.txt", "C:\\file.txt", "a/../file.txt"] {
        assert!(!chain.contains(name));
        assert!(chain.find_file_archive(name).is_none());
        assert!(chain.file_for(name).is_err());
    }
}

#[test]
fn malformed_selectors_digests_manifests_and_schemas_do_not_fall_back_to_mpq() {
    let f = Fixture::new();
    std::fs::write(f.0.join("keldurn-resources.active"), "../manifest").unwrap();
    assert!(f.open_error().contains("invalid manifest selector"));
    f.raw_manifest(FIRST, &json!({ "schema": 2, "files": [] }));
    assert!(f
        .open_error()
        .contains("unsupported resource manifest schema 2"));
    f.raw_manifest(
        FIRST,
        &json!({ "schema": 1, "files": [
        { "name": "item.blp", "bytes": 4, "sha256": "../escape" }
    ] }),
    );
    let invalid_hash = f.open_error();
    assert!(
        invalid_hash.contains("invalid object digest for resource item.blp"),
        "{invalid_hash}"
    );
    f.raw_manifest(FIRST, &json!({ "schema": 1, "files": [] }));
    std::fs::write(f.0.join(format!("manifest-{FIRST}.json")), b"{bad-json").unwrap();
    assert!(f.open_error().contains("parsing resource manifest"));
    std::fs::remove_file(f.0.join(format!("manifest-{FIRST}.json"))).unwrap();
    assert!(f.open_error().contains("reading resource manifest"));
}

#[test]
fn absent_active_selector_preserves_mpq_mount_errors() {
    let f = Fixture::new();
    assert!(f
        .open_error()
        .contains("Failed to open archive Data\\model.MPQ"));
}

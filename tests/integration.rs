use std::fs;
use std::path::Path;

use tempfile::TempDir;

use eamm_tags::config::{Config, MediaType};
use eamm_tags::db::files::IndexOptions;
use eamm_tags::db::tags::TagModifier;
use eamm_tags::db::Database;
use eamm_tags::query::QueryOptions;
use eamm_tags::scanner::compute_partial_blake3;

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

#[test]
fn partial_blake3_handles_small_and_large_files() {
    let tmp = TempDir::new().unwrap();

    let small = tmp.path().join("small.png");
    write_bytes(&small, b"hello tiny png");
    let h1 = compute_partial_blake3(&small, 14).unwrap();
    let h2 = compute_partial_blake3(&small, 14).unwrap();
    assert_eq!(h1, h2);

    // > 128 KiB file: changing head or tail changes hash
    let large = tmp.path().join("large.mp4");
    let mut data = vec![0xABu8; 300_000];
    write_bytes(&large, &data);
    let hl1 = compute_partial_blake3(&large, data.len() as u64).unwrap();

    data[299_999] = 0xCD;
    write_bytes(&large, &data);
    let hl2 = compute_partial_blake3(&large, data.len() as u64).unwrap();
    assert_ne!(hl1, hl2);
}

#[test]
fn index_reconcile_move_and_boolean_queries() {
    let tmp = TempDir::new().unwrap();
    let media_dir = tmp.path().join("media");
    let db_path = tmp.path().join("index.db");

    let img_peru = media_dir.join("viajes/cusco.jpg");
    let img_bolivia = media_dir.join("viajes/uyuni.png");
    let vid_wip = media_dir.join("clips/test.mp4");
    let ignored_txt = media_dir.join("notes.txt");

    write_bytes(&img_peru, b"cusco image payload 001");
    write_bytes(&img_bolivia, b"uyuni image payload 002");
    write_bytes(&vid_wip, b"video payload 003");
    write_bytes(&ignored_txt, b"plain text ignored by scanner");

    let cfg = Config::default();
    let mut db = Database::open(&db_path).unwrap();

    // 1. Initial index
    let rep1 = db
        .index_roots(std::slice::from_ref(&media_dir), &cfg, IndexOptions::default())
        .unwrap();
    assert_eq!(rep1.scanned, 3);
    assert_eq!(rep1.inserted, 3);
    assert_eq!(rep1.unchanged, 0);

    // 2. Re-index with no changes -> fast-path unchanged
    let rep2 = db
        .index_roots(std::slice::from_ref(&media_dir), &cfg, IndexOptions::default())
        .unwrap();
    assert_eq!(rep2.scanned, 3);
    assert_eq!(rep2.unchanged, 3);
    assert_eq!(rep2.inserted, 0);
    assert_eq!(rep2.updated, 0);

    // 3. Apply hierarchical tags
    db.apply_tags(
        &[
            TagModifier::parse("+Viajes/Peru/Cusco").unwrap(),
            TagModifier::parse("+nocturna").unwrap(),
        ],
        std::slice::from_ref(&img_peru),
        &cfg,
    )
    .unwrap();
    db.apply_tags(
        &[
            TagModifier::parse("+viajes/bolivia").unwrap(),
            TagModifier::parse("+nocturna").unwrap(),
            TagModifier::parse("+borrador").unwrap(),
        ],
        std::slice::from_ref(&img_bolivia),
        &cfg,
    )
    .unwrap();
    db.apply_tags(
        &[TagModifier::parse("+borrador").unwrap()],
        std::slice::from_ref(&vid_wip),
        &cfg,
    )
    .unwrap();

    // 4. Hierarchical + boolean queries
    let res = db
        .query_paths(
            "(viajes/peru OR viajes/bolivia) AND nocturna AND NOT borrador",
            QueryOptions::default(),
        )
        .unwrap();
    assert_eq!(res.len(), 1);
    assert!(res[0].ends_with("cusco.jpg"));

    // Parent tag `viajes` matches both cusco and uyuni
    let all_viajes = db.query_paths("viajes", QueryOptions::default()).unwrap();
    assert_eq!(all_viajes.len(), 2);

    // Exact tag `=viajes` matches 0 (only subtags were applied)
    let exact_viajes = db.query_paths("=viajes", QueryOptions::default()).unwrap();
    assert_eq!(exact_viajes.len(), 0);

    // Unary NOT + type filter
    let non_draft_videos = db
        .query_paths(
            "NOT borrador",
            QueryOptions {
                media_type: Some(MediaType::Video),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(non_draft_videos.len(), 0);

    // 5. Offline file move -> re-index reconciles and preserves tags!
    let moved_peru = media_dir.join("archivo/cusco_renamed.jpg");
    fs::create_dir_all(moved_peru.parent().unwrap()).unwrap();
    fs::rename(&img_peru, &moved_peru).unwrap();

    let rep3 = db
        .index_roots(std::slice::from_ref(&media_dir), &cfg, IndexOptions::default())
        .unwrap();
    assert_eq!(rep3.marked_missing, 1);
    assert_eq!(rep3.reconciled, 1);
    assert_eq!(rep3.inserted, 0);

    let after_move = db
        .query_paths("viajes/peru AND nocturna", QueryOptions::default())
        .unwrap();
    assert_eq!(after_move.len(), 1);
    assert!(after_move[0].ends_with("cusco_renamed.jpg"));

    // 6. list-dir returns only direct children of `archivo/`
    let dir_tags = db.list_dir(&media_dir.join("archivo")).unwrap();
    assert_eq!(
        dir_tags.get("cusco_renamed.jpg").unwrap(),
        &vec!["nocturna".to_string(), "viajes/peru/cusco".to_string()]
    );

    // 7. Directory `mv` updates all children atomically
    let old_dir = media_dir.join("archivo");
    let new_dir = media_dir.join("seleccion");
    fs::rename(&old_dir, &new_dir).unwrap();
    let mv_rep = db.move_path(&old_dir, &new_dir).unwrap();
    assert_eq!(mv_rep.updated_files, 1);

    let after_dir_mv = db.query_paths("viajes/peru", QueryOptions::default()).unwrap();
    assert_eq!(after_dir_mv.len(), 1);
    assert!(after_dir_mv[0].contains("/seleccion/cusco_renamed.jpg"));

    // 8. Hierarchical rolled-up tag counts (synthesizes `viajes` and `viajes/peru`)
    let hier = db.list_tags_hierarchical(None).unwrap();
    let find_cnt = |name: &str| hier.iter().find(|t| t.name == name).map(|t| t.count);
    assert_eq!(find_cnt("viajes"), Some(2));
    assert_eq!(find_cnt("viajes/peru"), Some(1));
    assert_eq!(find_cnt("viajes/peru/cusco"), Some(1));
    assert_eq!(find_cnt("viajes/bolivia"), Some(1));

    let sub_peru = db.list_tags_hierarchical(Some("viajes/peru")).unwrap();
    assert_eq!(sub_peru.len(), 2); // viajes/peru + viajes/peru/cusco
    assert!(sub_peru.iter().all(|t| t.name.starts_with("viajes/peru")));

    // 9. Recursive tag rename
    let renamed = db.rename_tag("viajes", "trips", true).unwrap();
    assert_eq!(renamed, 2);
    let trips = db.query_paths("trips/peru", QueryOptions::default()).unwrap();
    assert_eq!(trips.len(), 1);
}

#[test]
fn cli_end_to_end_workflow() {
    use std::process::Command;

    let tmp = TempDir::new().unwrap();
    let media_dir = tmp.path().join("pics");
    let db_path = tmp.path().join("cli.db");
    let photo = media_dir.join("render_01.png");
    write_bytes(&photo, b"fake png bytes for cli test");

    let bin = env!("CARGO_BIN_EXE_eamm-tags");

    // 1. Tag file on the fly with both +tag and -tag (verifies hyphen handling in clap)
    let out = Command::new(bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "tag",
            "+arte/3d",
            "+render",
            "-wip",
            "--",
            photo.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "tag failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Query JSON output
    let out = Command::new(bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "q",
            "arte AND NOT wip",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["media_type"], "image");
    assert_eq!(arr[0]["tags"], serde_json::json!(["arte/3d", "render"]));

    // 3. tags --flat
    let out = Command::new(bin)
        .args(["--db", db_path.to_str().unwrap(), "tags", "--flat"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("arte/3d\t1"));
    assert!(stdout.contains("render\t1"));

    // 4. list-dir --json
    let out = Command::new(bin)
        .args([
            "--db",
            db_path.to_str().unwrap(),
            "list-dir",
            media_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let dir_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        dir_json["render_01.png"],
        serde_json::json!(["arte/3d", "render"])
    );

    // 5. status --json
    let out = Command::new(bin)
        .args(["--db", db_path.to_str().unwrap(), "status", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let status_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status_json["active_files"], 1);
    assert_eq!(status_json["tags"], 2);
}

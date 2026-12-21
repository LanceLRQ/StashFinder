use stashfinder_core::search::*;
use stashfinder_store::{
    search::{SearchIndex, query::*},
    volume::*,
};
use std::{
    collections::HashSet,
    sync::{Arc, atomic::AtomicBool},
};
fn source(name: &str, files: &[(&str, Option<u64>, u8)]) -> Source {
    let d = tempfile::tempdir().unwrap();
    let mut v = Volume::create(&d.path().join("v.sqlite"), "{}").unwrap();
    let g = v.begin_generation().unwrap();
    let mut objects = vec![Object {
        identity: None,
        id: vec![0],
        source: "test".into(),
        kind: "folder".into(),
        size: None,
        created: None,
        modified: None,
        attributes: 0,
    }];
    let mut entries = vec![Entry {
        id: vec![0],
        object: vec![0],
        parent: None,
        name: vec![92],
    }];
    let mut seen = HashSet::new();
    for (i, (name, size, object)) in files.iter().enumerate() {
        if seen.insert(object) {
            objects.push(Object {
                identity: None,
                id: vec![*object],
                source: "test".into(),
                kind: "file".into(),
                size: size.map(|s| s as i64),
                created: None,
                modified: None,
                attributes: 0,
            });
        }
        entries.push(Entry {
            id: ((i + 1) as u32).to_le_bytes().to_vec(),
            object: vec![*object],
            parent: Some(vec![0]),
            name: name.encode_utf16().collect(),
        });
    }
    v.write_batch(g, &objects, &entries, &[], None).unwrap();
    v.complete(g).unwrap();
    v.publish(g).unwrap();
    Source {
        video_results: Default::default(),
        id: name.into(),
        name: name.into(),
        filesystem: name.into(),
        connection: "offline".into(),
        mounts: vec![],
        index: Arc::new(SearchIndex::load(&v).unwrap().unwrap()),
        needs_validation: false,
    }
}
#[test]
fn folded_and_original_names_keep_unicode_case_and_extension_order() {
    let disk = source(
        "mixed",
        &[
            ("资料.Ä", Some(1), 1),
            ("资料.ä", Some(2), 2),
            ("abc.txt", Some(3), 3),
        ],
    );
    for (case_sensitive, expected) in [(true, 1), (false, 2)] {
        let options = QueryOptions {
            case_sensitive,
            sort: SortField::Extension,
            ..Default::default()
        };
        let query = Query::compile("资料.ä", false, &options).unwrap();
        let results = ResultSet::run(
            vec![disk.clone()],
            &query,
            &options,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(results.len(), expected);
        assert_eq!(
            results.page(0, 3).unwrap().last().unwrap().file.name,
            "资料.ä"
        );
    }
}

#[cfg(feature = "query-bench")]
#[test]
fn large_search_keeps_complete_cross_partition_order_and_group_ids() {
    let count = 350_003;
    let disks = synthetic_sources(count);
    let options = QueryOptions::default();
    for text in ["深目录", "dupe:name;size"] {
        let q = Query::compile(text, false, &options).unwrap();
        let results = ResultSet::run(disks.clone(), &q, &options, &AtomicBool::new(false)).unwrap();
        let dupe = !q.duplicate().is_empty();
        assert_eq!(results.len(), count - usize::from(dupe));
        assert_eq!(results.groups, if dupe { 100_000 } else { 0 });
        let mut previous = None;
        let mut group = 0;
        for offset in (0..results.len()).step_by(100) {
            for hit in results.page(offset, 100).unwrap() {
                let key = (hit.file.name, hit.partition_id, hit.file.entry);
                if previous
                    .as_ref()
                    .is_none_or(|prev: &(String, String, Vec<u8>)| prev.0 != key.0)
                {
                    group += 1;
                }
                assert!(previous.as_ref().is_none_or(|prev| prev < &key));
                assert_eq!(hit.duplicate_group, dupe.then_some(group));
                previous = Some(key);
            }
        }
    }
}

#[test]
fn result_visual_references_keep_the_query_snapshot_revision() {
    let options = QueryOptions::default();
    let query = Query::compile("image", false, &options).unwrap();
    let result = ResultSet::run(
        vec![source("photos", &[("image.png", Some(10), 1)])],
        &query,
        &options,
        &AtomicBool::new(false),
    )
    .unwrap();
    let reference = result.reference(0).unwrap();
    let hit = result.page(0, 1).unwrap().remove(0);
    assert_eq!(hit.revision.to_string(), reference.revision);
    assert_eq!(hit.generation.to_string(), reference.generation);
    assert_eq!(hit.file.entry, reference.entry);
}

#[test]
fn reselects_the_same_entry_in_new_order_without_switching_to_a_hard_link() {
    let options = QueryOptions::default();
    let query = Query::compile("", false, &options).unwrap();
    let run = |files: &[(&str, Option<u64>, u8)]| {
        ResultSet::run(
            vec![source("photos", files)],
            &query,
            &options,
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let old = run(&[("b.png", Some(10), 1), ("c.png", Some(10), 1)]);
    let updated = run(&[
        ("b.png", Some(20), 1),
        ("c.png", Some(20), 1),
        ("a.png", Some(10), 2),
    ]);
    assert_eq!(updated.reselect(&old, 1).unwrap(), Some(2));
    let replaced = run(&[("b.png", Some(10), 1), ("c.png", Some(10), 3)]);
    assert_eq!(replaced.reselect(&old, 1).unwrap(), None);
}

#[test]
fn duplicates_are_filtered_globally_before_pagination_and_sorting() {
    let sources = vec![
        source(
            "a",
            &[
                ("same.txt", Some(0), 1),
                ("same.txt", Some(10), 2),
                ("unknown.txt", None, 3),
            ],
        ),
        source(
            "b",
            &[
                ("same.txt", Some(0), 1),
                ("other.txt", Some(10), 2),
                ("unknown.txt", None, 3),
            ],
        ),
    ];
    let options = QueryOptions {
        sort: SortField::Partition,
        ..Default::default()
    };
    let q = Query::compile("dupe:name;size", false, &options).unwrap();
    let result = ResultSet::run(sources, &q, &options, &AtomicBool::new(false)).unwrap();
    assert_eq!(result.len(), 2);
    assert_eq!(result.missing, 2);
    assert_eq!(result.groups, 1);
    let a = result.page(0, 1).unwrap();
    let b = result.page(1, 1).unwrap();
    assert_eq!(a[0].partition_id, "a");
    assert_eq!(b[0].partition_id, "b");
    assert_eq!(a[0].duplicate_group, b[0].duplicate_group);
    assert_eq!(a[0].file.size.as_deref(), Some("0"));
}
#[test]
fn hard_links_do_not_make_a_duplicate_object_but_remain_visible_in_real_groups() {
    let options = QueryOptions::default();
    let q = Query::compile("dupesize:", false, &options).unwrap();
    let links = || source("a", &[("one.txt", Some(9), 1), ("link.txt", Some(9), 1)]);
    assert_eq!(
        ResultSet::run(vec![links()], &q, &options, &AtomicBool::new(false))
            .unwrap()
            .len(),
        0
    );
    let r = ResultSet::run(
        vec![links(), source("b", &[("second.txt", Some(9), 1)])],
        &q,
        &options,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(r.len(), 3);
    assert!(
        r.page(0, 100)
            .unwrap()
            .iter()
            .filter(|r| r.hard_link)
            .count()
            == 2
    );
}
#[test]
fn all_results_are_sorted_not_just_first_200_and_cancelled_work_is_rejected() {
    let names = (0..240)
        .rev()
        .map(|i| format!("{i:03}.txt"))
        .collect::<Vec<_>>();
    let records = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), Some(i as u64), (i + 1) as u8))
        .collect::<Vec<_>>();
    let o = QueryOptions::default();
    let q = Query::compile("", false, &o).unwrap();
    let s = source("a", &records);
    assert!(ResultSet::run(vec![s.clone()], &q, &o, &AtomicBool::new(true)).is_err());
    let r = ResultSet::run(vec![s], &q, &o, &AtomicBool::new(false)).unwrap();
    assert_eq!(r.len(), 240);
    assert_eq!(r.page(0, 100).unwrap()[0].file.name, "000.txt");
    assert_eq!(
        r.page(220, 100).unwrap().last().unwrap().file.name,
        "239.txt"
    );
}

#[test]
fn combined_duplicate_result_matches_independent_reference_groups() {
    use std::collections::{BTreeSet, HashMap};
    let names = (0..200)
        .map(|i| {
            format!(
                "FILE-{:02}.{}",
                i % 20,
                if i % 2 == 0 { "txt" } else { "mkv" }
            )
        })
        .collect::<Vec<_>>();
    let records = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (
                n.as_str(),
                if i % 7 == 0 {
                    None
                } else {
                    Some((i % 10) as u64)
                },
                (i + 1) as u8,
            )
        })
        .collect::<Vec<_>>();
    let mut groups = HashMap::<(String, u64), Vec<usize>>::new();
    for (i, (name, size, _)) in records.iter().enumerate() {
        if let Some(size) = size {
            groups
                .entry((name.to_lowercase(), *size))
                .or_default()
                .push(i);
        }
    }
    let expected = groups
        .values()
        .filter(|g| g.len() > 1)
        .flatten()
        .map(|i| records[*i].2)
        .collect::<BTreeSet<_>>();
    let o = QueryOptions::default();
    let q = Query::compile("dupe:name;size", false, &o).unwrap();
    let result =
        ResultSet::run(vec![source("p", &records)], &q, &o, &AtomicBool::new(false)).unwrap();
    let actual = (0..result.len())
        .step_by(100)
        .flat_map(|offset| result.page(offset, 100).unwrap())
        .map(|r| r.file.object[0])
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, expected);
}

#[test]
fn offline_video_filter_uses_findings_and_explicit_extensions_still_match_names() {
    let run = |options: QueryOptions| {
        let mut disk = source(
            "offline",
            &[
                ("source.ts", None, 1),
                ("recording.dat", None, 2),
                ("audio.mp4", None, 3),
                ("movie.avi", None, 4),
                ("pending.mp4", None, 5),
                ("unconfirmed.mts", None, 6),
            ],
        );
        disk.video_results.extend([
            (vec![2], Some(true)),
            (vec![3], Some(false)),
            (vec![5], None),
        ]);
        let query = Query::compile("", false, &options).unwrap();
        ResultSet::run(vec![disk], &query, &options, &false.into())
            .unwrap()
            .page(0, 20)
            .unwrap()
            .into_iter()
            .map(|hit| hit.file.name)
            .collect::<HashSet<_>>()
    };
    let video = QueryOptions {
        video_extensions: vec!["ts".into(), "avi".into(), "mp4".into(), "mts".into()],
        ..Default::default()
    };
    assert_eq!(
        run(video.clone()),
        HashSet::from(["recording.dat".into(), "movie.avi".into()])
    );
    assert_eq!(
        run(QueryOptions {
            extensions: vec!["ts".into()],
            ..Default::default()
        }),
        HashSet::from(["source.ts".into()])
    );
    assert_eq!(
        run(QueryOptions {
            extensions: vec!["ts".into()],
            ..video
        })
        .len(),
        3
    );
}

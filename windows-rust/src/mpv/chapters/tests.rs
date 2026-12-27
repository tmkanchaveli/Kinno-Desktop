use super::*;
use Kind::*;

#[test]
fn up_next_follows_outro_and_respects_explicit_or_possible_scenes() {
    assert!(!next_prompt(&[], 60000, 60000, 50000));
    assert!(!next_prompt(&[], 199999, 240000, 200000));
    assert!(next_prompt(&[], 200000, 240000, 200000));
    let end = [interval(Outro, 175000, 239500)];
    assert!(next_prompt(&end, 175000, 240000, 230000));
    assert!(!next_prompt(&end, 175000, 240000, 240000));
    let scene = [
        interval(Outro, 175000, 204000),
        interval(PostCredits, 205000, 235000),
    ];
    assert!(!next_prompt(&scene, 230000, 240000, 220000));
    assert!(next_prompt(&scene, 235000, 240000, 220000));
    assert!(!next_prompt(&scene, 235000, 240000, 239000));
    assert!(next_prompt(&scene[..1], 230000, 240000, 230000));
    assert!(!next_prompt(&scene[..1], 230000, 240000, 120000));
}

fn chapters(rows: &[(u64, &str)]) -> Vec<Chapter> {
    rows.iter()
        .map(|&(start_ms, name)| Chapter {
            start_ms,
            title: Some(name.into()),
        })
        .collect()
}
fn interval(kind: Kind, start_ms: u64, end_ms: u64) -> Interval {
    Interval {
        kind,
        start_ms,
        end_ms,
        provider: "introdb",
    }
}
fn auto() -> Policy {
    Policy {
        auto: [Intro, Recap, Outro, MovieCredits].into(),
        ..Default::default()
    }
}

#[test]
fn chapter_read_normalizes_and_does_not_poll_a_loaded_session() {
    let mut reader = Reader::default();
    let mut count = 0;
    let labels = [
        "  Finale   ",
        "Intro",
        "Negative",
        "Invalid",
        "First",
        "Duplicate",
        "Infinite",
    ];
    let values = ["180.123", "10.5", "-1", "NaN", "0", "0", "inf"];
    let list = reader
        .poll(|s| {
            count += 1;
            if s == "chapter-list/count" {
                return Some(values.len().to_string());
            }
            let parts = s.split('/').collect::<Vec<_>>();
            let i = parts[1].parse::<usize>().unwrap();
            Some(
                if parts[2] == "title" {
                    labels[i]
                } else {
                    values[i]
                }
                .into(),
            )
        })
        .unwrap();
    assert_eq!(
        &*list,
        chapters(&[(0, "First"), (10500, "Intro"), (180123, "Finale")])
    );
    assert_eq!(count, 12);
    reader.checked = None;
    assert!(reader.poll(|_| panic!("unexpected extra read")).is_none());
    for count in ["-1", "999999999", "1", "NaN", ""] {
        assert!(
            Reader::default()
                .poll(|key| {
                    assert_eq!(key, "chapter-list/count");
                    Some(count.into())
                })
                .is_none()
        )
    }
}

#[test]
fn delayed_read_budget_and_no_steady_state_property_work() {
    let mut r = Reader::default();
    let mut count = 0;
    for _ in 0..32 {
        r.checked = None;
        r.poll(|_| {
            count += 1;
            None
        });
        r.poll(|_| panic!("retry without waiting"));
    }
    assert_eq!(count, 9);
}

#[test]
fn chapter_navigation_and_restart_threshold() {
    let rows = chapters(&[(250, "Act I"), (10250, "Act II"), (22500, "Act III")]);
    assert_eq!(index_at(&rows, 249), None);
    assert_eq!(previous(&rows, 249), None);
    assert_eq!(index_at(&rows, 250), Some(0));
    assert_eq!(previous(&rows, 299), Some(250));
    assert_eq!(next(&rows, 250), Some(10250));
    assert_eq!(previous(&rows, 13250), Some(250));
    assert_eq!(previous(&rows, 13251), Some(10250));
    assert_eq!(next(&rows, 22500), None);
    assert_eq!(index_at(&rows, 99999), Some(2));
}

#[test]
fn only_whole_labels_classify_and_explicit_opening_demotes_intro() {
    for (label, kind) in [
        ("OP 2", Intro),
        ("opening credits", Intro),
        ("Opening Theme 13", Intro),
        ("iNtRo", Intro),
        ("ed1", Outro),
        ("ending theme", Outro),
        ("Closing credits", Outro),
        ("End credits", Outro),
        ("Previously on Kinno", Recap),
        ("Previously", Recap),
        ("rEcAp", Recap),
        ("Mid-Credits Scene", PostCredits),
        ("after credits", PostCredits),
    ] {
        assert_eq!(classify(label).unwrap().0, kind)
    }
    for name in [
        "The Opening",
        "Alternate Ending",
        "Introduction",
        "Ed and Martha",
        "Get Ready",
        "Scene 1",
        "Previews",
        "",
    ] {
        assert!(classify(name).is_none())
    }
    let c = chapters(&[
        (0, "Intro"),
        (6000, "OP 2"),
        (16000, "Act 1"),
        (240000, "Ed"),
    ]);
    let list = intervals(&c, 250000, &[], false);
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].start_ms, list[0].end_ms), (6000, 16000));
    assert_eq!(list[1].end_ms, 250000);
    let short = chapters(&[(0, "Intro"), (4999, "Recap"), (245999, "Post-Credits")]);
    assert_eq!(intervals(&short, 600000, &[], false)[0].kind, PostCredits);
    assert!(intervals(&c, 0, &[], false).is_empty());
    assert!(intervals(&c[..1], 5000, &[], false).is_empty());
    assert!(intervals(&chapters(&[(15000, "OP"), (0, "Act")]), 240000, &[], false).is_empty());
}

#[test]
fn song_chapters_need_separators_and_obey_normal_duration_bounds() {
    for (title, kind) in [
        ("Opening 4 - \"Bon Voyage!\" por Bon-Bon Blanco", Intro),
        ("OP: Cruel Angel's Thesis", Intro),
        ("Opening theme 2 | Second Song", Intro),
        ("op3 (First Light)", Intro),
        ("ED1—One Day", Outro),
        ("Ending 13 - \"Dream ship\" por Aiko Ikuta", Outro),
        ("ED \"Another Song\"", Outro),
        ("Ending theme – Final Song", Outro),
    ] {
        let c = chapters(&[(0, "First scene"), (25_000, title)]);
        let rows = intervals(&c, 265_000, &[], false);
        assert_eq!(rows.len(), 1, "{title}");
        assert_eq!((rows[0].kind, rows[0].start_ms), (kind, 25_000));
        assert!(intervals(&c, 265_001, &[], false).is_empty());
    }
    for title in [
        "Opening Night",
        "Ending Of The War",
        "OP:",
        "Opening - ",
        "Edgar",
        "End of credits",
    ] {
        assert!(classify(title).is_none(), "{title}");
    }
}

#[test]
fn ending_song_stops_at_story_even_when_a_later_scene_is_marked() {
    let c = chapters(&[
        (0, "Episode"),
        (120_000, "ED 2 - Song"),
        (180_000, "Epilogue"),
        (205_000, "Post-Credits Scene"),
    ]);
    let rows = intervals(&c, 240_000, &[], false);
    let mut state = SkipState::default();
    let choice = state
        .update(&rows, 130_000, 240_000, &auto(), true)
        .unwrap();
    assert_eq!(choice.target_ms, 180_000);
}

#[test]
fn fifteen_minute_credits_do_not_swallow_a_short_scene_even_with_api_timings() {
    let credits = chapters(&[(0, "Movie"), (5_873_000, "End Credits")]);
    for length in [318_000, 900_000] {
        assert_eq!(
            intervals(&credits, 5_873_000 + length, &[], true)[0].kind,
            Outro
        );
    }
    assert!(intervals(&credits, 6_773_001, &[], true).is_empty());
    let c = chapters(&[
        (0, "Movie"),
        (5_873_000, "End Credits"),
        (6_191_000, "Mid-Credit Scene"),
    ]);
    let api = [interval(MovieCredits, 5_873_000, 6_194_000)];
    for source in [&api[..], &[][..]] {
        let rows = intervals(&c, 6_194_000, source, true);
        let mut state = SkipState::default();
        let choice = state
            .update(&rows, 5_900_000, 6_194_000, &auto(), true)
            .unwrap();
        assert!(choice.automatic && choice.post_credits);
        assert_eq!(choice.target_ms, 6_191_000);
        assert!(
            state
                .update(&rows, 6_191_000, 6_194_000, &auto(), true)
                .is_none()
        );
    }
}

#[test]
fn episode_prefers_local_and_movie_prefers_service_with_scene_protection() {
    let c = chapters(&[(0, "Intro"), (19230, "Story"), (199000, "End Credits")]);
    let api = [
        interval(Intro, 30, 9999),
        interval(Recap, 21000, 24000),
        interval(PostCredits, 222000, 230000),
    ];
    let ep = intervals(&c, 240000, &api, false);
    assert_eq!(ep.len(), 4);
    assert_eq!(ep[0].end_ms, 19230);
    assert_eq!(ep[1].end_ms, 222000);
    assert_eq!(ep[2], api[1]);
    let movie = [interval(MovieCredits, 205000, 235000), api[2]];
    let result = intervals(&c, 240000, &movie, true);
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].end_ms, 222000);
    assert_eq!(intervals(&c, 240000, &[], true).len(), 2);
    let unsafe_credit = [interval(MovieCredits, 223000, 235000), api[2]];
    assert_eq!(intervals(&[], 240000, &unsafe_credit, true), vec![api[2]]);
    assert!(
        intervals(
            &[],
            240000,
            &[
                interval(Recap, 10, 10),
                interval(Intro, 25, 0),
                interval(MovieCredits, 5, u64::MAX)
            ],
            false
        )
        .is_empty()
    );
}

#[test]
fn preference_set_and_explicit_empty_override_the_legacy_fallback() {
    let mut p = Properties::new();
    assert_eq!(Policy::from(&p), Policy::default());
    p.insert("auto_skip_movie_credits".into(), "true".into());
    assert_eq!(Policy::from(&p).auto, BTreeSet::from([MovieCredits]));
    p.insert("auto_skip_post_credits".into(), "true".into());
    for s in ["[]", "broken", r#"["post-credits","preview"]"#] {
        p.insert("auto_skip_segment_types".into(), s.into());
        assert!(Policy::from(&p).auto.is_empty());
    }
    p.insert(
        "auto_skip_segment_types".into(),
        r#"["intro","recap","outro","movie-credits"]"#.into(),
    );
    for key in [
        "skip_intro_enabled",
        "chapter_title_enabled",
        "android_exo_chapters_enabled",
    ] {
        p.insert(key.into(), "false".into());
    }
    let policy = Policy::from(&p);
    assert_eq!(policy.auto, auto().auto);
    assert!(!policy.enabled && !policy.show_chapters && !policy.show_title);
}

#[test]
fn only_commit_success_no_repeat_when_rewinding_or_provider_changes() {
    let mut state = SkipState::new(0);
    let intro = [interval(Intro, 2000, 50000)];
    let run = |s: &mut SkipState, ms, allow| s.update(&intro, ms, 240000, &auto(), allow);
    assert!(run(&mut state, 1999, true).is_none());
    assert!(!run(&mut state, 2000, false).unwrap().automatic);
    let action = run(&mut state, 2000, true).unwrap();
    assert!(action.automatic);
    assert_eq!(run(&mut state, 2000, true), Some(action));
    state.accepted(action);
    assert!(run(&mut state, 2200, true).is_none());
    assert!(run(&mut state, 50000, true).is_none());
    let swapped = [Interval {
        start_ms: 2500,
        provider: "chapters",
        ..intro[0]
    }];
    assert!(
        !state
            .update(&swapped, 2600, 240000, &auto(), true)
            .unwrap()
            .automatic
    );
    state.user_seek(61000, 10000);
    assert!(!run(&mut state, 10000, true).unwrap().automatic);
    state.dismiss();
    assert!(run(&mut state, 11000, true).is_none());
    assert!(run(&mut state, 50000, true).is_none());
    assert!(!run(&mut state, 2000, true).unwrap().automatic);
}

#[test]
fn resume_and_manual_seek_guard_late_provider_delivery() {
    let rows = [interval(Intro, 0, 50000), interval(Outro, 200000, 240000)];
    let mut state = SkipState::new(50000);
    assert!(
        !state
            .update(&rows, 500, 240000, &auto(), true)
            .unwrap()
            .automatic
    );
    assert!(
        state
            .update(&rows, 201000, 240000, &auto(), true)
            .unwrap()
            .automatic
    );
    let mut fresh = SkipState::default();
    fresh.user_seek(3500, 201000);
    for pos in [4000, 209000] {
        assert!(
            !fresh
                .update(&rows, pos, 240000, &auto(), true)
                .unwrap()
                .automatic
        );
    }
    let policy = Policy {
        enabled: false,
        ..auto()
    };
    assert!(fresh.update(&rows, 10, 240000, &policy, true).is_none());
    assert!(fresh.update(&rows, 10, 120999, &auto(), true).is_none());
    assert!(fresh.update(&rows, 10, 121000, &auto(), true).is_some());
}

#[test]
fn retain_manual_prompt_during_source_replacement_without_early_seek() {
    let mut state = SkipState::default();
    let a = [interval(Recap, 0, 15500)];
    let b = [interval(Recap, 4000, 15700)];
    assert!(state.update(&a, 2000, 240000, &auto(), false).is_some());
    let prompt = state.update(&b, 2000, 240000, &auto(), true).unwrap();
    assert!(!prompt.automatic);
    assert_eq!(prompt.target_ms, 15700);
    state.dismiss();
    assert!(state.update(&a, 4300, 240000, &auto(), true).is_none());
    assert!(state.update(&b, 1999, 240000, &auto(), true).is_none());
}

#[test]
fn post_credits_never_auto_skip_or_target_eof() {
    let items = [
        interval(MovieCredits, 150000, 193000),
        interval(PostCredits, 205000, 220000),
        interval(PostCredits, 195000, 198000),
    ];
    let mut state = SkipState::default();
    let choice = state.update(&items, 152000, 240000, &auto(), true).unwrap();
    assert!(choice.post_credits && choice.automatic);
    assert_eq!(choice.target_ms, 195000);
    assert!(
        state
            .update(&items, 195001, 240000, &auto(), true)
            .is_none()
    );
    let choice = state
        .update(&items[..1], 160000, 240000, &auto(), true)
        .unwrap();
    assert!(choice.post_credits);
    let tail = [Interval {
        provider: "animeskip",
        ..interval(Outro, 214000, u64::MAX)
    }];
    assert!(state.update(&tail, 215000, 0, &auto(), true).is_none());
    let end = state.update(&tail, 215000, 240000, &auto(), true).unwrap();
    assert_eq!(end.target_ms, 239999);
    assert!(!end.post_credits);
    assert!(state.update(&tail, 239999, 240000, &auto(), true).is_none());
}

//! Optional read-only smoke test against fixed public catalog resources.
//! Does not open a store, admit an account, use a key or start playback.
use kinno_windows::{
    labels::{GENRES, NETWORKS},
    net,
    tmdb::{Section, starter},
};
use std::sync::atomic::AtomicBool;

#[test]
#[ignore = "live public metadata only"]
fn public_catalogs() {
    let agent = net::client(12);
    let token = AtomicBool::new(true);
    let mut tested = 0;
    for i in 0..NETWORKS.len() {
        let titles = starter::page(&agent, &token, Section::Network(i), 1, true)
            .unwrap()
            .titles;
        assert_eq!(titles.len(), 8);
        assert!(titles.iter().all(|t| t.networks[0] == NETWORKS[i].1));
        tested += titles.len();
    }
    println!("networks={} total={tested}", NETWORKS.len());
    for s in [
        Section::Network(0),
        Section::Shelf(0),
        Section::Shelf(1),
        Section::Shelf(2),
        Section::Genre(0),
    ] {
        let row = starter::page(&agent, &token, s, 1, true).unwrap();
        let first = &row.titles[0];
        let art = net::bytes(&agent, &net::endpoint(&first.art).unwrap(), 10_485_760).unwrap();
        let poster =
            net::bytes(&agent, &net::endpoint(&first.poster).unwrap(), 10_485_760).unwrap();
        assert!(art.len() > 1000 && poster.len() > 1000);
        let t = starter::details(&agent, &first.kind, &first.id).unwrap();
        assert!(
            t.metadata && !t.episodes.is_empty() && t.episodes.iter().all(|e| e.sources.is_empty())
        );
        println!(
            "{s:?} cards={} artwork={} poster={} episodes={}",
            row.titles.len(),
            art.len(),
            poster.len(),
            t.episodes.len()
        );
    }
    for i in 1..GENRES.len() {
        let row = starter::page(&agent, &token, Section::Genre(i), 1, true).unwrap();
        assert!(
            row.titles.iter().any(|t| t.kind == "movie")
                && row.titles.iter().any(|t| t.kind == "series")
        );
        println!("genre {} cards={}", i, row.titles.len())
    }
}

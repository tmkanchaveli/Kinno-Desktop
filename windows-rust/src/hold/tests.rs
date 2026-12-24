use super::*;
use Action::{Consume, Pass, Restore, Start, Tap};
use Input::{Pointer, Space};

const PLAYING: State = State {
    speed: 1.,
    paused: false,
};
const BOOST: State = State {
    speed: 2.,
    paused: false,
};
const POINT: Input = Pointer(100., 50.);

fn begin(hold: &mut Hold, now: Instant, input: Input, current: State) {
    assert_eq!(
        hold.press(now, input, false, current, Settings::default(), false),
        Consume
    );
    assert!(hold.pending() && !hold.active());
    assert_eq!(hold.held_by_space(), input == Space);
    assert_eq!(hold.held_by_pointer(), input != Space);
}

#[test]
fn keyboard_and_pointer_tap_below_threshold_only_once() {
    let mut hold = Hold::default();
    let now = Instant::now();
    for input in [Space, POINT] {
        for paused in [false, true] {
            let before = State { paused, ..PLAYING };
            begin(&mut hold, now, input, before);
            let early = now + DELAY - Duration::from_nanos(1);
            assert_eq!(hold.remaining(now), Some(Duration::from_millis(220)));
            assert_eq!(hold.tick(early), Consume);
            assert_eq!(hold.remaining(early), Some(Duration::from_nanos(1)));
            assert_eq!(hold.release(early, input), Tap);
            assert_eq!(hold.release(early, input), Pass);
            assert_eq!(hold.remaining(now), None);
            assert_eq!(hold.tick(now + DELAY), Pass);
            assert!(!hold.active() && !hold.pending());
        }
    }
}

#[test]
fn threshold_starts_once_and_restores_exact_original_state() {
    let now = Instant::now();
    let boundary = now + DELAY;
    for input in [Space, POINT] {
        for paused in [false, true] {
            for speed in [0.25, 0.777_123_456, 1.0, 1.234_567_89, 2.5, 4.] {
                let mut hold = Hold::default();
                let before = State { speed, paused };
                begin(&mut hold, now, input, before);
                assert_eq!(hold.remaining(boundary), Some(Duration::ZERO));
                assert_eq!(hold.tick(boundary), Start(BOOST));
                assert_eq!(hold.remaining(boundary), None);
                assert!(hold.active() && !hold.pending());
                assert_eq!(hold.tick(boundary + DELAY), Consume);
                assert_eq!(hold.release(boundary + DELAY, input), Restore(before));
                assert_eq!(hold.cancel(), Pass);
                assert!(!hold.held_by_space() && !hold.held_by_pointer());
            }
        }
    }
}

#[test]
fn late_timer_or_inverted_timestamp_never_causes_a_delayed_toggle() {
    let now = Instant::now();
    let press = now + DELAY;
    let mut hold = Hold::default();
    for release in [now, press + DELAY, press + Duration::from_secs(10)] {
        begin(&mut hold, press, Space, PLAYING);
        assert_eq!(hold.tick(now), Consume);
        assert_eq!(hold.release(release, Space), Consume);
        assert_eq!(hold.tick(press + DELAY), Pass);
    }
}

#[test]
fn space_repeat_starts_only_an_existing_hold_once() {
    let mut hold = Hold::default();
    let t = Instant::now();
    let press =
        |h: &mut Hold, repeat| h.press(t, Space, repeat, PLAYING, Settings::default(), false);
    assert_eq!(press(&mut hold, true), Consume);
    assert!(!hold.pending() && !hold.active());
    assert_eq!(press(&mut hold, false), Consume);
    assert_eq!(press(&mut hold, false), Consume);
    assert_eq!(press(&mut hold, true), Start(BOOST));
    for _ in 0..128 {
        assert_eq!(press(&mut hold, true), Consume);
        assert_eq!(hold.tick(t + DELAY), Consume);
    }
    assert_eq!(hold.release(t + DELAY, Space), Restore(PLAYING));
    assert_eq!(press(&mut hold, true), Consume);
    assert_eq!(hold.tick(t + DELAY), Pass);
}

#[test]
fn pointer_slop_is_per_axis_relative_to_original_press_even_after_activation() {
    let mut hold = Hold::default();
    let t = Instant::now();
    for active in [false, true] {
        for (x, y) in [
            (112.01, 50.),
            (87.99, 50.),
            (100., 37.99),
            (100., 62.01),
            (f32::NAN, 50.),
            (100., f32::INFINITY),
        ] {
            begin(&mut hold, t, POINT, PLAYING);
            assert_eq!(hold.moved(112., 38.), Consume);
            assert_eq!(hold.moved(88., 62.), Consume);
            if active {
                assert_eq!(hold.tick(t + DELAY), Start(BOOST));
            }
            assert_eq!(
                hold.moved(x, y),
                if active { Restore(PLAYING) } else { Consume }
            );
            assert!(!hold.held_by_pointer());
            assert_eq!(hold.moved(100., 50.), Pass);
            assert_eq!(hold.tick(t + DELAY), Pass);
            assert_eq!(hold.release(t + DELAY, POINT), Consume);
            assert_eq!(hold.cancel(), Pass);
        }
    }
    begin(&mut hold, t, POINT, PLAYING);
    assert_eq!(hold.release(t, Pointer(88., 62.)), Tap);
    begin(&mut hold, t, POINT, PLAYING);
    assert_eq!(hold.release(t, Pointer(113., 50.)), Consume);
    assert_eq!(
        hold.press(
            t,
            Pointer(f32::INFINITY, 0.),
            false,
            PLAYING,
            Settings::default(),
            false
        ),
        Pass
    );
}

#[test]
fn overlapping_inputs_keep_first_owner_in_either_release_order() {
    let t = Instant::now();
    for (first, second) in [(Space, POINT), (POINT, Space)] {
        for first_up in [false, true] {
            for active in [false, true] {
                let mut hold = Hold::default();
                begin(&mut hold, t, first, PLAYING);
                if active {
                    assert_eq!(hold.tick(t + DELAY), Start(BOOST));
                }
                let current = if active { BOOST } else { PLAYING };
                let end = if active { t + DELAY } else { t };
                assert_eq!(
                    hold.press(end, second, false, current, Settings::default(), false),
                    Consume
                );
                assert_eq!(
                    hold.press(end, second, true, current, Settings::default(), false),
                    Consume
                );
                if !first_up {
                    assert_eq!(hold.release(end, second), Consume);
                    assert_eq!(hold.active(), active);
                }
                let expected = if active { Restore(PLAYING) } else { Tap };
                assert_eq!(hold.release(end, first), expected);
                if first_up {
                    assert_eq!(hold.release(end, second), Consume);
                }
                assert_eq!(hold.tick(end + DELAY), Pass);
                assert_eq!(hold.cancel(), Pass);
            }
        }
    }
}

#[test]
fn lost_focus_or_retired_session_suppresses_late_release_and_allows_fresh_press() {
    let mut hold = Hold::default();
    let now = Instant::now();
    let before = State {
        speed: 1.65,
        paused: true,
    };
    for input in [Space, POINT] {
        for active in [false, true] {
            begin(&mut hold, now, input, before);
            if active {
                assert_eq!(hold.tick(now + DELAY), Start(BOOST));
            }
            assert_eq!(
                hold.cancel(),
                if active { Restore(before) } else { Consume }
            );
            assert_eq!(hold.cancel(), Pass);
            assert_eq!(hold.tick(now + DELAY), Pass);
            assert_eq!(
                hold.press(now, input, true, PLAYING, Settings::default(), false),
                Consume
            );
            assert_eq!(hold.release(now + DELAY, input), Consume);
            begin(&mut hold, now, input, before);
            assert_eq!(hold.cancel(), Consume);
            // No key-up came from the old window. This press belongs to a new session.
            begin(&mut hold, now, input, PLAYING);
            assert_eq!(hold.tick(now + DELAY), Start(BOOST));
            assert_eq!(hold.release(now + DELAY, input), Restore(PLAYING));
        }
    }
}

#[test]
fn blocked_or_equal_speed_leaves_ordinary_handling_untouched() {
    let mut hold = Hold::default();
    let now = Instant::now();
    let config = Settings::default();
    let disabled = Settings {
        enabled: false,
        ..config
    };
    for input in [Space, POINT] {
        for (state, settings, party) in [
            (PLAYING, config, true),
            (PLAYING, disabled, false),
            (BOOST, config, false),
        ] {
            assert_eq!(hold.press(now, input, false, state, settings, party), Pass);
            assert_eq!(hold.tick(now + DELAY), Pass);
            assert_eq!(hold.release(now + DELAY, input), Pass);
        }
    }
    begin(&mut hold, now, Space, PLAYING);
    assert_eq!(
        hold.press(now, Space, true, PLAYING, disabled, false),
        Consume
    );
    assert_eq!(hold.tick(now + DELAY), Pass);
    assert_eq!(hold.release(now + DELAY, Space), Consume);
    begin(&mut hold, now, Space, PLAYING);
    assert_eq!(hold.tick(now + DELAY), Start(BOOST));
    assert_eq!(
        hold.press(now + DELAY, Space, true, BOOST, config, true),
        Restore(PLAYING)
    );
    assert_eq!(hold.release(now + DELAY, Space), Consume);
}

#[test]
fn malformed_input_never_starts_a_hold() {
    let mut hold = Hold::default();
    let now = Instant::now();
    assert_eq!(Settings::parse(None, None), Some(Settings::default()));
    assert_eq!(
        Settings::parse(Some("false"), Some("2.5")),
        Some(Settings {
            enabled: false,
            speed: 2.5
        })
    );
    for valid in [1., 1.125, 1.25, 1.5, 1.75, 2., 2.5, 3., 4.] {
        assert_eq!(
            Settings::parse(Some("true"), Some(&valid.to_string()))
                .unwrap()
                .speed,
            valid
        );
    }
    for bad in ["", "False", "yes", "1", " true", "false "] {
        assert_eq!(Settings::parse(Some(bad), None), None);
    }
    for bad in [
        "", "NaN", "inf", "-inf", "1e999", "0.99999", "4.0001", " 2", "3x", "2,5",
    ] {
        assert_eq!(Settings::parse(None, Some(bad)), None);
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0., -2., 4.1] {
        assert_eq!(
            hold.press(
                now,
                POINT,
                false,
                PLAYING,
                Settings {
                    enabled: true,
                    speed: bad
                },
                false
            ),
            Pass
        );
        assert_eq!(
            hold.press(
                now,
                Space,
                false,
                State {
                    speed: bad,
                    paused: true
                },
                Settings::default(),
                false
            ),
            Pass
        );
    }
    assert_eq!(hold.tick(now + DELAY), Pass);
}

#[test]
fn independent_holds_do_not_accumulate_temporary_rates_or_pause_changes() {
    let mut hold = Hold::default();
    let mut t = Instant::now();
    for i in 0..512 {
        let input = if i % 2 == 0 { Space } else { POINT };
        let before = State {
            speed: 0.5 + (i % 19) as f64 / 31.,
            paused: (i / 2) % 2 == 0,
        };
        let speed = CHOICES[i % CHOICES.len()];
        let settings = Settings {
            enabled: true,
            speed,
        };
        assert_eq!(
            hold.press(t, input, false, before, settings, false),
            Consume
        );
        t += DELAY;
        assert_eq!(
            hold.tick(t),
            Start(State {
                speed,
                paused: false
            })
        );
        assert_eq!(
            hold.press(
                t,
                input,
                true,
                State {
                    speed,
                    paused: false
                },
                settings,
                false
            ),
            Consume
        );
        t += Duration::from_millis(333);
        let restored = match i % 5 {
            0 => hold.cancel(),
            1 if input == POINT => hold.moved(200., 0.),
            _ => hold.release(t, input),
        };
        assert_eq!(restored, Restore(before));
        assert_eq!(hold.tick(t), Pass);
        assert!(!hold.active() && !hold.pending());
        t += Duration::from_millis(1);
    }
}

#[test]
fn player_settings_import_is_per_viewer_and_survives_json_round_trip() {
    use crate::{
        model::Data,
        storage::{Legacy, Properties},
    };
    const FLAG: &str = "hold_to_speed_enabled";
    const RATE: &str = "hold_to_speed_value";
    let player = Properties::from([
        (FLAG.into(), "false".into()),
        (RATE.into(), "3.0".into()),
        (format!("{FLAG}_1"), "false".into()),
        (format!("{RATE}_1"), "1.75".into()),
        (format!("{FLAG}_2"), "true".into()),
        (format!("{RATE}_2"), "2.50".into()),
        (format!("{RATE}_3"), "NaN".into()),
    ]);
    let profiles=Properties::from([("profiles".into(),r#"{"activeProfileIndex":1,"profiles":[{"profile_index":1,"name":"One"},{"profile_index":2,"name":"Two"},{"profile_index":3,"name":"Three"},{"profile_index":4,"name":"Four"}]}"#.into())]);
    let legacy = Legacy::from([
        ("nuvio_player_settings".into(), player),
        ("nuvio_profiles".into(), profiles),
    ]);
    let imported = Data::from_legacy(legacy).unwrap();
    let mut data: Data = serde_json::from_slice(&serde_json::to_vec(&imported).unwrap()).unwrap();
    let value = |data: &Data| {
        let props = &data.active().settings;
        Settings::parse(
            props.get(FLAG).map(String::as_str),
            props.get(RATE).map(String::as_str),
        )
    };
    assert_eq!(
        value(&data),
        Some(Settings {
            enabled: false,
            speed: 1.75
        })
    );
    data.switch(2).unwrap();
    assert_eq!(
        value(&data),
        Some(Settings {
            enabled: true,
            speed: 2.5
        })
    );
    assert_eq!(data.active().settings[RATE], "2.50");
    data.active_mut().settings.remove(RATE);
    assert_eq!(value(&data), Some(Settings::default()));
    data.switch(3).unwrap();
    assert_eq!(value(&data), None);
    assert_eq!(data.active().settings[RATE], "NaN");
    data.switch(4).unwrap();
    assert_eq!(value(&data), Some(Settings::default()));
    data.switch(1).unwrap();
    assert_eq!(
        value(&data),
        Some(Settings {
            enabled: false,
            speed: 1.75
        })
    );
}

#[test]
fn paused_hold_at_normal_rate_plays_until_release_and_rejects_invalid_suffixes() {
    let rate = Settings {
        enabled: true,
        speed: 1.,
    };
    let paused = State {
        speed: 1.,
        paused: true,
    };
    for button in [Space, POINT] {
        let mut hold = Hold::default();
        let now = Instant::now();
        assert_eq!(hold.press(now, button, false, paused, rate, false), Consume);
        assert_eq!(hold.tick(now + DELAY), Start(PLAYING));
        assert_eq!(hold.release(now + DELAY, button), Restore(paused));
        assert_eq!(hold.press(now, button, false, PLAYING, rate, false), Pass);
    }
    for malformed in ["1.25.0", "1.0.0", "NaN", "0.0", "5.0"] {
        assert!(crate::prefs::Key::HoldRate.validate(malformed).is_err());
    }
    assert!(crate::prefs::Key::HoldRate.validate("1.66").is_ok());
}

use std::path::{Path, PathBuf};
use std::process::Command;

fn property_inspector_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(sc_streamdeck::BUNDLE_DIR)
        .join("propertyinspector")
}

fn read(name: &str) -> String {
    let path = property_inspector_dir().join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

/// The controls `tests/pi/globals.js` builds, spelled as `pi.html` must spell them.
const CONTROLS: &[&str] = &[
    r#"id="global-auto-profile" data-global="auto_profile_switch""#,
    r#"id="global-flight-page" data-global="profile_flight_page" data-pages="" data-default="Flight""#,
    r#"id="global-space-page" data-global="profile_space_page" data-pages="Same as pilot seat" data-default="same""#,
    r#"id="global-crew-page" data-global="profile_crew_page" data-pages="Same as pilot seat" data-default="Ship""#,
    r#"id="global-gunner-page" data-global="profile_gunner_page" data-pages="Same as crew seat" data-default="Ship Weapons""#,
    r#"id="global-on-foot-page" data-global="profile_on_foot_page" data-pages="" data-default="On Foot""#,
    r#"id="global-eva-page" data-global="profile_eva_page" data-pages="Same as on foot" data-default="same""#,
    r#"id="global-mining-page" data-global="profile_mining_page" data-pages="" data-default="Mining""#,
    r#"id="global-salvage-page" data-global="profile_salvage_page" data-pages="" data-default="Salvage""#,
    r#"id="global-scanning-page" data-global="profile_scanning_page" data-pages="" data-default="Scanning""#,
    r#"id="global-flight-page-added" hidden"#,
    r#"id="global-space-page-added" hidden"#,
    r#"id="global-crew-page-added" hidden"#,
    r#"id="global-gunner-page-added" hidden"#,
    r#"id="global-on-foot-page-added" hidden"#,
    r#"id="global-eva-page-added" hidden"#,
    r#"id="global-mining-page-added" hidden"#,
    r#"id="global-salvage-page-added" hidden"#,
    r#"id="global-scanning-page-added" hidden"#,
    r#"<div data-show-when="nav_kind=">"#,
    r#"id="nav-page-hint" hidden"#,
    r#"id="nav-kind" data-setting="nav_kind""#,
    r#"id="nav-page" data-setting="nav_page""#,
    r#"id="global-submodes-crew" data-global="profile_submodes_from_crew" data-type="bool""#,
    r#"id="global-switch-delay" data-global="profile_switch_delay" data-type="number" min="0" max="5" step="0.1""#,
    r#"id="global-altitude-delay" data-global="profile_altitude_delay" data-type="number" min="0" max="10" step="0.1""#,
    r#"id="global-manual" data-global="profile_manual""#,
    r#"id="global-manual-return-row" data-global-show-when="profile_manual=return""#,
    r#"id="global-manual-return" data-global="profile_manual_return" data-type="number" min="5" max="600" step="1""#,
    r#"id="global-decks" data-global="profile_decks_off" data-type="decks""#,
    r#"id="global-profiles-reset""#,
    r##"id="global-theme-accent" data-global="theme_accent" value="#3d9df2""##,
    r##"id="global-theme-mode" data-global="theme_mode" value="#9b7cf2""##,
    r##"id="global-theme-danger" data-global="theme_danger" value="#ff4136""##,
    r##"id="global-theme-caution" data-global="theme_caution" value="#d9a441""##,
    r##"id="global-theme-active" data-global="theme_active" value="#ffd01c""##,
    r##"id="global-theme-ready" data-global="theme_ready" value="#4cd96a""##,
    r##"id="global-theme-charge" data-global="theme_charge" value="#2fc4a8""##,
    r##"id="global-theme-label" data-global="theme_label" value="#8fb3d9""##,
    r##"id="global-theme-value" data-global="theme_value" value="#eaf4ff""##,
    r##"id="global-theme-track" data-global="theme_track" value="#16263a""##,
    r##"id="global-theme-face" data-global="theme_face" value="#0a1220""##,
    r##"id="global-theme-absent" data-global="theme_absent" value="#4f6378""##,
    r#"id="global-theme-reset""#,
    r#"id="global-remote" data-global="remote_enabled" data-type="bool""#,
    r#"id="global-remote-setup" data-global-show-when="remote_enabled=true" hidden"#,
    r#"id="global-host" data-global="host" data-type="host""#,
    r#"id="global-host-error""#,
    r#"id="global-port" data-global="port" data-type="number" min="1" max="65535" step="1" data-whole data-default="2942""#,
    r#"id="global-passphrase-from-game-remote" data-remote-only hidden"#,
    r#"id="global-profile-on-launch-remote" data-remote-only hidden"#,
];

#[test]
fn the_globals_harness_models_controls_that_exist() {
    let html = read("pi.html");
    for control in CONTROLS {
        assert!(
            html.contains(control),
            "tests/pi/globals.js builds `{control}`, which pi.html does not spell that way"
        );
    }
}

/// The fixed `<select>`s `tests/pi/globals.js` builds, with the option values it gives each.
const OPTIONS: &[(&str, &[&str])] = &[
    ("global-auto-profile", &["true", "false"]),
    ("global-submodes-crew", &["true", "false"]),
    ("global-manual", &["stay", "return", "hold"]),
];

#[test]
fn the_globals_harness_models_options_that_exist() {
    let html = read("pi.html");
    for (id, values) in OPTIONS {
        let start = html
            .find(&format!(r#"<select id="{id}""#))
            .unwrap_or_else(|| panic!("pi.html has no <select id=\"{id}\">"));
        let end = start
            + html[start..]
                .find("</select>")
                .unwrap_or_else(|| panic!("#{id} is not closed"));
        let found: Vec<&str> = html[start..end]
            .split(r#"<option value=""#)
            .skip(1)
            .filter_map(|option| option.split('"').next())
            .collect();
        assert_eq!(
            &found, values,
            "tests/pi/globals.js gives #{id} options that pi.html does not"
        );
    }
}

/// A list of hosts `tests/pi/globals.js` spells in JSON.
fn harness_hosts(name: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pi/globals.js");
    let js = std::fs::read_to_string(&path).expect("tests/pi/globals.js reads");
    let (_, rest) = js
        .split_once(&format!("const {name} = "))
        .unwrap_or_else(|| panic!("globals.js has no {name}"));
    let (list, _) = rest.split_once(';').expect("the list ends");
    serde_json::from_str(list).unwrap_or_else(|error| panic!("{name} is not JSON: {error}"))
}

#[test]
fn the_plugin_takes_the_hosts_the_inspector_takes() {
    for (name, good) in [("GOOD_HOSTS", true), ("BAD_HOSTS", false)] {
        for host in harness_hosts(name) {
            let saved = serde_json::json!({ "remote_enabled": true, "host": host });
            let (_, complaints) = sc_streamdeck::settings::GlobalSettings::parse(&saved);
            assert_eq!(complaints.is_empty(), good, "{host}: {complaints:?}");
        }
    }
}

#[test]
fn every_shortcut_field_says_when_it_cannot_reach_the_game() {
    const HINT: &str = "<p class=\"hint\" data-remote-only hidden>Not available while the game is \
                        on another computer. Use a game action instead.</p>";
    let html = read("pi.html");
    let mut fields = 0;
    for (setting, condition) in [
        ("press_keys", "press_kind=keys"),
        ("turn_right_keys", "turn_kind=keys"),
        ("turn_left_keys", "turn_kind=keys"),
    ] {
        let open = format!("<div data-show-when=\"{condition}\">{HINT}</div>");
        for (at, _) in html.match_indices(&format!("data-setting=\"{setting}\"")) {
            fields += 1;
            let after: Vec<&str> = html[at..].lines().skip(1).take(2).map(str::trim).collect();
            assert_eq!(after, ["</div>", open.as_str()], "{setting} at byte {at}");
        }
    }
    assert_eq!(fields, 10);
}

#[test]
fn the_profiles_panel_behaves() {
    let Ok(probe) = Command::new("node").arg("--version").output() else {
        eprintln!("SKIPPED: `node` is not on PATH, so tests/pi/globals.js did not run");
        return;
    };
    assert!(probe.status.success(), "`node --version` failed");

    let output = Command::new("node")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pi/globals.js"))
        .arg(property_inspector_dir())
        .output()
        .expect("running the Profiles panel harness");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the Profiles panel harness failed:\n{stdout}\n{stderr}"
    );
    print!("{stdout}");
}

#[test]
fn a_hidden_global_row_is_not_displayed() {
    assert!(
        read("pi.html").contains("[data-global-show-when][hidden] { display: none; }"),
        "`.row` sets `display`, which overrides the `hidden` attribute"
    );
}

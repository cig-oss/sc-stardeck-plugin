#![cfg(target_os = "linux")]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{
    game_faces, is_set_image, is_switch_to_profile, log_line, shows_game_face, FakeApp, GameFace,
    Setup, DEVICE_A, DEVICE_TYPE_PLUS, GAUGE, PATIENCE, STATUS,
};
use sc_streamdeck::keys::{ENCODER_INSTRUMENTS, ENCODER_SHIP, PAGE_NAV};
use sc_streamdeck::profiles::page_target;
use sc_telemetry_mock::{sample_frames, MockServer};
use sd_protocol::DeviceType;
use serde_json::{json, Value};

const KEY: &str = "CONTEXT000000000000000000000001";
const OTHER: &str = "CONTEXT000000000000000000000002";

const LOCAL_WORDS: &str = "local-words-here";
const REMOTE_WORDS: &str = "remote-words-here";

const NOWHERE: u16 = 1;

fn local(port: u16) -> Value {
    json!({
        "host": "127.0.0.1",
        "port": port,
        "log_level": "debug",
        "auto_profile_switch": true,
        "passphrase_from_game": false,
    })
}

/// Linux connects `0.0.0.0` to loopback, and the settings do not count it as loopback.
fn remote(port: u16) -> Value {
    let mut global = local(port);
    global["host"] = json!("0.0.0.0");
    global["remote_enabled"] = json!(true);
    global
}

fn with(mut global: Value, name: &str, value: Value) -> Value {
    global[name] = value;
    global
}

fn reading_the_profile(global: Value) -> Value {
    with(
        with(global, "passphrase_from_game", json!(true)),
        "passphrase",
        json!(REMOTE_WORDS),
    )
}

async fn game() -> MockServer {
    MockServer::builder()
        .actions([("v_lights", "lights_controller")])
        .frames(sample_frames(1))
        .start()
        .await
}

async fn guarded_game(passphrase: &str) -> MockServer {
    MockServer::builder()
        .actions([("v_lights", "lights_controller")])
        .frames(sample_frames(1))
        .passphrase(passphrase)
        .start()
        .await
}

struct GameRoot(PathBuf);

impl GameRoot {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("stardeck-remote-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let profile = Self::profile_dir(&dir);
        fs::create_dir_all(&profile).expect("create the fake profile folder");
        fs::write(
            profile.join("attributes.xml"),
            format!(
                "<Attributes Version=\"35\">\n <Attr name=\"GameTelemetryPassphrase\" value=\"{LOCAL_WORDS}\"/>\n</Attributes>\n"
            ),
        )
        .expect("write the fake profile");
        Self(dir)
    }

    fn profile_dir(dir: &Path) -> PathBuf {
        dir.join("USER/Client/0/Profiles/default")
    }

    fn setup(&self) -> Setup {
        Setup {
            game_root: Some(self.0.clone()),
            ..Setup::default()
        }
    }
}

impl Drop for GameRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn logs(app: &mut FakeApp, text: &str) {
    app.wait_for(|command| log_line(command).is_some_and(|line| line.contains(text)))
        .await;
}

async fn connects_to(app: &mut FakeApp, game: &MockServer) {
    logs(
        app,
        &format!("connected to the game at 0.0.0.0:{}", game.addr().port()),
    )
    .await;
}

async fn connects_locally(app: &mut FakeApp, game: &MockServer) {
    logs(app, &format!("connected to the game at {}", game.addr())).await;
}

fn profile_switches(commands: &[Value]) -> Vec<&Value> {
    commands
        .iter()
        .filter(|command| command["event"] == "switchToProfile")
        .collect()
}

fn on_flight() -> Value {
    let (profile, page) =
        page_target(DeviceType(DEVICE_TYPE_PLUS), "Flight").expect("the + has a Flight page");
    json!({ "sd_profile": profile, "sd_page": page })
}

async fn open_the_deck(app: &mut FakeApp) {
    app.will_appear(STATUS, KEY, on_flight()).await;
    let page_key = with(on_flight(), "nav_page", json!(2));
    app.will_appear(PAGE_NAV, OTHER, page_key.clone()).await;
    app.key_down(PAGE_NAV, OTHER, page_key.clone()).await;
    app.key_up(PAGE_NAV, OTHER, page_key).await;
    app.wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
}

#[tokio::test]
async fn a_remote_game_gets_only_the_typed_passphrase() {
    let root = GameRoot::new("typed");
    let game = guarded_game(REMOTE_WORDS).await;
    let mut app = FakeApp::start_with(&[], root.setup()).await;
    app.send_global_settings_json(reading_the_profile(remote(game.addr().port())))
        .await;
    let early = app.collect_quietly().await;
    assert!(!early
        .iter()
        .filter_map(log_line)
        .any(|line| line.contains("game profile")));

    app.will_appear(STATUS, KEY, json!({})).await;
    connects_to(&mut app, &game).await;
    app.collect_quietly().await;
    assert_eq!(game.counters().rejected_calls, 0);
    assert_eq!(game.counters().list_actions_calls.len(), 1);

    app.shutdown().await;
}

#[tokio::test]
async fn turning_remote_on_drops_the_passphrase_read_from_the_profile() {
    let root = GameRoot::new("on");
    let here = guarded_game(LOCAL_WORDS).await;
    let there = guarded_game(REMOTE_WORDS).await;
    let mut app = FakeApp::start_with(&[], root.setup()).await;
    app.send_global_settings_json(reading_the_profile(local(here.addr().port())))
        .await;
    logs(&mut app, "passphrase read from the game profile").await;
    app.will_appear(STATUS, KEY, json!({})).await;
    connects_locally(&mut app, &here).await;

    app.send_global_settings_json(reading_the_profile(remote(there.addr().port())))
        .await;
    connects_to(&mut app, &there).await;
    app.collect_quietly().await;

    assert_eq!(there.counters().rejected_calls, 0);
    assert_eq!(there.counters().list_actions_calls.len(), 1);
    assert_eq!(here.counters().rejected_calls, 0);
    assert_eq!(here.counters().list_actions_calls.len(), 1);

    app.shutdown().await;
}

#[tokio::test]
async fn turning_remote_off_reads_the_profile_again() {
    let root = GameRoot::new("off");
    let here = guarded_game(LOCAL_WORDS).await;
    let there = guarded_game(REMOTE_WORDS).await;
    let mut app = FakeApp::start_with(&[], root.setup()).await;
    app.send_global_settings_json(reading_the_profile(remote(there.addr().port())))
        .await;
    app.will_appear(STATUS, KEY, json!({})).await;
    connects_to(&mut app, &there).await;
    app.application_did_launch("StarCitizen.exe").await;
    app.application_did_terminate("StarCitizen.exe").await;

    app.send_global_settings_json(reading_the_profile(local(here.addr().port())))
        .await;
    connects_locally(&mut app, &here).await;
    app.collect_quietly().await;

    assert_eq!(here.counters().rejected_calls, 0);
    assert_eq!(here.counters().list_actions_calls.len(), 1);
    assert_eq!(there.counters().rejected_calls, 0);
    assert_eq!(there.counters().list_actions_calls.len(), 1);

    app.shutdown().await;
}

#[tokio::test]
async fn a_shortcut_and_a_launch_work_as_before_for_a_local_game() {
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send_global_settings_json(with(local(NOWHERE), "installed_decks", json!([DEVICE_A])))
        .await;
    app.application_did_launch("StarCitizen.exe").await;
    app.wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;

    let gauge = with(
        with(on_flight(), "field_id", json!("alt")),
        "press_keys",
        json!("F5"),
    );
    app.will_appear(GAUGE, KEY, gauge.clone()).await;
    app.collect_quietly().await;
    app.key_down(GAUGE, KEY, gauge).await;
    let pressed = app.collect_quietly().await;
    assert!(
        pressed
            .iter()
            .filter_map(log_line)
            .any(|line| line.contains("shortcuts are only sent on Windows")),
        "the press never reached the keyboard: {pressed:?}"
    );
    assert!(!pressed.iter().any(shows_inop));

    app.application_did_terminate("StarCitizen.exe").await;
    let seen = app.collect_quietly().await;
    let released = profile_switches(&seen);
    assert_eq!(released.len(), 1, "{released:?}");
    assert_eq!(released[0]["payload"], json!({}));

    app.shutdown().await;
}

fn shows_inop(command: &Value) -> bool {
    let inop = sc_streamdeck::render::inop::image().expect("the INOP face renders");
    let inop = serde_json::to_value(&inop).expect("an image serialises");
    is_set_image(command, KEY) && command["payload"]["image"] == inop
}

#[tokio::test]
async fn a_local_start_does_nothing_for_a_remote_game() {
    let starting = game_faces(GameFace::Starting, false);
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send_global_settings_json(with(remote(NOWHERE), "installed_decks", json!([DEVICE_A])))
        .await;
    app.will_appear(STATUS, KEY, json!({})).await;
    app.collect_quietly().await;

    app.application_did_launch("StarCitizen.exe").await;
    let seen = app.collect_for(Duration::from_millis(1200)).await;
    assert!(profile_switches(&seen).is_empty());
    assert!(!seen
        .iter()
        .any(|command| shows_game_face(command, KEY, &starting)));
    app.shutdown().await;
}

#[tokio::test]
async fn a_local_start_does_not_redial_a_remote_game_that_refused() {
    let game = guarded_game(REMOTE_WORDS).await;
    let mut app = FakeApp::start().await;
    app.send_global_settings_json(with(
        remote(game.addr().port()),
        "passphrase",
        json!("wrong-words-here"),
    ))
    .await;
    app.will_appear(STATUS, KEY, json!({})).await;
    app.wait_for(|command| {
        log_line(command).is_some_and(|line| line.contains(sc_telemetry_client::PASSPHRASE_HINT))
    })
    .await;

    app.application_did_launch("StarCitizen.exe").await;
    app.collect_for(Duration::from_millis(1500)).await;
    assert_eq!(game.counters().rejected_calls, 1);

    app.shutdown().await;
}

#[tokio::test]
async fn a_press_reconnects_after_the_passphrase_is_corrected_on_the_game_pc() {
    let game = guarded_game("wrong-words-here").await;
    let mut app = FakeApp::start().await;
    app.send_global_settings_json(with(
        remote(game.addr().port()),
        "passphrase",
        json!(REMOTE_WORDS),
    ))
    .await;
    app.will_appear(STATUS, KEY, json!({})).await;
    logs(&mut app, sc_telemetry_client::PASSPHRASE_HINT).await;

    game.reconfigure(|behaviour| behaviour.passphrase = Some(REMOTE_WORDS.into()));
    app.collect_for(Duration::from_millis(1500)).await;
    assert_eq!(game.counters().rejected_calls, 1, "it retried by itself");

    app.key_down(STATUS, KEY, json!({})).await;
    connects_to(&mut app, &game).await;
    assert_eq!(game.counters().rejected_calls, 1);

    app.shutdown().await;
}

#[tokio::test]
async fn turning_remote_on_ends_the_starting_face() {
    let starting = game_faces(GameFace::Starting, false);
    let offline = game_faces(GameFace::Offline, false);
    let mut app = FakeApp::start().await;
    app.send_global_settings_json(local(NOWHERE)).await;
    app.will_appear(STATUS, KEY, json!({})).await;
    app.collect_quietly().await;
    app.application_did_launch("StarCitizen.exe").await;
    app.wait_for(|command| shows_game_face(command, KEY, &starting))
        .await;

    app.send_global_settings_json(remote(NOWHERE)).await;
    app.wait_for(|command| shows_game_face(command, KEY, &offline))
        .await;
    let after = app.collect_for(Duration::from_millis(800)).await;
    assert!(!after
        .iter()
        .any(|command| shows_game_face(command, KEY, &starting)));

    app.shutdown().await;
}

#[tokio::test]
async fn a_local_exit_returns_no_deck_from_a_remote_game() {
    let game = game().await;
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send_global_settings_json(remote(game.addr().port()))
        .await;
    open_the_deck(&mut app).await;
    app.application_did_launch("StarCitizen.exe").await;
    app.collect_quietly().await;

    app.application_did_terminate("StarCitizen.exe").await;
    let seen = app.collect_quietly().await;
    assert!(profile_switches(&seen).is_empty(), "{seen:?}");

    app.shutdown().await;
}

#[tokio::test]
async fn the_inspector_hears_when_the_game_is_remote() {
    let mut app = FakeApp::start().await;
    app.send_global_settings_json(local(NOWHERE)).await;
    app.send(json!({
        "event": "propertyInspectorDidAppear",
        "action": STATUS,
        "context": OTHER,
        "device": DEVICE_A,
    }))
    .await;
    for (settings, expected) in [
        (None, false),
        (Some(remote(NOWHERE)), true),
        (Some(local(NOWHERE)), false),
    ] {
        if let Some(settings) = settings {
            app.send_global_settings_json(settings).await;
        }
        let push = app
            .wait_for(|command| command["event"] == "sendToPropertyInspector")
            .await;
        assert_eq!(push["payload"]["remote"], json!(expected));
        app.collect_quietly().await;
    }

    app.shutdown().await;
}

const DIAL: &str = "encoder-0";

async fn play_remotely(app: &mut FakeApp, game: &MockServer) {
    app.send_global_settings_json(remote(game.addr().port()))
        .await;
    app.will_appear(STATUS, OTHER, json!({})).await;
    connects_to(app, game).await;
}

fn answers(commands: &[Value]) -> Vec<&str> {
    commands
        .iter()
        .filter_map(|command| command["event"].as_str())
        .filter(|event| matches!(*event, "showOk" | "showAlert"))
        .collect()
}

fn tried_the_keyboard(commands: &[Value]) -> bool {
    commands
        .iter()
        .filter_map(log_line)
        .any(|line| line.contains("the keyboard shortcut on"))
}

#[tokio::test]
async fn a_shortcut_key_shows_inop_and_sends_nothing_while_remote() {
    let game = game().await;
    let mut app = FakeApp::start().await;
    play_remotely(&mut app, &game).await;
    let gauge = json!({ "field_id": "alt", "press_keys": "F5", "press_effect": "check" });
    app.will_appear(GAUGE, KEY, gauge.clone()).await;
    app.collect_quietly().await;

    app.key_down(GAUGE, KEY, gauge.clone()).await;
    app.key_up(GAUGE, KEY, gauge).await;
    let seen = app.collect_for(Duration::from_millis(1000)).await;

    assert!(seen.iter().any(shows_inop));
    assert!(answers(&seen).is_empty(), "{:?}", answers(&seen));
    assert!(!tried_the_keyboard(&seen));
    assert!(game.counters().trigger_calls.is_empty());

    app.shutdown().await;
}

#[tokio::test]
async fn a_shortcut_push_alerts_and_a_shortcut_turn_is_silent_while_remote() {
    let game = game().await;
    let mut app = FakeApp::start().await;
    play_remotely(&mut app, &game).await;
    for action in [ENCODER_INSTRUMENTS, ENCODER_SHIP] {
        app.encoder_will_appear(
            action,
            DIAL,
            json!({
                "press_keys": "F5",
                "turn_kind": "keys",
                "turn_right_keys": "F6",
                "turn_left_keys": "F7",
            }),
        )
        .await;
        app.collect_quietly().await;

        app.dial_down(action, DIAL).await;
        app.dial_up(action, DIAL).await;
        let pushed = app.collect_quietly().await;
        assert_eq!(answers(&pushed), ["showAlert"], "{action}");
        assert!(!tried_the_keyboard(&pushed), "{action}");

        app.dial_rotate(action, DIAL, 2).await;
        app.dial_rotate(action, DIAL, -1).await;
        let turned = app.collect_quietly().await;
        assert!(answers(&turned).is_empty(), "{action}");
        assert!(!tried_the_keyboard(&turned), "{action}");
        let blocked = turned
            .iter()
            .filter_map(log_line)
            .filter(|line| line.starts_with("DEBUG") && line.contains("blocked"));
        assert_eq!(blocked.count(), 3, "{action}: one per detent");
        app.will_disappear(action, DIAL).await;
    }
    assert!(game.counters().trigger_calls.is_empty());

    app.shutdown().await;
}

#[tokio::test]
async fn a_game_action_still_reaches_a_remote_game() {
    let game = game().await;
    let mut app = FakeApp::start().await;
    play_remotely(&mut app, &game).await;
    let gauge = json!({
        "field_id": "alt",
        "press_kind": "game",
        "press_action": "v_lights",
        "press_keys": "F5",
    });
    app.will_appear(GAUGE, KEY, gauge.clone()).await;
    app.encoder_will_appear(
        ENCODER_INSTRUMENTS,
        DIAL,
        json!({
            "press_kind": "game",
            "press_action": "v_toggle_landing_system",
            "turn_kind": "game",
            "turn_right_action": "v_power_toggle_shields",
        }),
    )
    .await;
    app.collect_quietly().await;

    app.key_down(GAUGE, KEY, gauge.clone()).await;
    app.key_up(GAUGE, KEY, gauge).await;
    game.wait_for_trigger_calls(1, PATIENCE).await;
    app.dial_down(ENCODER_INSTRUMENTS, DIAL).await;
    app.dial_up(ENCODER_INSTRUMENTS, DIAL).await;
    game.wait_for_trigger_calls(2, PATIENCE).await;
    app.dial_rotate(ENCODER_INSTRUMENTS, DIAL, 1).await;
    game.wait_for_trigger_calls(3, PATIENCE).await;
    app.collect_quietly().await;

    assert_eq!(
        game.counters().trigger_calls,
        [
            "v_lights",
            "v_toggle_landing_system",
            "v_power_toggle_shields"
        ]
    );

    app.shutdown().await;
}

#[tokio::test]
async fn demo_mode_presses_do_not_change_while_remote() {
    let gauge = json!({ "field_id": "alt", "press_keys": "F5", "press_effect": "check" });
    let dial = json!({ "press_keys": "F5", "turn_kind": "keys", "turn_right_keys": "F6" });
    for global in [local(NOWHERE), remote(NOWHERE)] {
        let mut app = FakeApp::start().await;
        app.send_global_settings_json(with(global, "demo_mode", json!("data")))
            .await;
        app.will_appear(GAUGE, KEY, gauge.clone()).await;
        app.encoder_will_appear(ENCODER_INSTRUMENTS, DIAL, dial.clone())
            .await;
        app.collect_quietly().await;

        app.key_down(GAUGE, KEY, gauge.clone()).await;
        app.key_up(GAUGE, KEY, gauge.clone()).await;
        let pressed = app.collect_quietly().await;
        assert_eq!(answers(&pressed), ["showOk"]);
        assert!(!pressed.iter().any(shows_inop));

        app.dial_down(ENCODER_INSTRUMENTS, DIAL).await;
        app.dial_up(ENCODER_INSTRUMENTS, DIAL).await;
        assert_eq!(answers(&app.collect_quietly().await), ["showOk"]);

        app.dial_rotate(ENCODER_INSTRUMENTS, DIAL, 1).await;
        assert!(answers(&app.collect_quietly().await).is_empty());

        app.shutdown().await;
    }
}

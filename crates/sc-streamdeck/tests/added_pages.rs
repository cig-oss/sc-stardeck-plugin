//! Page tabs, learned pages and auto switch on pages that the player added.

mod common;

use std::time::Duration;

use common::{
    image_of, is_set_image, is_switch_to_profile, log_line, FakeApp, FakeDeck, FakeKey, DEVICE_A,
    DEVICE_B, DEVICE_TYPE_PLUS, ENCODER_MASTER_MODE, STATUS,
};
use sc_streamdeck::keys::{page_nav, KeyInstance, PAGE_NAV};
use sc_streamdeck::profiles::{manifest_name, PageView};
use sc_streamdeck::tick::{FlashPhase, RenderContext};
use sc_telemetry_mock::MockServer;
use sc_telemetry_proto::v1::{
    ActorCrewRole, ActorFrame, ActorLocomotionState, ActorState, TelemetryStreamResponse,
};
use sd_protocol::{ImageSource, Outbound};
use serde_json::{json, Value};

const DEVICE_TYPE_GALLEON: u32 = 12;
const DEVICE_TYPE_VIRTUAL: u32 = 11;

const TAB: &str = "TAB";
const MISSING: &str = "MISSING";
const COPIED: &str = "COPIED";
const INSPECTOR: &str = "INSPECTOR";

/// Longer than a page tracker runs.
const TRACKED: Duration = Duration::from_millis(2200);

fn plus(device: &str) -> FakeDeck {
    FakeDeck::new(device, DEVICE_TYPE_PLUS, (4, 2))
}

/// A page key on the deck's first page that opens zero-based `page`.
fn add_tab(deck: &mut FakeDeck, context: &str, page: usize) {
    let settings = json!({
        "sd_profile": deck.profile,
        "sd_page": 0,
        "nav_page": page + 1,
    });
    deck.pages[0].push(FakeKey::new(PAGE_NAV, context, settings));
}

/// A page key copied from the first page, so it still names that page.
fn copied_key(deck: &FakeDeck) -> FakeKey {
    FakeKey::new(
        PAGE_NAV,
        COPIED,
        json!({
            "sd_profile": deck.profile,
            "sd_page": 0,
            "nav_page": 1,
            "nav_also": "2,3",
            "nav_label": "MINE",
        }),
    )
}

/// A + with one added page, a tab for it, and a tab for the page after it.
fn plus_with_an_added_page() -> FakeDeck {
    let mut deck = plus(DEVICE_A);
    let added = deck.official();
    deck.pages.push(vec![copied_key(&deck)]);
    add_tab(&mut deck, TAB, added);
    add_tab(&mut deck, MISSING, added + 1);
    deck
}

async fn offline_app(deck: &mut FakeDeck) -> FakeApp {
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send_global_settings_json(settings("127.0.0.1:1", false))
        .await;
    app.turn(deck, Some(0)).await;
    app.play(&mut [deck], common::QUIET).await;
    app
}

fn settings(addr: &str, auto_profile_switch: bool) -> Value {
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    json!({
        "host": host,
        "port": port.parse::<u16>().expect("a port number"),
        "log_level": "debug",
        "auto_profile_switch": auto_profile_switch,
        "passphrase_from_game": false,
    })
}

fn pages_asked(commands: &[Value], device: &str) -> Vec<u64> {
    commands
        .iter()
        .filter(|command| is_switch_to_profile(command, device))
        .filter_map(|command| command["payload"]["page"].as_u64())
        .collect()
}

fn asked(count: usize) -> impl Fn(&[Value]) -> bool {
    move |seen| pages_asked(seen, DEVICE_A).len() >= count
}

fn wrote(count: usize) -> impl Fn(&[Value]) -> bool {
    move |seen| writes(seen).len() >= count
}

async fn press_and_land(app: &mut FakeApp, deck: &mut FakeDeck, context: &str) -> Vec<Value> {
    app.press(deck, context).await;
    let mut seen = app.play_until(&mut [deck], asked(1)).await;
    seen.extend(app.play(&mut [deck], TRACKED).await);
    seen
}

/// Presses `context` and turns `deck` to `page` in answer to the switch.
async fn press_and_turn(app: &mut FakeApp, deck: &mut FakeDeck, context: &str, page: usize) {
    app.press(deck, context).await;
    let switch = app
        .wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
    assert_eq!(switch["payload"]["page"], index(page));
    app.turn(deck, Some(page)).await;
}

fn index(page: usize) -> u64 {
    u64::try_from(page).expect("a page index")
}

fn writes(commands: &[Value]) -> Vec<(&str, &Value)> {
    commands
        .iter()
        .filter(|command| command["event"] == "setSettings")
        .map(|command| {
            (
                command["context"].as_str().expect("a context"),
                &command["payload"],
            )
        })
        .collect()
}

fn keys_showing_inop(commands: &[Value]) -> Vec<&str> {
    let Some(ImageSource::Base64(inop)) = sc_streamdeck::render::inop::image() else {
        panic!("the INOP face is a data URI");
    };
    commands
        .iter()
        .filter(|command| command["event"] == "setImage" && command["payload"]["image"] == inop)
        .map(|command| command["context"].as_str().expect("a context"))
        .collect()
}

/// The picture of the page key `context` while the deck shows `current`.
fn tab_image(deck: &FakeDeck, context: &str, current: usize) -> String {
    let key = deck.key(context);
    let view = PageView {
        profile: deck.profile,
        current: Some(u8::try_from(current).expect("a page index")),
        names: deck.names,
    };
    let ctx = RenderContext {
        frame: None,
        phase: FlashPhase::at(0),
        stale: false,
        live: false,
        dead: false,
        tick: 0,
        must_draw: false,
    };
    let instance = KeyInstance::new(&key.action, DEVICE_A, key.settings.clone());
    let update =
        page_nav::render(context, &instance, &ctx, Some(&view), |_| false).expect("a page key");
    match update.commands.as_slice() {
        [Outbound::SetImage { payload, .. }] => match &payload.image {
            ImageSource::Base64(uri) => uri.clone(),
            other => panic!("a page key sends a data URI, got {other:?}"),
        },
        other => panic!("a page key paints with one image, got {other:?}"),
    }
}

fn last_image<'a>(commands: &'a [Value], context: &str) -> Option<&'a str> {
    commands
        .iter()
        .rev()
        .find(|command| is_set_image(command, context) && command["payload"]["image"].is_string())
        .map(image_of)
}

#[track_caller]
fn assert_tab(commands: &[Value], deck: &FakeDeck, context: &str, current: usize) {
    let expected = tab_image(deck, context, current);
    assert!(
        last_image(commands, context) == Some(expected.as_str()),
        "{context} does not show page index {current} as current"
    );
}

#[tokio::test]
async fn a_tab_opens_an_added_page_and_lights_only_while_it_shows() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    let tab = json!({ "sd_profile": deck.profile, "sd_page": added, "nav_page": added + 1 });
    deck.pages[added].push(FakeKey::new(PAGE_NAV, "ON-ADDED", tab));
    let home = json!({ "sd_profile": deck.profile, "sd_page": added, "nav_page": 1 });
    deck.pages[added].push(FakeKey::new(PAGE_NAV, "HOME", home));
    let mut app = offline_app(&mut deck).await;

    let seen = press_and_land(&mut app, &mut deck, TAB).await;
    assert_eq!(pages_asked(&seen, DEVICE_A), [index(added)]);
    assert_eq!(deck.showing, Some(added));
    assert_tab(&seen, &deck, "ON-ADDED", added);

    let seen = press_and_land(&mut app, &mut deck, "HOME").await;
    assert_eq!(deck.showing, Some(0));
    assert_tab(&seen, &deck, TAB, 0);
    app.shutdown().await;
}

#[tokio::test]
async fn a_missing_page_shows_inop_on_the_pressed_key_only_and_logs_once() {
    let mut deck = plus_with_an_added_page();
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, MISSING).await;
    let seen = app
        .play_until(&mut [&mut deck], |seen| !keys_showing_inop(seen).is_empty())
        .await;

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(deck.official() + 1)]);
    let inop = keys_showing_inop(&seen);
    assert!(!inop.is_empty(), "the pressed key never showed INOP");
    assert!(inop.iter().all(|context| *context == MISSING), "{inop:?}");
    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    let logged = seen
        .iter()
        .filter_map(log_line)
        .filter(|line| line.contains("has no page"))
        .count();
    assert_eq!(logged, 1);
    app.shutdown().await;
}

#[tokio::test]
async fn a_missing_page_leaves_the_tabs_as_they_were() {
    let mut deck = plus_with_an_added_page();
    let settings = json!({ "sd_profile": deck.profile, "sd_page": 0, "nav_page": 1 });
    deck.pages[0].push(FakeKey::new(PAGE_NAV, "FIRST", settings));
    let mut app = offline_app(&mut deck).await;

    let unpressed = tab_image(&deck, MISSING, 0);
    app.press(&deck, MISSING).await;
    let seen = app
        .play_until(&mut [&mut deck], |seen| {
            keys_showing_inop(seen) == [MISSING]
                && last_image(seen, MISSING) == Some(unpressed.as_str())
        })
        .await;

    for context in ["FIRST", MISSING] {
        assert_tab(&seen, &deck, context, 0);
    }
    app.shutdown().await;
}

#[tokio::test]
async fn opening_a_page_corrects_copied_and_new_keys_and_keeps_their_other_settings() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    let other_deck = json!({ "sd_profile": "StarDeck XL", "sd_page": 3, "field_id": "health" });
    deck.pages[added].push(FakeKey::new(STATUS, "OTHER-DECK", other_deck));
    deck.pages[added].push(FakeKey::new(STATUS, "NEW", json!({})));
    let mut dial = FakeKey::new(ENCODER_MASTER_MODE, "DIAL", json!({ "at": 1 }));
    dial.dial = true;
    deck.pages[added].push(dial);
    let right = json!({ "sd_profile": deck.profile, "sd_page": added });
    deck.pages[added].push(FakeKey::new(STATUS, "RIGHT", right));
    let mut expected: Vec<(String, Value)> = deck.pages[added]
        .iter()
        .filter(|key| key.context != "RIGHT")
        .map(|key| {
            let mut settings = key.settings.clone();
            settings["sd_profile"] = json!(deck.profile);
            settings["sd_page"] = json!(added);
            (key.context.clone(), settings)
        })
        .collect();
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, TAB).await;
    let seen = app
        .play_until(&mut [&mut deck], wrote(expected.len()))
        .await;

    let mut written: Vec<(String, Value)> = writes(&seen)
        .into_iter()
        .map(|(context, settings)| (context.to_owned(), settings.clone()))
        .collect();
    written.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(written, expected);

    app.turn(&mut deck, Some(0)).await;
    let again = press_and_land(&mut app, &mut deck, TAB).await;
    assert!(writes(&again).is_empty(), "{:?}", writes(&again));
    app.shutdown().await;
}

#[tokio::test]
async fn an_official_page_corrects_a_key_copied_onto_it() {
    let mut deck = plus(DEVICE_A);
    let key = copied_key(&deck);
    deck.pages[1].push(key);
    add_tab(&mut deck, TAB, 1);
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, TAB).await;
    let seen = app.play_until(&mut [&mut deck], wrote(1)).await;

    let contexts: Vec<&str> = writes(&seen).iter().map(|(context, _)| *context).collect();
    assert_eq!(contexts, [COPIED]);
    assert_eq!(deck.key(COPIED).settings["sd_page"], 1);
    app.shutdown().await;
}

#[tokio::test]
async fn a_multi_action_key_neither_hides_a_refusal_nor_learns_a_page() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    for (page, context) in [(0, "NESTED-HOME"), (added, "NESTED-ADDED")] {
        let mut key = FakeKey::new(STATUS, context, json!({}));
        key.nested = true;
        deck.pages[page].push(key);
    }
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, MISSING).await;
    app.wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
    let nested = deck.pages[0].pop().expect("the nested key");
    app.turn(&mut deck, Some(0)).await;
    deck.pages[0].push(nested);
    app.play_until(&mut [&mut deck], |seen| {
        keys_showing_inop(seen).contains(&MISSING)
    })
    .await;

    app.press(&deck, TAB).await;
    let seen = app.play_until(&mut [&mut deck], wrote(1)).await;
    let contexts: Vec<&str> = writes(&seen).iter().map(|(context, _)| *context).collect();
    assert_eq!(contexts, [COPIED]);
    app.shutdown().await;
}

#[tokio::test]
async fn a_second_switch_while_tracking_teaches_nothing_and_shows_no_inop() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    deck.pages[added][0].settings["nav_page"] = json!(added + 2);
    let mut app = offline_app(&mut deck).await;

    press_and_turn(&mut app, &mut deck, TAB, added).await;
    let seen = press_and_land(&mut app, &mut deck, COPIED).await;

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(added + 1)]);
    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    assert!(keys_showing_inop(&seen).is_empty());
    app.shutdown().await;
}

#[tokio::test]
async fn a_page_turned_by_hand_while_tracking_teaches_nothing_and_shows_no_inop() {
    for back_to in [0, 2] {
        let mut deck = plus_with_an_added_page();
        let added = deck.official();
        let mut app = offline_app(&mut deck).await;

        press_and_turn(&mut app, &mut deck, TAB, added).await;
        app.turn(&mut deck, Some(back_to)).await;
        let seen = app.play(&mut [&mut deck], TRACKED).await;

        assert!(pages_asked(&seen, DEVICE_A).is_empty());
        assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
        assert!(keys_showing_inop(&seen).is_empty());
        app.shutdown().await;
    }
}

#[tokio::test]
async fn a_switch_slower_than_the_tracker_is_no_refusal() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    let tab = json!({ "sd_profile": deck.profile, "sd_page": added, "nav_page": added + 1 });
    deck.pages[added] = vec![FakeKey::new(PAGE_NAV, "ON-ADDED", tab)];
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, TAB).await;
    let switch = app
        .wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
    assert_eq!(switch["payload"]["page"], index(added));
    let mut seen = app.collect_for(TRACKED).await;
    app.turn(&mut deck, Some(added)).await;
    seen.extend(app.collect_for(TRACKED).await);

    assert_tab(&seen, &deck, "ON-ADDED", added);
    assert!(keys_showing_inop(&seen).is_empty());
    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    app.shutdown().await;
}

#[tokio::test]
async fn a_swipe_from_an_added_page_with_no_keys_saves_nothing_on_the_next_page() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    deck.pages[added].clear();
    let settings = json!({ "sd_profile": deck.profile, "sd_page": 2, "nav_page": 3 });
    deck.pages[2].push(FakeKey::new(PAGE_NAV, "THIRD", settings));
    let mut app = offline_app(&mut deck).await;

    press_and_turn(&mut app, &mut deck, TAB, added).await;
    app.play(&mut [&mut deck], Duration::from_millis(600)).await;
    app.turn(&mut deck, Some(2)).await;
    let seen = app.play(&mut [&mut deck], TRACKED).await;

    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    assert_tab(&seen, &deck, "THIRD", 2);
    app.shutdown().await;
}

#[tokio::test]
async fn a_missing_page_asked_for_from_another_profile_saves_nothing_on_the_page_that_opens() {
    let mut deck = plus_with_an_added_page();
    let missing = deck.official() + 1;
    let mut app = offline_app(&mut deck).await;
    app.turn(&mut deck, None).await;
    let tab = json!({ "nav_page": missing + 1 });
    app.will_appear(PAGE_NAV, "ELSEWHERE", tab.clone()).await;

    app.key_down(PAGE_NAV, "ELSEWHERE", tab.clone()).await;
    app.key_up(PAGE_NAV, "ELSEWHERE", tab).await;
    let switch = app
        .wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
    assert_eq!(switch["payload"]["page"], index(missing));
    app.will_disappear(PAGE_NAV, "ELSEWHERE").await;
    app.turn(&mut deck, Some(0)).await;
    let seen = app.play(&mut [&mut deck], TRACKED).await;

    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    assert_tab(&seen, &deck, TAB, 0);
    app.shutdown().await;
}

#[tokio::test]
async fn old_and_new_keys_together_save_nothing() {
    let mut deck = plus_with_an_added_page();
    let mut app = offline_app(&mut deck).await;

    app.press(&deck, TAB).await;
    app.wait_for(|command| is_switch_to_profile(command, DEVICE_A))
        .await;
    let key = copied_key(&deck);
    app.will_appear(&key.action, &key.context, key.settings)
        .await;
    let seen = app.collect_for(TRACKED).await;

    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    assert!(keys_showing_inop(&seen).is_empty());
    app.shutdown().await;
}

#[tokio::test]
async fn a_switch_from_a_deck_with_no_keys_is_no_refusal_and_teaches_its_page() {
    let mut deck = plus(DEVICE_A);
    let on_foot = deck.page_named("On Foot");
    deck.pages[on_foot].push(FakeKey::new(STATUS, "NEW", json!({})));
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    let mut global = settings("127.0.0.1:1", true);
    global["installed_decks"] = json!([DEVICE_A]);
    app.send_global_settings_json(global).await;

    app.application_did_launch("StarCitizen.exe").await;
    let seen = app.play_until(&mut [&mut deck], wrote(1)).await;

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(on_foot)]);
    assert!(keys_showing_inop(&seen).is_empty());
    let expected = json!({ "sd_profile": deck.profile, "sd_page": on_foot });
    assert_eq!(writes(&seen), [("NEW", &expected)]);
    app.shutdown().await;
}

#[tokio::test]
async fn a_restarted_plugin_recognises_an_added_page_from_the_saved_values() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    deck.pages[added][0].settings =
        json!({ "sd_profile": deck.profile, "sd_page": added, "nav_page": added + 1 });
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send_global_settings_json(settings("127.0.0.1:1", false))
        .await;

    app.turn(&mut deck, Some(added)).await;
    let seen = app.play(&mut [&mut deck], TRACKED).await;

    assert_tab(&seen, &deck, COPIED, added);
    app.shutdown().await;
}

#[tokio::test]
async fn next_and_previous_leave_an_added_page_for_the_first_and_last_official_one() {
    for (kind, wanted) in [("next", 0), ("prev", plus(DEVICE_A).official() - 1)] {
        let mut deck = plus_with_an_added_page();
        let added = deck.official();
        deck.pages[added][0].settings["nav_kind"] = json!(kind);
        let mut app = offline_app(&mut deck).await;
        press_and_land(&mut app, &mut deck, TAB).await;

        press_and_land(&mut app, &mut deck, COPIED).await;

        assert_eq!(deck.showing, Some(wanted), "{kind}");
        app.shutdown().await;
    }
}

#[tokio::test]
async fn an_inspector_that_saves_an_old_page_is_corrected() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    let mut app = offline_app(&mut deck).await;
    let mut stale = deck.key(COPIED).settings.clone();
    press_and_land(&mut app, &mut deck, TAB).await;

    stale["nav_label"] = json!("NEW LABEL");
    app.send(did_receive_settings(COPIED, &stale)).await;
    let seen = app.play(&mut [&mut deck], common::QUIET).await;

    stale["sd_page"] = json!(added);
    assert_eq!(writes(&seen), [(COPIED, &stale)]);

    app.send(did_receive_settings(COPIED, &stale)).await;
    let seen = app.play(&mut [&mut deck], common::QUIET).await;
    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    app.shutdown().await;
}

#[tokio::test]
async fn a_key_with_no_page_saves_its_settings_unchanged() {
    let mut deck = plus(DEVICE_A);
    deck.pages[0].push(FakeKey::new(STATUS, "NEW", json!({})));
    let mut app = offline_app(&mut deck).await;

    app.send(did_receive_settings("NEW", &json!({ "press": "none" })))
        .await;
    let seen = app.play(&mut [&mut deck], common::QUIET).await;

    assert!(writes(&seen).is_empty(), "{:?}", writes(&seen));
    app.shutdown().await;
}

fn did_receive_settings(context: &str, settings: &Value) -> Value {
    json!({
        "event": "didReceiveSettings",
        "action": PAGE_NAV,
        "context": context,
        "device": DEVICE_A,
        "payload": {
            "coordinates": { "column": 0, "row": 0 },
            "isInMultiAction": false,
            "settings": settings,
        },
    })
}

fn deck_entry(deck: &FakeDeck, name: &str) -> Value {
    json!({
        "device": deck.device,
        "name": name,
        "pages": deck.official(),
        "names": deck.names,
    })
}

async fn deck_pages(app: &mut FakeApp) -> Value {
    let push = app
        .wait_for(|command| command["event"] == "sendToPropertyInspector")
        .await;
    push["payload"]["deck_pages"].clone()
}

#[tokio::test]
async fn an_open_inspector_hears_the_page_count_of_each_deck() {
    let plus = deck_entry(&plus(DEVICE_A), "Stream Deck +");
    let galleon = deck_entry(
        &FakeDeck::new(DEVICE_B, DEVICE_TYPE_GALLEON, (3, 4)),
        "Stream Deck +",
    );
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    app.send(json!({
        "event": "propertyInspectorDidAppear",
        "action": STATUS,
        "context": INSPECTOR,
        "device": DEVICE_A,
    }))
    .await;
    let alone = json!([plus]);
    assert_eq!(deck_pages(&mut app).await, alone);

    app.device_did_connect(DEVICE_B, DEVICE_TYPE_GALLEON).await;
    assert_eq!(deck_pages(&mut app).await, json!([plus, galleon]));

    app.device_did_disconnect(DEVICE_B).await;
    assert_eq!(deck_pages(&mut app).await, alone);
    app.shutdown().await;
}

#[tokio::test]
async fn an_open_inspector_hears_the_page_count_of_a_resized_deck() {
    let small = FakeDeck::new(DEVICE_A, DEVICE_TYPE_VIRTUAL, (5, 3));
    let large = FakeDeck::new(DEVICE_A, DEVICE_TYPE_VIRTUAL, (8, 4));
    assert_ne!(small.official(), large.official());
    let mut app = FakeApp::start_with_grid(DEVICE_A, DEVICE_TYPE_VIRTUAL, (5, 3)).await;
    app.send(json!({
        "event": "propertyInspectorDidAppear",
        "action": STATUS,
        "context": INSPECTOR,
        "device": DEVICE_A,
    }))
    .await;
    assert_eq!(
        deck_pages(&mut app).await,
        json!([deck_entry(&small, "A deck")])
    );

    app.device_did_change(DEVICE_A, DEVICE_TYPE_VIRTUAL, (8, 4))
        .await;
    assert_eq!(
        deck_pages(&mut app).await,
        json!([deck_entry(&large, "A deck")])
    );
    app.shutdown().await;
}

fn released(commands: &[Value]) -> bool {
    commands.iter().any(|command| {
        is_switch_to_profile(command, DEVICE_A) && command["payload"].get("profile").is_none()
    })
}

#[tokio::test]
async fn game_exit_releases_a_deck_on_an_added_page_once_its_keys_are_learned() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    deck.pages[added] = vec![FakeKey::new(STATUS, "NEW", json!({}))];
    let mut app = offline_app(&mut deck).await;
    press_and_land(&mut app, &mut deck, TAB).await;

    app.application_did_terminate("StarCitizen.exe").await;
    app.play_until(&mut [&mut deck], released).await;
    app.shutdown().await;
}

#[tokio::test]
async fn game_exit_while_tracking_releases_the_deck_once_its_keys_are_learned() {
    let mut deck = plus_with_an_added_page();
    let added = deck.official();
    deck.pages[added] = vec![FakeKey::new(STATUS, "NEW", json!({}))];
    let mut app = offline_app(&mut deck).await;

    press_and_turn(&mut app, &mut deck, TAB, added).await;
    app.application_did_terminate("StarCitizen.exe").await;
    let seen = app.play_until(&mut [&mut deck], released).await;

    assert_eq!(writes(&seen).len(), 1);
    app.shutdown().await;
}

#[tokio::test]
async fn game_exit_leaves_a_deck_that_the_player_moved_elsewhere() {
    let mut deck = plus_with_an_added_page();
    let mut app = offline_app(&mut deck).await;
    press_and_land(&mut app, &mut deck, TAB).await;
    app.turn(&mut deck, None).await;
    app.play(&mut [&mut deck], common::QUIET).await;

    app.application_did_terminate("StarCitizen.exe").await;
    let seen = app.play(&mut [&mut deck], common::QUIET).await;

    assert!(!released(&seen));
    app.shutdown().await;
}

fn actor(locomotion: ActorLocomotionState, crew_role: ActorCrewRole) -> TelemetryStreamResponse {
    TelemetryStreamResponse {
        actor: Some(ActorFrame {
            state: Some(ActorState {
                locomotion: locomotion as i32,
                crew_role: crew_role as i32,
                ..ActorState::default()
            }),
            ..ActorFrame::default()
        }),
        ..TelemetryStreamResponse::default()
    }
}

async fn game_holding(frame: TelemetryStreamResponse) -> MockServer {
    MockServer::builder()
        .actions([("v_lights", "lights_controller")])
        .frames(vec![frame])
        .interval(Duration::from_millis(20))
        .freeze()
        .start()
        .await
}

async fn piloting() -> MockServer {
    game_holding(actor(ActorLocomotionState::Seated, ActorCrewRole::Pilot)).await
}

async fn on_foot() -> MockServer {
    game_holding(actor(
        ActorLocomotionState::OnFoot,
        ActorCrewRole::Unspecified,
    ))
    .await
}

#[tokio::test]
async fn two_deck_models_open_the_same_added_page_at_their_own_numbers() {
    let game = piloting().await;
    let mut a = plus(DEVICE_A);
    let mut b = FakeDeck::new(DEVICE_B, DEVICE_TYPE_GALLEON, (3, 4));
    let (page_a, page_b) = (a.official(), b.official());
    assert_ne!(page_a, page_b);
    a.pages
        .push(vec![FakeKey::new(STATUS, "ADDED-A", json!({}))]);
    b.pages
        .push(vec![FakeKey::new(STATUS, "ADDED-B", json!({}))]);
    let mut app = FakeApp::start_with_devices(&[
        (DEVICE_A, DEVICE_TYPE_PLUS),
        (DEVICE_B, DEVICE_TYPE_GALLEON),
    ])
    .await;
    let mut global = settings(&game.addr().to_string(), true);
    global["profile_flight_page"] = json!("added:1");
    app.send_global_settings_json(global).await;
    app.turn(&mut a, Some(1)).await;
    app.turn(&mut b, Some(1)).await;

    let mut seen = app
        .play_until(&mut [&mut a, &mut b], |seen| {
            [DEVICE_A, DEVICE_B].map(|device| pages_asked(seen, device).len()) == [1, 1]
        })
        .await;
    seen.extend(app.play(&mut [&mut a, &mut b], TRACKED).await);

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(page_a)]);
    assert_eq!(pages_asked(&seen, DEVICE_B), [index(page_b)]);
    assert_eq!((a.showing, b.showing), (Some(page_a), Some(page_b)));
    app.shutdown().await;
}

#[tokio::test]
async fn of_two_like_decks_the_one_without_the_added_page_takes_the_fallback() {
    let game = piloting().await;
    let mut a = plus(DEVICE_A);
    let mut b = plus(DEVICE_B);
    let (added, flight, start) = (
        a.official(),
        a.page_named("Flight"),
        a.page_named("On Foot"),
    );
    a.pages.push(vec![FakeKey::new(STATUS, "ADDED", json!({}))]);
    let mut app =
        FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS), (DEVICE_B, DEVICE_TYPE_PLUS)])
            .await;
    let mut global = settings(&game.addr().to_string(), true);
    global["profile_flight_page"] = json!("added:1");
    app.send_global_settings_json(global).await;
    app.turn(&mut a, Some(start)).await;
    app.turn(&mut b, Some(start)).await;

    let mut seen = app
        .play_until(&mut [&mut a, &mut b], |seen| {
            [DEVICE_A, DEVICE_B].map(|device| pages_asked(seen, device).len()) == [1, 2]
        })
        .await;
    seen.extend(app.play(&mut [&mut a, &mut b], TRACKED).await);

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(added)]);
    assert_eq!(
        pages_asked(&seen, DEVICE_B),
        [index(added), index(flight)],
        "asked once, then the row's default page"
    );
    assert_eq!((a.showing, b.showing), (Some(added), Some(flight)));
    assert!(keys_showing_inop(&seen).is_empty());
    app.shutdown().await;
}

#[tokio::test]
async fn a_game_start_opens_an_official_page_and_the_next_context_the_added_one() {
    let game = on_foot().await;
    let mut deck = plus(DEVICE_A);
    let (added, foot) = (deck.official(), deck.page_named("On Foot"));
    deck.pages
        .push(vec![FakeKey::new(STATUS, "ADDED", json!({}))]);
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    let mut global = settings(&game.addr().to_string(), true);
    global["profile_on_foot_page"] = json!("added:1");
    global["installed_decks"] = json!([DEVICE_A]);
    app.send_global_settings_json(global).await;

    app.application_did_launch("StarCitizen.exe").await;
    let mut seen = app.play_until(&mut [&mut deck], asked(2)).await;
    seen.extend(app.play(&mut [&mut deck], TRACKED).await);

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(foot), index(added)]);
    app.shutdown().await;
}

#[tokio::test]
async fn an_install_opens_an_official_page() {
    let mut deck = plus(DEVICE_A);
    let foot = deck.page_named("On Foot");
    let mut app = FakeApp::start_with_devices(&[(DEVICE_A, DEVICE_TYPE_PLUS)]).await;
    let mut global = settings("127.0.0.1:1", true);
    global["profile_on_foot_page"] = json!("added:1");
    app.send_global_settings_json(global).await;

    app.send(json!({
        "event": "sendToPlugin",
        "action": STATUS,
        "context": INSPECTOR,
        "payload": { "install_profiles": true },
    }))
    .await;
    let mut seen = app.play_until(&mut [&mut deck], asked(1)).await;
    seen.extend(app.play(&mut [&mut deck], TRACKED).await);

    assert_eq!(pages_asked(&seen, DEVICE_A), [index(foot)]);
    app.shutdown().await;
}

#[tokio::test]
async fn a_resize_on_an_added_page_opens_an_official_page() {
    let mut old = FakeDeck::new(DEVICE_A, DEVICE_TYPE_VIRTUAL, (8, 4));
    let added = old.official();
    let saved = json!({ "sd_profile": old.profile, "sd_page": added });
    old.pages.push(vec![FakeKey::new(STATUS, "ADDED", saved)]);
    let new = FakeDeck::new(DEVICE_A, DEVICE_TYPE_VIRTUAL, (5, 3));
    let mut app = FakeApp::start_with_grid(DEVICE_A, DEVICE_TYPE_VIRTUAL, (8, 4)).await;
    let mut global = settings("127.0.0.1:1", true);
    global["profile_on_foot_page"] = json!("added:1");
    app.send_global_settings_json(global).await;
    app.turn(&mut old, Some(added)).await;
    app.collect_quietly().await;

    app.device_did_change(DEVICE_A, DEVICE_TYPE_VIRTUAL, (5, 3))
        .await;
    let seen = app.collect_for(TRACKED).await;

    let asked: Vec<&Value> = seen
        .iter()
        .filter(|command| is_switch_to_profile(command, DEVICE_A))
        .map(|command| &command["payload"])
        .collect();
    let wanted = json!({
        "profile": manifest_name(new.profile),
        "page": new.page_named("On Foot"),
    });
    assert_eq!(asked, [&wanted]);
    app.shutdown().await;
}

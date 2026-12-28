//! Which presses cannot reach a game on another computer.

use serde_json::Value;

use crate::keys::game::key::Press as GameKeyPress;
use crate::keys::{instruments, ActionKind};
use crate::press::{PressAction, PressSettings};

/// The gestures of a key or dial that a blocked shortcut takes away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    Press,
    Push,
    Turn,
    Both,
}

impl Blocked {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Press | Self::Both => "INOP",
            Self::Push => "PUSH INOP",
            Self::Turn => "TURN INOP",
        }
    }
}

/// What On press sets for this key; `Nothing` for a kind without that setting or set to reconnect.
#[must_use]
pub fn own_press(kind: &ActionKind, settings: &Value) -> PressAction {
    match kind {
        ActionKind::Status if GameKeyPress::of(settings) == GameKeyPress::Reconnect => {
            PressAction::Nothing
        }
        ActionKind::Gauge | ActionKind::Boost | ActionKind::Annunciator | ActionKind::Status => {
            PressSettings::from_settings(settings).action()
        }
        _ => PressAction::Nothing,
    }
}

/// What a blocked shortcut takes from this key or dial while the game is remote.
#[must_use]
pub fn blocked(kind: &ActionKind, settings: &Value) -> Option<Blocked> {
    if !matches!(
        kind,
        ActionKind::EncoderInstruments | ActionKind::EncoderShip
    ) {
        return is_shortcut(&own_press(kind, settings)).then_some(Blocked::Press);
    }
    let push = is_shortcut(&PressSettings::from_settings(settings).action());
    let turn = instruments::turns(settings)
        && [true, false]
            .into_iter()
            .any(|clockwise| is_shortcut(&instruments::turn_action(settings, clockwise)));
    match (push, turn) {
        (true, true) => Some(Blocked::Both),
        (true, false) => Some(Blocked::Push),
        (false, true) => Some(Blocked::Turn),
        (false, false) => None,
    }
}

fn is_shortcut(press: &PressAction) -> bool {
    matches!(press, PressAction::Keys(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEYS: [ActionKind; 4] = [
        ActionKind::Gauge,
        ActionKind::Boost,
        ActionKind::Annunciator,
        ActionKind::Status,
    ];
    const DIALS: [ActionKind; 2] = [ActionKind::EncoderInstruments, ActionKind::EncoderShip];

    #[test]
    fn only_keys_with_an_on_press_setting_can_be_blocked() {
        let settings = json!({ "press_keys": "F5" });
        for kind in KEYS {
            assert_eq!(blocked(&kind, &settings), Some(Blocked::Press), "{kind:?}");
        }
        for kind in [
            ActionKind::Trigger,
            ActionKind::MasterMode,
            ActionKind::EncoderPilot,
        ] {
            assert_eq!(blocked(&kind, &settings), None, "{kind:?}");
            assert_eq!(own_press(&kind, &settings), PressAction::Nothing);
        }
    }

    #[test]
    fn a_reconnect_key_with_a_leftover_shortcut_is_not_blocked() {
        let settings = json!({ "press_kind": "reconnect", "press_keys": "F5" });
        assert_eq!(GameKeyPress::of(&settings), GameKeyPress::Reconnect);
        assert_eq!(
            own_press(&ActionKind::Status, &settings),
            PressAction::Nothing
        );
        assert_eq!(blocked(&ActionKind::Status, &settings), None);
        assert_eq!(
            blocked(&ActionKind::Gauge, &settings),
            Some(Blocked::Press),
            "only the Game key can be set to reconnect"
        );
    }

    #[test]
    fn a_game_action_or_a_bad_shortcut_is_not_blocked() {
        for settings in [
            json!({ "press_kind": "game", "press_action": "v_lights", "press_keys": "F5" }),
            json!({ "press_kind": "none", "press_keys": "F5" }),
            json!({ "press_keys": "nonsense" }),
            json!({}),
        ] {
            for kind in KEYS.into_iter().chain(DIALS) {
                assert_eq!(blocked(&kind, &settings), None, "{kind:?} {settings}");
            }
        }
    }

    #[test]
    fn a_dial_says_which_gesture_is_blocked() {
        for (settings, expected) in [
            (json!({ "press_keys": "F5" }), Some(Blocked::Push)),
            (
                json!({ "turn_kind": "keys", "turn_right_keys": "F6" }),
                Some(Blocked::Turn),
            ),
            (
                json!({ "turn_kind": "keys", "turn_left_keys": "F7" }),
                Some(Blocked::Turn),
            ),
            (
                json!({ "press_keys": "F5", "turn_kind": "keys", "turn_right_keys": "F6" }),
                Some(Blocked::Both),
            ),
            (json!({ "turn_right_keys": "F6" }), None),
            (
                json!({ "turn_kind": "game", "turn_right_action": "v_lights", "turn_right_keys": "F6" }),
                None,
            ),
        ] {
            for kind in DIALS {
                assert_eq!(blocked(&kind, &settings), expected, "{kind:?} {settings}");
            }
        }
        assert_eq!(Blocked::Press.word(), "INOP");
        assert_eq!(Blocked::Push.word(), "PUSH INOP");
        assert_eq!(Blocked::Turn.word(), "TURN INOP");
        assert_eq!(Blocked::Both.word(), "INOP");
    }
}

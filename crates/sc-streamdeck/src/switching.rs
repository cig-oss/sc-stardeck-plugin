//! The auto-switch rules: the page each game context asks a deck to show.

use std::fmt;

use tokio::time::Duration;

use crate::context::{GameContext, OperatorMode, Regime, Role, Seat};

pub const DEFAULT_MANUAL_RETURN: Duration = Duration::from_secs(30);

const FLIGHT: &str = "Flight";
const SHIP: &str = "Ship";
const SHIP_WEAPONS: &str = "Ship Weapons";
const ON_FOOT: &str = "On Foot";
const MINING: &str = "Mining";
const SALVAGE: &str = "Salvage";
const SCANNING: &str = "Scanning";

const ADDED_PREFIX: &str = "added:";

/// The highest added page a row can name.
pub const MAX_ADDED: u8 = 5;

/// One row of the auto-switch table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageChoice {
    Page(String),
    /// A page the player added after the official ones, counted from one.
    Added(u8),
    /// The row's fallback row decides.
    Same,
    DontSwitch,
}

impl PageChoice {
    /// Reads a stored row: `none`, `same` where the row has a fallback, `added:<n>` or a page name; empty is `None`.
    #[must_use]
    pub fn parse(text: &str, has_fallback: bool) -> Option<Self> {
        match text.trim() {
            "" => None,
            "none" => Some(PageChoice::DontSwitch),
            "same" if has_fallback => Some(PageChoice::Same),
            "same" => None,
            text if text.starts_with(ADDED_PREFIX) => text[ADDED_PREFIX.len()..]
                .parse()
                .ok()
                .filter(|page| (1..=MAX_ADDED).contains(page))
                .map(PageChoice::Added),
            name => Some(PageChoice::Page(name.to_owned())),
        }
    }

    fn pages<'a>(&'a self, default: &'a str, same: RowPages<'a>) -> RowPages<'a> {
        match self {
            PageChoice::Page(name) => RowPages {
                added: None,
                page: Some(name.as_str()),
            },
            PageChoice::Added(page) => RowPages {
                added: Some(*page),
                page: Some(default),
            },
            PageChoice::Same => same,
            PageChoice::DontSwitch => RowPages::NONE,
        }
    }

    fn describe(&self, fallback: &str) -> String {
        match self {
            PageChoice::Page(name) => format!("`{name}`"),
            PageChoice::Added(page) => format!("your page {page}"),
            PageChoice::Same => format!("same as {fallback}"),
            PageChoice::DontSwitch => "don't switch".to_owned(),
        }
    }
}

/// How a page the player opens is treated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManualMode {
    /// Until the deck's resolved page changes.
    #[default]
    Stay,
    /// Back to the resolved page after a set time.
    Return,
    /// Until auto switch is turned off and on again.
    Hold,
}

impl ManualMode {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "stay" => Some(ManualMode::Stay),
            "return" => Some(ManualMode::Return),
            "hold" => Some(ManualMode::Hold),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchRules {
    pub pilot: PageChoice,
    /// Falls back to `pilot`.
    pub space: PageChoice,
    /// Falls back to `pilot`.
    pub crew: PageChoice,
    /// Falls back to `crew`.
    pub gunner: PageChoice,
    pub on_foot: PageChoice,
    /// Falls back to `on_foot`.
    pub eva: PageChoice,
    pub mining: PageChoice,
    pub salvage: PageChoice,
    pub scanning: PageChoice,
    pub submodes_from_crew: bool,
}

impl Default for SwitchRules {
    fn default() -> Self {
        Self {
            pilot: PageChoice::Page(FLIGHT.to_owned()),
            space: PageChoice::Same,
            crew: PageChoice::Page(SHIP.to_owned()),
            gunner: PageChoice::Page(SHIP_WEAPONS.to_owned()),
            on_foot: PageChoice::Page(ON_FOOT.to_owned()),
            eva: PageChoice::Same,
            mining: PageChoice::Page(MINING.to_owned()),
            salvage: PageChoice::Page(SALVAGE.to_owned()),
            scanning: PageChoice::Page(SCANNING.to_owned()),
            submodes_from_crew: true,
        }
    }
}

/// What one row answers: an added page first, then an official one; neither means stay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowPages<'a> {
    /// Counted from one.
    pub added: Option<u8>,
    pub page: Option<&'a str>,
}

impl RowPages<'_> {
    pub const NONE: RowPages<'static> = RowPages {
        added: None,
        page: None,
    };
}

/// The pages the rules pick for one context, before any deck's own pages are consulted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution<'a> {
    /// The context names no page: the regime is unknown, or a vehicle seat has no role.
    NoOpinion,
    /// A sub mode's row goes first, then the seat row, then its fallback; no page in any means stay.
    Pages {
        sub_mode: RowPages<'a>,
        seat: RowPages<'a>,
        /// The row for a deck that lacks the pages of `seat`.
        seat_fallback: RowPages<'a>,
    },
}

impl SwitchRules {
    #[must_use]
    pub fn resolve(&self, context: &GameContext) -> Resolution<'_> {
        let none = RowPages::NONE;
        let (seat, seat_fallback) = match (context.regime, context.seat.map(|seat| seat.role)) {
            (Regime::VehicleAtmo, Some(Role::Pilot)) => (self.pilot_row(), none),
            (Regime::VehicleSpace, Some(Role::Pilot)) => {
                (self.space.pages(FLIGHT, self.pilot_row()), none)
            }
            (Regime::VehicleAtmo | Regime::VehicleSpace, Some(Role::Crew)) => {
                (self.crew_row(), none)
            }
            (Regime::VehicleAtmo | Regime::VehicleSpace, Some(Role::Gunner)) => {
                match &self.gunner {
                    PageChoice::Page(_) | PageChoice::Added(_) => {
                        (self.gunner.pages(SHIP_WEAPONS, none), self.crew_row())
                    }
                    PageChoice::Same => (self.crew_row(), none),
                    PageChoice::DontSwitch => (none, none),
                }
            }
            (Regime::OnFoot, _) => (self.on_foot_row(), none),
            (Regime::Eva, _) => (self.eva.pages(ON_FOOT, self.on_foot_row()), none),
            (Regime::Unknown, _) | (Regime::VehicleAtmo | Regime::VehicleSpace, None) => {
                return Resolution::NoOpinion;
            }
        };
        Resolution::Pages {
            sub_mode: context.seat.map_or(none, |seat| self.sub_mode_row(seat)),
            seat,
            seat_fallback,
        }
    }

    fn pilot_row(&self) -> RowPages<'_> {
        self.pilot.pages(FLIGHT, RowPages::NONE)
    }

    fn crew_row(&self) -> RowPages<'_> {
        self.crew.pages(SHIP, self.pilot_row())
    }

    #[must_use]
    pub fn on_foot_row(&self) -> RowPages<'_> {
        self.on_foot.pages(ON_FOOT, RowPages::NONE)
    }

    fn sub_mode_row(&self, seat: Seat) -> RowPages<'_> {
        if seat.role != Role::Pilot && !self.submodes_from_crew {
            return RowPages::NONE;
        }
        let (row, default) = match seat.operator {
            Some(OperatorMode::Mining) => (&self.mining, MINING),
            Some(OperatorMode::Salvage) => (&self.salvage, SALVAGE),
            Some(OperatorMode::Scanning) => (&self.scanning, SCANNING),
            _ => return RowPages::NONE,
        };
        row.pages(default, RowPages::NONE)
    }

    /// Every official page a row can open without following another row, in row order.
    #[must_use]
    pub fn named_pages(&self) -> Vec<&str> {
        [
            (&self.pilot, FLIGHT),
            (&self.space, FLIGHT),
            (&self.crew, SHIP),
            (&self.gunner, SHIP_WEAPONS),
            (&self.on_foot, ON_FOOT),
            (&self.eva, ON_FOOT),
            (&self.mining, MINING),
            (&self.salvage, SALVAGE),
            (&self.scanning, SCANNING),
        ]
        .into_iter()
        .filter_map(|(row, default)| row.pages(default, RowPages::NONE).page)
        .collect()
    }
}

impl fmt::Display for SwitchRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pilot seat {}, in space {}, crew seat {}, gunner seat {}, on foot {}, EVA {}; \
             mining {}, salvage {}, scanning {}, {}",
            self.pilot.describe("nothing"),
            self.space.describe("pilot seat"),
            self.crew.describe("pilot seat"),
            self.gunner.describe("crew seat"),
            self.on_foot.describe("nothing"),
            self.eva.describe("on foot"),
            self.mining.describe("nothing"),
            self.salvage.describe("nothing"),
            self.scanning.describe("nothing"),
            if self.submodes_from_crew {
                "also from a crew or gunner seat"
            } else {
                "pilot seat only"
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Flags;

    use crate::context::OperatorMode as Mode;
    use crate::context::Regime::{Eva, OnFoot, Unknown, VehicleAtmo, VehicleSpace};
    use crate::context::Role::{Crew, Gunner, Pilot};

    fn at(regime: Regime, role: Option<Role>, operator: Option<OperatorMode>) -> GameContext {
        GameContext {
            regime,
            seat: role.map(|role| Seat { role, operator }),
            flags: Flags::default(),
        }
    }

    fn named(page: Option<&'static str>) -> RowPages<'static> {
        RowPages { added: None, page }
    }

    fn added(page: u8, then: &'static str) -> RowPages<'static> {
        RowPages {
            added: Some(page),
            page: Some(then),
        }
    }

    fn rows(
        sub_mode: RowPages<'static>,
        seat: RowPages<'static>,
        seat_fallback: RowPages<'static>,
    ) -> Resolution<'static> {
        Resolution::Pages {
            sub_mode,
            seat,
            seat_fallback,
        }
    }

    fn pages(sub_mode: Option<&'static str>, seat: Option<&'static str>) -> Resolution<'static> {
        rows(named(sub_mode), named(seat), RowPages::NONE)
    }

    fn gunner_pages(
        sub_mode: Option<&'static str>,
        seat: &'static str,
        crew: &'static str,
    ) -> Resolution<'static> {
        rows(named(sub_mode), named(Some(seat)), named(Some(crew)))
    }

    fn page(name: &str) -> PageChoice {
        PageChoice::Page(name.to_owned())
    }

    #[test]
    fn each_seat_row_resolves_to_its_default() {
        let rules = SwitchRules::default();
        let cases = [
            (
                at(VehicleAtmo, Some(Pilot), None),
                pages(None, Some("Flight")),
            ),
            (
                at(VehicleSpace, Some(Pilot), None),
                pages(None, Some("Flight")),
            ),
            (at(VehicleAtmo, Some(Crew), None), pages(None, Some("Ship"))),
            (
                at(VehicleSpace, Some(Crew), None),
                pages(None, Some("Ship")),
            ),
            (
                at(VehicleAtmo, Some(Gunner), None),
                gunner_pages(None, "Ship Weapons", "Ship"),
            ),
            (at(OnFoot, None, None), pages(None, Some("On Foot"))),
            (at(Eva, None, None), pages(None, Some("On Foot"))),
            (at(Unknown, None, None), Resolution::NoOpinion),
            (at(VehicleAtmo, None, None), Resolution::NoOpinion),
            (at(VehicleSpace, None, None), Resolution::NoOpinion),
        ];
        for (context, expected) in cases {
            assert_eq!(rules.resolve(&context), expected, "{context:?}");
        }
    }

    #[test]
    fn crew_seat_defaults_to_ship() {
        let rules = SwitchRules::default();
        for regime in [VehicleAtmo, VehicleSpace] {
            assert_eq!(
                rules.resolve(&at(regime, Some(Crew), None)),
                pages(None, Some("Ship")),
                "{regime:?}"
            );
        }
    }

    #[test]
    fn gunner_seat_resolves_to_ship_weapons() {
        let rules = SwitchRules::default();
        for regime in [VehicleAtmo, VehicleSpace] {
            assert_eq!(
                rules.resolve(&at(regime, Some(Gunner), None)),
                gunner_pages(None, "Ship Weapons", "Ship"),
                "{regime:?}"
            );
        }
    }

    #[test]
    fn gunner_row_same_uses_crew_row() {
        let rules = SwitchRules {
            gunner: PageChoice::Same,
            crew: page("Social"),
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleSpace, Some(Gunner), None)),
            pages(None, Some("Social"))
        );

        let rules = SwitchRules {
            pilot: page("Flight"),
            gunner: PageChoice::Same,
            crew: PageChoice::Same,
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Gunner), None)),
            pages(None, Some("Flight")),
            "a crew row that is same as the pilot seat carries the gunner with it"
        );

        let rules = SwitchRules {
            gunner: PageChoice::Same,
            crew: PageChoice::DontSwitch,
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Gunner), None)),
            pages(None, None)
        );
    }

    #[test]
    fn same_as_follows_its_fallback_row_and_a_page_overrides_it() {
        let rules = SwitchRules {
            pilot: page("Ship"),
            crew: PageChoice::Same,
            on_foot: page("Social"),
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleSpace, Some(Pilot), None)),
            pages(None, Some("Ship"))
        );
        assert_eq!(
            rules.resolve(&at(VehicleSpace, Some(Crew), None)),
            pages(None, Some("Ship"))
        );
        assert_eq!(
            rules.resolve(&at(Eva, None, None)),
            pages(None, Some("Social"))
        );

        let rules = SwitchRules {
            space: page("Scanning"),
            eva: page("Flight"),
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleSpace, Some(Pilot), None)),
            pages(None, Some("Scanning"))
        );
        assert_eq!(
            rules.resolve(&at(Eva, None, None)),
            pages(None, Some("Flight"))
        );
    }

    #[test]
    fn dont_switch_stays_on_a_seat_row_and_keeps_the_seat_page_on_a_sub_mode_row() {
        let rules = SwitchRules {
            pilot: PageChoice::DontSwitch,
            mining: PageChoice::DontSwitch,
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Pilot), None)),
            pages(None, None)
        );
        assert_eq!(
            rules.resolve(&at(VehicleSpace, Some(Pilot), None)),
            pages(None, None),
            "space falls back to a pilot row that does not switch"
        );
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Pilot), Some(Mode::Mining))),
            pages(None, None)
        );
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Crew), Some(Mode::Mining))),
            pages(None, Some("Ship"))
        );

        let rules = SwitchRules {
            pilot: PageChoice::DontSwitch,
            ..SwitchRules::default()
        };
        assert_eq!(
            rules.resolve(&at(VehicleAtmo, Some(Pilot), Some(Mode::Mining))),
            pages(Some("Mining"), None),
            "a sub mode still switches from a pilot row that does not"
        );
    }

    #[test]
    fn each_sub_mode_names_its_page_ahead_of_the_seat_page() {
        let rules = SwitchRules::default();
        for (mode, name) in [
            (Mode::Mining, "Mining"),
            (Mode::Salvage, "Salvage"),
            (Mode::Scanning, "Scanning"),
        ] {
            assert_eq!(
                rules.resolve(&at(VehicleAtmo, Some(Pilot), Some(mode))),
                pages(Some(name), Some("Flight"))
            );
            assert_eq!(
                rules.resolve(&at(VehicleSpace, Some(Crew), Some(mode))),
                pages(Some(name), Some("Ship"))
            );
        }
        for mode in [
            Mode::Inactive,
            Mode::Flight,
            Mode::Combat,
            Mode::Turret,
            Mode::Missile,
            Mode::QuantumNavigation,
            Mode::Refuel,
        ] {
            assert_eq!(
                rules.resolve(&at(VehicleAtmo, Some(Pilot), Some(mode))),
                pages(None, Some("Flight")),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_crew_seat_takes_sub_modes_only_with_the_option_on() {
        let off = SwitchRules {
            submodes_from_crew: false,
            ..SwitchRules::default()
        };
        assert_eq!(
            off.resolve(&at(VehicleAtmo, Some(Crew), Some(Mode::Mining))),
            pages(None, Some("Ship"))
        );
        assert_eq!(
            off.resolve(&at(VehicleAtmo, Some(Pilot), Some(Mode::Mining))),
            pages(Some("Mining"), Some("Flight")),
            "the pilot seat is not affected"
        );
    }

    #[test]
    fn gunner_follows_submodes_like_crew() {
        assert_eq!(
            SwitchRules::default().resolve(&at(VehicleAtmo, Some(Gunner), Some(Mode::Mining))),
            gunner_pages(Some("Mining"), "Ship Weapons", "Ship")
        );
        let off = SwitchRules {
            submodes_from_crew: false,
            ..SwitchRules::default()
        };
        assert_eq!(
            off.resolve(&at(VehicleAtmo, Some(Gunner), Some(Mode::Mining))),
            gunner_pages(None, "Ship Weapons", "Ship")
        );
    }

    #[test]
    fn an_added_page_falls_back_to_the_default_page_of_its_row() {
        let own = |page| PageChoice::Added(page);
        let rules = SwitchRules {
            pilot: own(1),
            space: own(2),
            crew: own(3),
            on_foot: own(4),
            eva: own(5),
            ..SwitchRules::default()
        };
        for (context, seat) in [
            (at(VehicleAtmo, Some(Pilot), None), added(1, "Flight")),
            (at(VehicleSpace, Some(Pilot), None), added(2, "Flight")),
            (at(VehicleAtmo, Some(Crew), None), added(3, "Ship")),
            (at(OnFoot, None, None), added(4, "On Foot")),
            (at(Eva, None, None), added(5, "On Foot")),
        ] {
            assert_eq!(
                rules.resolve(&context),
                rows(RowPages::NONE, seat, RowPages::NONE),
                "{context:?}"
            );
        }
    }

    #[test]
    fn a_gunner_added_page_falls_back_to_ship_weapons_then_the_whole_crew_row() {
        let gunner = at(VehicleAtmo, Some(Gunner), None);
        for (crew, then) in [
            (page("Social"), named(Some("Social"))),
            (PageChoice::Added(2), added(2, "Ship")),
            (PageChoice::Same, added(3, "Flight")),
            (PageChoice::DontSwitch, RowPages::NONE),
        ] {
            let rules = SwitchRules {
                pilot: PageChoice::Added(3),
                gunner: PageChoice::Added(1),
                crew,
                ..SwitchRules::default()
            };
            assert_eq!(
                rules.resolve(&gunner),
                rows(RowPages::NONE, added(1, "Ship Weapons"), then)
            );
        }
    }

    #[test]
    fn a_sub_mode_added_page_falls_back_to_its_default_page_then_the_seat_row() {
        let rules = SwitchRules {
            pilot: PageChoice::Added(2),
            mining: PageChoice::Added(1),
            salvage: PageChoice::Added(3),
            scanning: PageChoice::Added(4),
            ..SwitchRules::default()
        };
        for (mode, row) in [
            (Mode::Mining, added(1, "Mining")),
            (Mode::Salvage, added(3, "Salvage")),
            (Mode::Scanning, added(4, "Scanning")),
        ] {
            assert_eq!(
                rules.resolve(&at(VehicleAtmo, Some(Pilot), Some(mode))),
                rows(row, added(2, "Flight"), RowPages::NONE)
            );
        }
    }

    #[test]
    fn a_same_row_takes_the_added_page_and_fallback_of_the_row_it_follows() {
        let rules = SwitchRules {
            pilot: PageChoice::Added(1),
            crew: PageChoice::Same,
            gunner: PageChoice::Same,
            on_foot: PageChoice::Added(2),
            ..SwitchRules::default()
        };
        for (context, seat) in [
            (at(VehicleSpace, Some(Pilot), None), added(1, "Flight")),
            (at(VehicleAtmo, Some(Crew), None), added(1, "Flight")),
            (at(VehicleAtmo, Some(Gunner), None), added(1, "Flight")),
            (at(Eva, None, None), added(2, "On Foot")),
        ] {
            assert_eq!(
                rules.resolve(&context),
                rows(RowPages::NONE, seat, RowPages::NONE),
                "{context:?}"
            );
        }
    }

    #[test]
    fn the_rules_name_every_page_they_switch_to() {
        assert_eq!(
            SwitchRules::default().named_pages(),
            vec![
                "Flight",
                "Ship",
                "Ship Weapons",
                "On Foot",
                "Mining",
                "Salvage",
                "Scanning"
            ]
        );
    }

    #[test]
    fn the_log_line_names_every_row() {
        assert_eq!(
            SwitchRules::default().to_string(),
            "pilot seat `Flight`, in space same as pilot seat, crew seat `Ship`, gunner seat \
             `Ship Weapons`, on foot `On Foot`, EVA same as on foot; mining `Mining`, salvage \
             `Salvage`, scanning `Scanning`, also from a crew or gunner seat"
        );
    }

    #[test]
    fn a_stored_row_reads_none_same_and_page_names() {
        assert_eq!(
            PageChoice::parse("none", true),
            Some(PageChoice::DontSwitch)
        );
        assert_eq!(
            PageChoice::parse("none", false),
            Some(PageChoice::DontSwitch)
        );
        assert_eq!(PageChoice::parse("same", true), Some(PageChoice::Same));
        assert_eq!(
            PageChoice::parse("same", false),
            None,
            "this row has no fallback"
        );
        assert_eq!(PageChoice::parse(" Ship ", false), Some(page("Ship")));
        assert_eq!(PageChoice::parse("  ", true), None);
    }

    #[test]
    fn a_stored_row_reads_added_pages_one_to_five() {
        for page in 1..=MAX_ADDED {
            assert_eq!(
                PageChoice::parse(&format!(" added:{page} "), false),
                Some(PageChoice::Added(page))
            );
        }
        for bad in ["added:", "added:0", "added:6", "added:x", "added:300"] {
            assert_eq!(PageChoice::parse(bad, true), None, "{bad}");
        }
    }

    #[test]
    fn the_log_line_names_an_added_page() {
        let rules = SwitchRules {
            on_foot: PageChoice::Added(2),
            ..SwitchRules::default()
        };
        assert!(rules.to_string().contains("on foot your page 2,"));
        assert!(rules.named_pages().contains(&"On Foot"));
    }

    #[test]
    fn manual_mode_reads_its_three_choices() {
        assert_eq!(ManualMode::default(), ManualMode::Stay);
        assert_eq!(ManualMode::parse("stay"), Some(ManualMode::Stay));
        assert_eq!(ManualMode::parse("return"), Some(ManualMode::Return));
        assert_eq!(ManualMode::parse("hold"), Some(ManualMode::Hold));
        assert_eq!(ManualMode::parse("later"), None);
        assert_eq!(DEFAULT_MANUAL_RETURN, Duration::from_secs(30));
    }
}

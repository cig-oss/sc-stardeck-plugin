//! Auto-switches each deck's page from the published game context.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use sd_protocol::{DeviceInfo, DeviceSize, DeviceType};
use tokio::time::{Duration, Instant};

use crate::context::GameContext;
use crate::switching::{ManualMode, Resolution, SwitchRules};

include!(concat!(env!("OUT_DIR"), "/profiles.rs"));

/// How long an install switch waits for its deck's keys before the next deck goes anyway.
pub const INSTALL_SETTLE: Duration = Duration::from_secs(15);

pub const PROFILES_DIR: &str = "profiles";

#[must_use]
pub fn manifest_name(profile: &str) -> String {
    format!("{PROFILES_DIR}/{profile}")
}

/// Every plugin placement in a generated profile carries its page here, zero-based.
pub const SD_PAGE: &str = "sd_page";

/// Every plugin placement in a generated profile carries its profile's name here.
pub const SD_PROFILE: &str = "sd_profile";

/// The generated profile and page a placement sits on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedPage {
    pub profile: String,
    /// Zero-based.
    pub page: u8,
}

#[must_use]
pub fn placed_page(settings: &serde_json::Value) -> Option<PlacedPage> {
    let page = settings
        .get(SD_PAGE)?
        .as_u64()
        .and_then(|page| u8::try_from(page).ok())?;
    let profile = settings.get(SD_PROFILE)?.as_str()?.to_owned();
    Some(PlacedPage { profile, page })
}

/// The first profile of `device_type`, and the zero-based index of `page` in it.
#[must_use]
pub fn page_target(device_type: DeviceType, page: &str) -> Option<(&'static str, u8)> {
    let profile = of_type(DECK_PROFILES, device_type).next()?;
    index_of(profile, page).map(|index| (profile.name, index))
}

/// What a deck reports about itself that decides its profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeckKind {
    pub device_type: DeviceType,
    pub size: DeviceSize,
}

impl From<&DeviceInfo> for DeckKind {
    fn from(info: &DeviceInfo) -> Self {
        Self {
            device_type: info.device_type,
            size: info.size,
        }
    }
}

impl std::fmt::Display for DeckKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let DeviceSize { columns, rows } = self.size;
        write!(f, "{} with {columns}x{rows} keys", self.device_type)
    }
}

fn of_type(
    profiles: &'static [DeckProfile],
    device_type: DeviceType,
) -> impl Iterator<Item = &'static DeckProfile> {
    profiles
        .iter()
        .filter(move |profile| profile.device_type == device_type.0)
}

/// A type with one profile always takes it; a resizable type takes the largest that fits its grid.
fn profile_of(profiles: &'static [DeckProfile], kind: DeckKind) -> Option<&'static DeckProfile> {
    if of_type(profiles, kind.device_type).count() == 1 {
        return of_type(profiles, kind.device_type).next();
    }
    of_type(profiles, kind.device_type)
        .filter(|profile| profile.columns <= kind.size.columns && profile.rows <= kind.size.rows)
        .max_by_key(|profile| profile.columns * profile.rows)
}

/// How `installed_decks` records `profile` on `device`: the bare id means the type's first profile.
fn installed_entry(
    profiles: &'static [DeckProfile],
    device: &str,
    profile: &DeckProfile,
) -> String {
    let first = of_type(profiles, DeviceType(profile.device_type)).next();
    if first.is_some_and(|first| first.name == profile.name) {
        device.to_owned()
    } else {
        format!("{device}/{}", profile.name)
    }
}

/// Page names match without regard to case or surrounding space.
fn index_of(profile: &DeckProfile, page: &str) -> Option<u8> {
    let wanted = page.trim();
    profile
        .pages
        .iter()
        .position(|name| name.trim().eq_ignore_ascii_case(wanted))
        .and_then(|index| u8::try_from(index).ok())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    pub device: String,
    pub profile: &'static str,
    /// Zero-based page in the deck's profile.
    pub page: u8,
}

type Target = (&'static str, u8);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    pub switches: Vec<Switch>,
    pub warnings: Vec<String>,
    /// Pages a deck's profile lacks; the status key shows them as well as the log.
    pub missing_pages: Vec<String>,
}

impl Decision {
    fn is_empty(&self) -> bool {
        self.switches.is_empty() && self.warnings.is_empty() && self.missing_pages.is_empty()
    }
}

fn added_index(profile: &DeckProfile, added: u8) -> Option<u8> {
    u8::try_from(profile.pages.len())
        .ok()?
        .checked_add(added.checked_sub(1)?)
}

fn is_added(profile: &DeckProfile, page: u8) -> bool {
    usize::from(page) >= profile.pages.len()
}

/// How long a grid must hold still before its deck moves: the app reports every size on the way.
const REFIT_SETTLE: Duration = Duration::from_secs(1);

/// A deck left on a profile its new grid no longer picks.
#[derive(Debug)]
struct Refit {
    from: Target,
    /// Live placements from that profile; zero means the player left it.
    placements: usize,
    since: Instant,
    by_hand: bool,
}

/// The page a deck is taken to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shown {
    /// Nothing said yet: the deck may show another profile.
    #[default]
    Unset,
    /// A StarDeck page that its keys do not identify.
    Unknown,
    Page(Target),
}

/// What the rules want of one deck, whatever pages the app has refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Resolved {
    page: Option<Target>,
    official: Option<Target>,
}

/// A deck's state before its last switch, put back if the app refuses that switch.
#[derive(Clone, Copy, Debug, Default)]
struct Before {
    shown: Shown,
    manual: Option<Instant>,
    due: bool,
}

/// Whether the resolved page is forgotten once an official page has arrived in place of an added one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Arrival {
    #[default]
    None,
    Queued,
    Sent,
}

#[derive(Debug)]
struct Deck {
    kind: DeckKind,
    shown: Shown,
    resolved: Option<Resolved>,
    /// The page the rules settle for once refused pages are left out.
    picked: Option<Target>,
    /// The page the plugin last opened by itself, until the player opens another.
    sent: Option<Target>,
    /// When the player last opened a page the rules did not pick.
    manual: Option<Instant>,
    /// Goes to its resolved page on the next pass that may move it.
    force: bool,
    /// Auto switch owes this deck a move; a page the player opens cancels it.
    due: bool,
    /// Whether the missing profile has been warned about.
    warned: bool,
    /// Live placements from the deck's profile; zero means the deck shows another profile.
    placements: usize,
    refit: Option<Refit>,
    /// The plugin switched it, so the app holds back Smart Profiles there until a release.
    switched: bool,
    /// A switch went out and its keys have not settled.
    tracking_page: bool,
    /// The deck is certain to show `shown`: a page tracker saw it open and no key moved since.
    confirmed: bool,
    before: Before,
    /// Added pages this deck does not have.
    refused: BTreeSet<u8>,
    /// Added pages refused since the resolved page last changed.
    declined: BTreeSet<u8>,
    /// A refused page not yet reported as missing.
    unreported: Option<u8>,
    /// An official page already went out in place of the resolved added page.
    entered: bool,
    arrival: Arrival,
    /// The game exited while a page tracker ran, before the deck showed a recognised key.
    releasing: bool,
}

impl Deck {
    fn new(kind: DeckKind, resolved: Option<Resolved>) -> Self {
        Self {
            kind,
            shown: Shown::Unset,
            resolved,
            picked: resolved.and_then(|resolved| resolved.page),
            sent: None,
            manual: None,
            force: false,
            due: false,
            warned: false,
            placements: 0,
            refit: None,
            switched: false,
            tracking_page: false,
            confirmed: false,
            before: Before::default(),
            refused: BTreeSet::new(),
            declined: BTreeSet::new(),
            unreported: None,
            entered: false,
            arrival: Arrival::None,
            releasing: false,
        }
    }

    fn begin(&mut self, target: Target) {
        if !self.tracking_page {
            self.before = Before {
                shown: self.shown,
                manual: self.manual,
                due: self.due,
            };
        }
        self.shown = Shown::Page(target);
    }

    fn begin_unasked(&mut self, target: Target) {
        self.begin(target);
        self.before.manual = None;
        self.before.due = false;
        self.sent = Some(target);
    }

    fn wants_added(&self) -> bool {
        self.resolved
            .is_some_and(|resolved| resolved.page != resolved.official)
    }

    fn place(&mut self, target: Target) {
        self.manual = None;
        self.due = false;
        self.begin_unasked(target);
        self.entered = true;
        self.arrival = if self.wants_added() {
            Arrival::Queued
        } else {
            Arrival::None
        };
    }

    fn end_hold(&mut self) {
        self.manual = None;
        self.before.manual = None;
    }

    fn put_back(&mut self) {
        self.manual = self.before.manual;
        self.due |= self.before.due;
    }

    fn let_go(&mut self) {
        self.shown = Shown::Unset;
        self.end_hold();
        self.due = false;
        self.switched = false;
        self.tracking_page = false;
        self.confirmed = false;
        self.releasing = false;
        self.arrival = Arrival::None;
    }

    fn forget_refusals(&mut self) {
        self.refused.clear();
        self.declined.clear();
        self.unreported = None;
    }

    fn page_opened(&mut self, page: u8) {
        self.refused.remove(&page);
        self.declined.remove(&page);
    }
}

#[derive(Debug)]
pub struct ProfileSupervisor {
    enabled: bool,
    decks: BTreeMap<String, Deck>,
    rules: SwitchRules,
    manual: ManualMode,
    manual_return: Duration,
    /// Device ids that never auto-switch, connected or not.
    decks_off: BTreeSet<String>,
    profiles: &'static [DeckProfile],
    /// The last unfrozen context, so a deck attached later starts from it.
    seen: Option<GameContext>,
    /// Pages each deck's profile lacks that have been warned about.
    warned_pages: BTreeMap<String, BTreeSet<String>>,
    /// The profiles the app is known to hold, as [`installed_entry`] spells them.
    installed: BTreeSet<String>,
    installed_changed: bool,
    on_launch: bool,
    released_late: Vec<String>,
}

impl Default for ProfileSupervisor {
    fn default() -> Self {
        Self {
            enabled: false,
            decks: BTreeMap::new(),
            rules: SwitchRules::default(),
            manual: ManualMode::default(),
            manual_return: crate::switching::DEFAULT_MANUAL_RETURN,
            decks_off: BTreeSet::new(),
            profiles: DECK_PROFILES,
            seen: None,
            warned_pages: BTreeMap::new(),
            installed: BTreeSet::new(),
            installed_changed: false,
            on_launch: true,
            released_late: Vec::new(),
        }
    }
}

/// One deck's answer to a resolution.
struct Answer<'a> {
    resolved: Resolved,
    picked: Option<Target>,
    /// Official pages the profile lacks; a seat page with a fallback there is not missing.
    missing: [Option<&'a str>; 3],
}

fn resolve_on<'a>(
    profile: &DeckProfile,
    resolution: Resolution<'a>,
    skips: impl Fn(u8) -> bool,
) -> Option<Answer<'a>> {
    let Resolution::Pages {
        sub_mode,
        seat,
        seat_fallback,
    } = resolution
    else {
        return None;
    };
    let mut missing = [None; 3];
    let (mut first, mut official, mut picked) = (None, None, None);
    for (row, slot) in [sub_mode, seat, seat_fallback]
        .into_iter()
        .zip(&mut missing)
    {
        if let Some(page) = row.added.and_then(|added| added_index(profile, added)) {
            first.get_or_insert((profile.name, page));
            if !skips(page) {
                picked.get_or_insert((profile.name, page));
            }
        }
        let Some(name) = row.page else {
            continue;
        };
        if let Some(page) = index_of(profile, name) {
            for answer in [&mut first, &mut official, &mut picked] {
                answer.get_or_insert((profile.name, page));
            }
        } else if picked.is_none() {
            *slot = Some(name);
        }
    }
    if picked.is_some() {
        missing[1..].fill(None);
    }
    Some(Answer {
        resolved: Resolved {
            page: first,
            official,
        },
        picked,
        missing,
    })
}

impl ProfileSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Applies `auto_profile_switch`; returns whether it changed. Turning it on moves every deck and ends every hold.
    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        if self.enabled == enabled {
            return false;
        }
        self.enabled = enabled;
        if enabled {
            for deck in self.decks.values_mut() {
                deck.force = true;
                deck.end_hold();
            }
        }
        true
    }

    /// How a page the player opens is treated; a change restarts every return timer, so it moves no deck.
    pub fn set_manual(&mut self, mode: ManualMode, return_after: Duration, now: Instant) {
        if (self.manual, self.manual_return) == (mode, return_after) {
            return;
        }
        self.manual = mode;
        self.manual_return = return_after;
        for deck in self.decks.values_mut() {
            for since in [&mut deck.manual, &mut deck.before.manual] {
                if since.is_some() {
                    *since = Some(now);
                }
            }
        }
    }

    /// Applies the decks that never auto-switch; returns whether that changed. A deck ticked back on moves on the next pass that may move it.
    pub fn set_decks_off(&mut self, off: BTreeSet<String>) -> bool {
        if self.decks_off == off {
            return false;
        }
        for (device, deck) in &mut self.decks {
            if self.decks_off.contains(device) && !off.contains(device) {
                deck.force = true;
                deck.end_hold();
            }
        }
        self.decks_off = off;
        true
    }

    /// Applies the page rows; returns whether they changed. A page renamed away may warn again later.
    pub fn set_rules(&mut self, rules: SwitchRules) -> bool {
        if self.rules == rules {
            return false;
        }
        let named: BTreeSet<&str> = rules.named_pages().into_iter().collect();
        for pages in self.warned_pages.values_mut() {
            pages.retain(|page| named.contains(page.as_str()));
        }
        for deck in self.decks.values_mut() {
            deck.forget_refusals();
        }
        self.rules = rules;
        true
    }

    /// Records an attached deck without switching it; returns whether it is new.
    pub fn attach(&mut self, device: &str, kind: DeckKind) -> bool {
        if self.decks.contains_key(device) {
            return false;
        }
        let resolved = self.resolved_for(kind);
        self.decks
            .insert(device.to_owned(), Deck::new(kind, resolved));
        true
    }

    fn resolved_for(&self, kind: DeckKind) -> Option<Resolved> {
        let profile = profile_of(self.profiles, kind)?;
        resolve_on(profile, self.rules.resolve(&self.seen?), |_| false)
            .map(|answer| answer.resolved)
    }

    /// Takes a known deck's new grid; returns whether its profile changed. Its live placements must then be noted again.
    pub fn resize(&mut self, device: &str, kind: DeckKind, now: Instant) -> bool {
        let resolved = self.resolved_for(kind);
        let Some(deck) = self.decks.get_mut(device) else {
            return false;
        };
        let name = |kind| profile_of(self.profiles, kind).map(|profile| profile.name);
        let (old, new) = (name(deck.kind), name(kind));
        let changed = old != new;
        deck.kind = kind;
        if let Some(refit) = &mut deck.refit {
            refit.since = now;
        }
        if changed {
            let refit = if let Some(old) = old.filter(|_| deck.placements > 0) {
                Some(Refit {
                    from: match deck.shown {
                        Shown::Page(target) => target,
                        Shown::Unset | Shown::Unknown => (old, 0),
                    },
                    placements: 0,
                    since: now,
                    by_hand: deck.manual.is_some(),
                })
            } else {
                deck.refit.take().map(|refit| Refit {
                    placements: 0,
                    ..refit
                })
            };
            *deck = Deck {
                refit,
                force: deck.force,
                switched: deck.switched,
                ..Deck::new(kind, resolved)
            };
            self.warned_pages.remove(device);
        }
        changed
    }

    /// Moves each deck whose new grid has settled to the page it showed, in the profile that fits.
    pub fn refits(&mut self, now: Instant) -> Vec<Switch> {
        let mut switches = Vec::new();
        for (device, deck) in &mut self.decks {
            let Some(profile) = profile_of(self.profiles, deck.kind) else {
                continue;
            };
            let Some(Refit {
                from: (name, page),
                placements,
                by_hand,
                ..
            }) = deck
                .refit
                .take_if(|refit| now.saturating_duration_since(refit.since) >= REFIT_SETTLE)
            else {
                continue;
            };
            if placements == 0 || deck.shown != Shown::Unset {
                continue;
            }
            let same_page = self
                .profiles
                .iter()
                .find(|old| old.name == name)
                .and_then(|old| old.pages.get(usize::from(page)))
                .and_then(|page| index_of(profile, page))
                .map(|page| (profile.name, page));
            let target = match same_page {
                Some(target) if by_hand || !deck.wants_added() => {
                    deck.begin(target);
                    note_manual(deck, target, now);
                    target
                }
                same_page => {
                    let target =
                        same_page.unwrap_or_else(|| entry_page(&self.rules, profile, deck));
                    deck.place(target);
                    target
                }
            };
            switches.push(Switch {
                device: device.clone(),
                profile: target.0,
                page: target.1,
            });
        }
        switches
    }

    /// Forgets a deck without switching; returns whether it was known.
    pub fn detach(&mut self, device: &str) -> bool {
        self.decks.remove(device).is_some()
    }

    pub fn attached(&self) -> usize {
        self.decks.len()
    }

    pub fn switchable(&self) -> usize {
        self.decks
            .values()
            .filter(|deck| profile_of(self.profiles, deck.kind).is_some())
            .count()
    }

    /// The name of the profile `device` switches to.
    pub fn profile_name(&self, device: &str) -> Option<&'static str> {
        let deck = self.decks.get(device)?;
        profile_of(self.profiles, deck.kind).map(|profile| profile.name)
    }

    pub fn set_installed(&mut self, ids: BTreeSet<String>) {
        self.installed = ids;
    }

    pub fn installed(&self) -> &BTreeSet<String> {
        &self.installed
    }

    /// Whether a deck joined [`Self::installed`] since the last call.
    pub fn take_installed_change(&mut self) -> bool {
        std::mem::take(&mut self.installed_changed)
    }

    /// Applies `profile_on_launch`.
    pub fn set_on_launch(&mut self, on: bool) {
        self.on_launch = on;
    }

    fn record_installed(&mut self, device: &str, profile: &DeckProfile) -> bool {
        let entry = installed_entry(self.profiles, device, profile);
        let added = self.installed.insert(entry);
        self.installed_changed |= added;
        added
    }

    /// Every deck with a profile, to its resolved page or else its on-foot page.
    pub fn install_switches(&mut self) -> Vec<Switch> {
        let mut switches = Vec::new();
        for (device, deck) in &mut self.decks {
            let Some(profile) = profile_of(self.profiles, deck.kind) else {
                continue;
            };
            let target = entry_page(&self.rules, profile, deck);
            deck.place(target);
            switches.push(Switch {
                device: device.clone(),
                profile: target.0,
                page: target.1,
            });
        }
        switches
    }

    /// Records that a switch went out to `device`.
    pub fn note_sent(&mut self, device: &str) {
        if let Some(deck) = self.decks.get_mut(device) {
            deck.switched = true;
            deck.tracking_page = true;
            if deck.arrival == Arrival::Queued {
                deck.arrival = Arrival::Sent;
            }
        }
    }

    /// Ends the plugin's hold on every deck; returns those to send back now. See [`Self::take_released_late`].
    pub fn release(&mut self) -> Vec<String> {
        let mut released = Vec::new();
        for (device, deck) in &mut self.decks {
            if !deck.switched {
                continue;
            }
            // A deck already elsewhere has StarDeck as its previous profile.
            if deck.placements > 0 {
                deck.let_go();
                released.push(device.clone());
            } else {
                deck.releasing = deck.tracking_page;
                deck.switched = deck.tracking_page;
            }
        }
        released
    }

    /// The decks whose release waited for a page tracker that ended on StarDeck.
    pub fn take_released_late(&mut self) -> Vec<String> {
        std::mem::take(&mut self.released_late)
    }

    /// Moves each enabled, installed deck that shows another profile onto its StarDeck profile.
    pub fn launch_switches(&mut self) -> LaunchPlan {
        for deck in self.decks.values_mut() {
            deck.forget_refusals();
            deck.releasing = false;
            if deck.shown == Shown::Unset {
                deck.resolved = None;
            }
        }
        let mut plan = LaunchPlan::default();
        if !(self.enabled && self.on_launch) {
            return plan;
        }
        for (device, deck) in &mut self.decks {
            let Some(profile) = profile_of(self.profiles, deck.kind) else {
                continue;
            };
            if self.decks_off.contains(device) {
                continue;
            }
            if !self
                .installed
                .contains(&installed_entry(self.profiles, device, profile))
            {
                plan.not_installed.push(device.clone());
                continue;
            }
            if deck.placements > 0 {
                continue;
            }
            let target = on_foot_page(&self.rules, profile);
            deck.resolved = None;
            deck.place(target);
            plan.switches.push(Switch {
                device: device.clone(),
                profile: target.0,
                page: target.1,
            });
        }
        plan
    }

    /// One pass over the published context; `Some` when a deck moves or a warning is due.
    pub fn observe(&mut self, context: &GameContext, now: Instant) -> Option<Decision> {
        if context.flags.freezes() {
            return None;
        }
        self.seen = Some(*context);
        let resolution = self.rules.resolve(context);
        let mut decision = Decision::default();

        for (device, deck) in &mut self.decks {
            let switching = self.enabled && !self.decks_off.contains(device);
            let Some(profile) = profile_of(self.profiles, deck.kind) else {
                if switching && !deck.warned {
                    deck.warned = true;
                    decision.warnings.push(format!(
                        "this build ships no profiles for {}, so deck {device} is left on the \
                         profile it is showing",
                        deck.kind
                    ));
                }
                continue;
            };

            if switching {
                if let Some(page) = deck.unreported.take() {
                    decision.missing_pages.push(format!(
                        "the `{}` profile on deck {device} has no page {}, so auto switch does \
                         not go to it",
                        profile.name,
                        u16::from(page) + 1
                    ));
                }
            }

            let answer = |deck: &Deck| {
                resolve_on(profile, resolution, |page| {
                    deck.refused.contains(&page) || deck.declined.contains(&page)
                })
            };
            let Some(mut wanted) = answer(deck) else {
                continue;
            };
            let mut changed =
                deck.resolved.map(|resolved| resolved.page) != Some(wanted.resolved.page);
            if changed {
                deck.entered &= deck.resolved.is_none() && deck.sent == wanted.resolved.official;
                if !deck.declined.is_empty() {
                    deck.declined.clear();
                    wanted = answer(deck).unwrap_or(wanted);
                }
            }
            let Answer {
                resolved,
                picked,
                missing,
            } = wanted;
            // A refused page keeps the resolved page, so only the fallback shows that the row changed.
            changed |=
                picked != resolved.page && deck.picked != resolved.page && deck.picked != picked;
            deck.resolved = Some(resolved);
            deck.picked = picked;

            if switching {
                for page in missing.into_iter().flatten() {
                    let warned = self
                        .warned_pages
                        .get(device)
                        .is_some_and(|pages| pages.contains(page));
                    if !warned {
                        self.warned_pages
                            .entry(device.clone())
                            .or_default()
                            .insert(page.to_owned());
                        decision.missing_pages.push(format!(
                            "the `{}` profile has no page called `{page}` (its pages: {}), so \
                             deck {device} does not go to it",
                            profile.name,
                            profile.pages.join(", ")
                        ));
                    }
                }
            }

            let returning = self.manual == ManualMode::Return
                && deck.manual.is_some_and(|since| {
                    now.saturating_duration_since(since) >= self.manual_return
                });
            let held = self.manual == ManualMode::Hold && deck.manual.is_some();
            if switching && changed && held && deck.tracking_page && deck.before.manual.is_none() {
                deck.before.due = true;
            }
            if !(switching && (deck.force || deck.due || returning || (changed && !held))) {
                continue;
            }
            deck.force = false;
            let due = std::mem::take(&mut deck.due);
            deck.end_hold();
            let Some(mut target) = picked else {
                continue;
            };
            // An unconfirmed deck may already show the page it refused, so its fallback goes out regardless.
            let unsure = due && !deck.confirmed && !deck.declined.is_empty();
            if deck.shown == Shown::Page(target) && !unsure {
                deck.before.due |= deck.tracking_page;
                continue;
            }
            if is_added(profile, target.1) {
                if deck.tracking_page {
                    deck.due = true;
                    continue;
                }
                if deck.placements == 0 {
                    deck.due = true;
                    let entered = std::mem::replace(&mut deck.entered, true);
                    match resolved.official.filter(|_| !entered) {
                        Some(official) => target = official,
                        None => continue,
                    }
                }
            }
            deck.begin_unasked(target);
            decision.switches.push(Switch {
                device: device.clone(),
                profile: target.0,
                page: target.1,
            });
        }

        (!decision.is_empty()).then_some(decision)
    }
}

fn entry_page(rules: &SwitchRules, profile: &DeckProfile, deck: &Deck) -> Target {
    match deck.resolved {
        Some(Resolved {
            official: Some((name, page)),
            ..
        }) if name == profile.name => (name, page),
        _ => on_foot_page(rules, profile),
    }
}

fn on_foot_page(rules: &SwitchRules, profile: &DeckProfile) -> Target {
    let page = rules
        .on_foot_row()
        .page
        .and_then(|name| index_of(profile, name))
        .unwrap_or(0);
    (profile.name, page)
}

/// The decks a game launch moves, and the decks skipped because their profile may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchPlan {
    pub switches: Vec<Switch>,
    pub not_installed: Vec<String>,
}

/// What a placement's appearance told the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageNote {
    pub page_changed: bool,
    pub newly_installed: bool,
}

/// Where a Profile Navigation key sends its deck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTarget {
    /// Zero-based.
    Page(u8),
    Home,
    Previous,
    Next,
}

/// The page a deck shows within its StarDeck profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageView {
    pub profile: &'static str,
    /// Zero-based; `None` while the deck shows a page the plugin cannot identify.
    pub current: Option<u8>,
    pub names: &'static [&'static str],
}

impl PageView {
    /// The official page before or after the current one; `None` from an added or unknown page.
    #[must_use]
    pub fn step(&self, back: bool) -> Option<u8> {
        let count = u8::try_from(self.names.len()).ok()?;
        let current = self.current.filter(|page| *page < count)?;
        Some((current + if back { count - 1 } else { 1 }) % count)
    }
}

/// What a finished page tracker says about its deck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The requested page shows.
    Opened,
    /// The app refused the switch; `pressed` when a page key asked for it.
    Refused { pressed: bool },
    /// The deck shows the page its keys name, if any.
    Unclear(Option<u8>),
    /// The player turned the page while the tracker ran; the keys name this page, if any.
    Turned(Option<u8>),
}

impl ProfileSupervisor {
    /// What each attached deck shows; a deck not yet switched is taken to be on its first page.
    #[must_use]
    pub fn page_views(&self) -> BTreeMap<String, PageView> {
        self.decks
            .iter()
            .filter_map(|(device, deck)| {
                let profile = profile_of(self.profiles, deck.kind)?;
                let current = match deck.shown {
                    Shown::Page((name, page)) if name == profile.name => Some(page),
                    Shown::Unknown => None,
                    _ => Some(0),
                };
                Some((
                    device.clone(),
                    PageView {
                        profile: profile.name,
                        current,
                        names: profile.pages,
                    },
                ))
            })
            .collect()
    }

    /// How many official pages the deck's profile has; the first added page has this index.
    #[must_use]
    pub fn official_pages(&self, device: &str) -> Option<u8> {
        let deck = self.decks.get(device)?;
        u8::try_from(profile_of(self.profiles, deck.kind)?.pages.len()).ok()
    }

    /// Whether the deck shows a recognised key.
    #[must_use]
    pub fn shows_stardeck(&self, device: &str) -> bool {
        self.decks
            .get(device)
            .is_some_and(|deck| deck.placements > 0)
    }

    /// Settles a deck once the tracker of `page` ends; returns whether its page view changed.
    pub fn page_tracking_ended(
        &mut self,
        device: &str,
        page: u8,
        outcome: Outcome,
        now: Instant,
    ) -> bool {
        let Some(deck) = self.decks.get_mut(device) else {
            return false;
        };
        let Some(profile) = profile_of(self.profiles, deck.kind) else {
            return false;
        };
        if !std::mem::take(&mut deck.tracking_page) {
            return false;
        }
        let was = deck.shown;
        let named = |page: Option<u8>| {
            page.map_or(Shown::Unknown, |page| Shown::Page((profile.name, page)))
        };
        match outcome {
            Outcome::Opened => {
                deck.shown = named(Some(page));
                deck.confirmed = deck.placements > 0;
                deck.page_opened(page);
            }
            Outcome::Refused { pressed } => {
                deck.shown = deck.before.shown;
                deck.put_back();
                if !pressed && is_added(profile, page) {
                    deck.declined.insert(page);
                    deck.due = true;
                    if deck.confirmed && deck.refused.insert(page) {
                        deck.unreported = Some(page);
                    }
                }
            }
            Outcome::Unclear(shows) => {
                deck.shown = named(shows);
                deck.confirmed = false;
                if shows != Some(page) {
                    deck.put_back();
                }
                if let Some(shows) = shows {
                    deck.page_opened(shows);
                }
            }
            Outcome::Turned(shows) => {
                deck.shown = named(shows);
                deck.confirmed = false;
                match shows {
                    Some(shows) => {
                        deck.page_opened(shows);
                        note_manual(deck, (profile.name, shows), now);
                    }
                    None => hold(deck, now),
                }
            }
        }
        if std::mem::take(&mut deck.releasing) {
            if deck.placements > 0 {
                deck.let_go();
                self.released_late.push(device.to_owned());
            } else {
                deck.switched = false;
            }
        }
        deck.shown != was
    }

    /// Counts a placement from the deck's profile and, unless a tracker runs, takes its page as the deck's.
    pub fn note_page(&mut self, device: &str, placed: &PlacedPage, now: Instant) -> PageNote {
        let profiles = self.profiles;
        let Some(deck) = self.decks.get_mut(device) else {
            return PageNote::default();
        };
        let Some(profile) = profile_of(profiles, deck.kind) else {
            return PageNote::default();
        };
        deck.confirmed &= deck.tracking_page;
        if placed.profile != profile.name {
            if let Some(refit) = deck.refit.as_mut().filter(|r| r.from.0 == placed.profile) {
                refit.placements += 1;
                refit.from.1 = placed.page;
            }
            return PageNote::default();
        }
        deck.placements += 1;
        if deck.arrival == Arrival::Sent {
            deck.arrival = Arrival::None;
            deck.resolved = None;
        }
        let page_changed = !deck.tracking_page && note_shown(deck, profile, placed.page, now);
        PageNote {
            page_changed,
            newly_installed: self.record_installed(device, profile),
        }
    }

    /// Uncounts a placement from the deck's profile.
    pub fn note_gone(&mut self, device: &str, placed: &PlacedPage) {
        let Some(deck) = self.decks.get_mut(device) else {
            return;
        };
        deck.confirmed &= deck.tracking_page;
        if profile_of(self.profiles, deck.kind)
            .is_some_and(|profile| placed.profile == profile.name)
        {
            deck.placements = deck.placements.saturating_sub(1);
        } else if let Some(refit) = deck.refit.as_mut().filter(|r| r.from.0 == placed.profile) {
            refit.placements = refit.placements.saturating_sub(1);
        }
    }

    /// Moves `device` within its StarDeck profile, even to the page it shows; `None` when it has none.
    pub fn navigate(&mut self, device: &str, to: NavTarget, now: Instant) -> Option<Switch> {
        let view = *self.page_views().get(device)?;
        let count = u8::try_from(view.names.len())
            .ok()
            .filter(|count| *count > 0)?;
        let page = match to {
            NavTarget::Page(page) => page,
            NavTarget::Home => 0,
            NavTarget::Previous => view.step(true).unwrap_or(count - 1),
            NavTarget::Next => view.step(false).unwrap_or(0),
        };
        let deck = self.decks.get_mut(device)?;
        // TODO(verify): switchToProfile to the current page leaves an open folder.
        let shown = (view.profile, page);
        deck.begin(shown);
        deck.sent = None;
        deck.releasing = false;
        note_manual(deck, shown, now);
        Some(Switch {
            device: device.to_owned(),
            profile: view.profile,
            page,
        })
    }
}

fn note_shown(deck: &mut Deck, profile: &DeckProfile, page: u8, now: Instant) -> bool {
    deck.page_opened(page);
    let shown = (profile.name, page);
    let previous = std::mem::replace(&mut deck.shown, Shown::Page(shown));
    if previous == Shown::Page(shown) {
        return false;
    }
    if previous != Shown::Unset {
        note_manual(deck, shown, now);
    }
    true
}

/// A page that neither the rules nor the plugin picked starts a manual hold; any other ends one.
fn note_manual(deck: &mut Deck, shown: Target, now: Instant) {
    let resolved = deck.resolved.and_then(|resolved| resolved.page);
    let fallback = resolved.and(deck.picked);
    if [resolved, fallback, deck.sent].contains(&Some(shown)) {
        deck.manual = None;
    } else {
        hold(deck, now);
    }
}

fn hold(deck: &mut Deck, now: Instant) {
    deck.manual = Some(now);
    deck.sent = None;
    deck.due = false;
}

/// Install switches, sent one deck at a time: the app refuses an import while another runs.
#[derive(Debug, Default)]
pub struct InstallQueue {
    pending: VecDeque<Switch>,
    waiting: Option<(String, Instant)>,
}

impl InstallQueue {
    /// Replaces any queue in progress; returns the first switch to send.
    pub fn start(&mut self, switches: Vec<Switch>, now: Instant) -> Option<Switch> {
        self.pending = switches.into();
        self.waiting = None;
        self.next(now)
    }

    /// A key appeared on `device`; returns the next switch once the awaited deck has landed.
    pub fn appeared(&mut self, device: &str, now: Instant) -> Option<Switch> {
        match &self.waiting {
            Some((awaited, _)) if awaited == device => self.next(now),
            _ => None,
        }
    }

    /// Returns the next switch once the awaited deck has had [`INSTALL_SETTLE`] to land.
    pub fn tick(&mut self, now: Instant) -> Option<Switch> {
        match &self.waiting {
            Some((_, since)) if now.duration_since(*since) >= INSTALL_SETTLE => self.next(now),
            _ => None,
        }
    }

    fn next(&mut self, now: Instant) -> Option<Switch> {
        let switch = self.pending.pop_front();
        self.waiting = switch.as_ref().map(|switch| (switch.device.clone(), now));
        switch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Flags, OperatorMode, Regime, Role, Seat};
    use crate::switching::{ManualMode, PageChoice};

    const DECK_A: &str = "DEVICE0000000000000000000000000";
    const DECK_B: &str = "DEVICE1111111111111111111111111";

    const fn kind(device_type: u32, columns: u32, rows: u32) -> DeckKind {
        DeckKind {
            device_type: DeviceType(device_type),
            size: DeviceSize { columns, rows },
        }
    }

    const UNKNOWN: DeckKind = kind(200, 5, 3);
    const FULL: DeckKind = kind(12, 3, 4);
    const SMALL: DeckKind = kind(7, 4, 2);
    const MID: DeckKind = kind(0, 5, 3);
    const PLUS: DeckKind = kind(7, 4, 2);
    const MOBILE: u32 = 3;
    const VIRTUAL: u32 = 11;

    static TEST_PROFILES: &[DeckProfile] = &[
        DeckProfile {
            id: "full",
            name: "StarDeck Full",
            device_type: 12,
            columns: 3,
            rows: 4,
            pages: &[
                "Flight",
                "Ship",
                "Ship Weapons",
                "Ship IFCS",
                "On Foot",
                "Social",
                "Mining",
                "Salvage",
                "Scanning",
            ],
            labels: &[
                "PILOT", "SHIP", "WPN", "IFCS", "SELF", "SOCIAL", "MINE", "SALV", "SCAN",
            ],
        },
        DeckProfile {
            id: "small",
            name: "StarDeck Small",
            device_type: 7,
            columns: 4,
            rows: 2,
            pages: &["Flight", "On Foot", "Mining"],
            labels: &["PILOT", "SELF", "MINE"],
        },
        DeckProfile {
            id: "mid",
            name: "StarDeck Mid",
            device_type: 0,
            columns: 5,
            rows: 3,
            pages: &["Flight", "Ship", "On Foot"],
            labels: &["PILOT", "SHIP", "SELF"],
        },
    ];

    const FLIGHT: Target = ("StarDeck Full", 0);
    const SHIP: Target = ("StarDeck Full", 1);
    const ON_FOOT: Target = ("StarDeck Full", 4);
    const MINING: Target = ("StarDeck Full", 6);
    const SALVAGE: Target = ("StarDeck Full", 7);
    const SCANNING: Target = ("StarDeck Full", 8);

    fn supervisor_with(decks: &[(&str, DeckKind)]) -> ProfileSupervisor {
        let mut supervisor = ProfileSupervisor {
            profiles: TEST_PROFILES,
            ..ProfileSupervisor::default()
        };
        supervisor.set_enabled(true);
        for (device, kind) in decks {
            supervisor.attach(device, *kind);
        }
        supervisor
    }

    fn armed() -> ProfileSupervisor {
        supervisor_with(&[(DECK_A, FULL)])
    }

    fn context(regime: Regime, seat: Option<Seat>) -> GameContext {
        GameContext {
            regime,
            seat,
            flags: Flags::default(),
        }
    }

    fn pilot(mode: OperatorMode) -> GameContext {
        context(
            Regime::VehicleAtmo,
            Some(Seat {
                role: Role::Pilot,
                operator: Some(mode),
            }),
        )
    }

    fn crew(mode: OperatorMode) -> GameContext {
        context(
            Regime::VehicleAtmo,
            Some(Seat {
                role: Role::Crew,
                operator: Some(mode),
            }),
        )
    }

    fn gunner() -> GameContext {
        context(
            Regime::VehicleSpace,
            Some(Seat {
                role: Role::Gunner,
                operator: None,
            }),
        )
    }

    fn flying() -> GameContext {
        pilot(OperatorMode::Flight)
    }

    fn in_space() -> GameContext {
        GameContext {
            regime: Regime::VehicleSpace,
            ..flying()
        }
    }

    fn walking() -> GameContext {
        context(Regime::OnFoot, None)
    }

    fn floating() -> GameContext {
        context(Regime::Eva, None)
    }

    fn unknown() -> GameContext {
        context(Regime::Unknown, None)
    }

    fn observe_all(supervisor: &mut ProfileSupervisor, contexts: &[GameContext]) -> Vec<Decision> {
        let now = Instant::now();
        contexts
            .iter()
            .filter_map(|context| supervisor.observe(context, now))
            .collect()
    }

    fn targets(decisions: &[Decision]) -> Vec<Target> {
        decisions
            .iter()
            .flat_map(|decision| &decision.switches)
            .map(|switch| (switch.profile, switch.page))
            .collect()
    }

    fn devices(decisions: &[Decision]) -> Vec<&str> {
        decisions
            .iter()
            .flat_map(|decision| &decision.switches)
            .map(|switch| switch.device.as_str())
            .collect()
    }

    fn walk(supervisor: &mut ProfileSupervisor, contexts: &[GameContext]) -> Vec<Target> {
        targets(&observe_all(supervisor, contexts))
    }

    fn turn(supervisor: &mut ProfileSupervisor, device: &str, to: NavTarget) -> Option<Switch> {
        supervisor.navigate(device, to, Instant::now())
    }

    fn report(supervisor: &mut ProfileSupervisor, device: &str, placed: &PlacedPage) -> bool {
        supervisor
            .note_page(device, placed, Instant::now())
            .page_changed
    }

    fn on_full(page: u8) -> PlacedPage {
        PlacedPage {
            profile: "StarDeck Full".to_owned(),
            page,
        }
    }

    fn switch_for(device: &str) -> Switch {
        Switch {
            device: device.to_owned(),
            profile: "StarDeck Galleon",
            page: 0,
        }
    }

    #[test]
    fn install_queue_sends_the_next_deck_only_after_the_last_one_shows_keys() {
        let now = Instant::now();
        let mut queue = InstallQueue::default();
        assert_eq!(
            queue.start(vec![switch_for(DECK_A), switch_for(DECK_B)], now),
            Some(switch_for(DECK_A))
        );
        assert_eq!(queue.appeared(DECK_B, now), None);
        assert_eq!(queue.tick(now + INSTALL_SETTLE / 2), None);
        assert_eq!(queue.appeared(DECK_A, now), Some(switch_for(DECK_B)));
        assert_eq!(queue.appeared(DECK_B, now), None);
        assert_eq!(queue.tick(now + INSTALL_SETTLE * 2), None);
    }

    #[test]
    fn install_queue_moves_on_when_a_deck_never_shows_keys() {
        let now = Instant::now();
        let mut queue = InstallQueue::default();
        let _ = queue.start(vec![switch_for(DECK_A), switch_for(DECK_B)], now);
        assert_eq!(queue.tick(now + INSTALL_SETTLE), Some(switch_for(DECK_B)));
    }

    #[test]
    fn the_first_context_moves_the_deck_to_its_page() {
        assert_eq!(walk(&mut armed(), &[walking()]), vec![ON_FOOT]);
        assert_eq!(walk(&mut armed(), &[flying()]), vec![FLIGHT]);
    }

    #[test]
    fn moving_between_atmosphere_and_space_moves_no_deck() {
        assert_eq!(
            walk(&mut armed(), &[flying(), in_space(), flying(), in_space()]),
            vec![FLIGHT]
        );
    }

    #[test]
    fn an_airlock_and_a_brief_unknown_move_no_deck() {
        assert_eq!(
            walk(
                &mut armed(),
                &[walking(), floating(), unknown(), walking(), floating()]
            ),
            vec![ON_FOOT]
        );
    }

    #[test]
    fn a_sub_mode_replaces_the_seat_page_and_leaving_it_returns() {
        use OperatorMode as Mode;
        let contexts = [
            flying(),
            pilot(Mode::Mining),
            pilot(Mode::Flight),
            pilot(Mode::Salvage),
            pilot(Mode::Scanning),
            pilot(Mode::Combat),
        ];
        assert_eq!(
            walk(&mut armed(), &contexts),
            vec![FLIGHT, MINING, FLIGHT, SALVAGE, SCANNING, FLIGHT]
        );
    }

    #[test]
    fn operator_changes_between_other_modes_never_switch() {
        use OperatorMode as Mode;
        let contexts: Vec<GameContext> = [
            Mode::Inactive,
            Mode::Flight,
            Mode::Combat,
            Mode::Turret,
            Mode::Missile,
            Mode::QuantumNavigation,
            Mode::Refuel,
        ]
        .into_iter()
        .map(pilot)
        .collect();
        assert_eq!(walk(&mut armed(), &contexts), vec![FLIGHT]);
    }

    #[test]
    fn a_crew_seat_takes_sub_modes_only_while_the_option_is_on() {
        use OperatorMode as Mode;
        let contexts = [crew(Mode::Turret), crew(Mode::Mining), crew(Mode::Turret)];
        assert_eq!(walk(&mut armed(), &contexts), vec![SHIP, MINING, SHIP]);

        let mut supervisor = armed();
        supervisor.set_rules(SwitchRules {
            submodes_from_crew: false,
            ..SwitchRules::default()
        });
        assert_eq!(walk(&mut supervisor, &contexts), vec![SHIP]);
    }

    #[test]
    fn dont_switch_leaves_the_deck_on_a_seat_row_and_keeps_the_seat_page_on_a_sub_mode_row() {
        let mut supervisor = armed();
        supervisor.set_rules(SwitchRules {
            on_foot: PageChoice::DontSwitch,
            mining: PageChoice::DontSwitch,
            ..SwitchRules::default()
        });
        assert_eq!(
            walk(
                &mut supervisor,
                &[flying(), walking(), pilot(OperatorMode::Mining)]
            ),
            vec![FLIGHT]
        );
    }

    #[test]
    fn a_missing_sub_mode_page_keeps_the_seat_page_and_warns_once() {
        let mut supervisor = supervisor_with(&[(DECK_A, SMALL)]);
        let decisions = observe_all(
            &mut supervisor,
            &[
                flying(),
                pilot(OperatorMode::Salvage),
                flying(),
                pilot(OperatorMode::Salvage),
            ],
        );
        assert_eq!(targets(&decisions), vec![("StarDeck Small", 0)]);
        let missing: Vec<&String> = decisions
            .iter()
            .flat_map(|decision| &decision.missing_pages)
            .collect();
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert!(
            missing[0].contains("no page called `Salvage`"),
            "{}",
            missing[0]
        );
    }

    #[test]
    fn a_missing_seat_page_stays_put_and_warns_again_only_after_its_setting_changes() {
        let cockpit = || SwitchRules {
            pilot: PageChoice::Page("Cockpit".to_owned()),
            ..SwitchRules::default()
        };
        let warnings = |decisions: &[Decision]| -> usize {
            decisions
                .iter()
                .map(|decision| decision.missing_pages.len())
                .sum()
        };

        let mut supervisor = supervisor_with(&[(DECK_A, SMALL)]);
        supervisor.set_rules(cockpit());
        let decisions = observe_all(&mut supervisor, &[walking(), flying(), walking(), flying()]);
        assert_eq!(targets(&decisions), vec![("StarDeck Small", 1)]);
        assert_eq!(warnings(&decisions), 1);

        supervisor.set_rules(SwitchRules::default());
        supervisor.set_rules(cockpit());
        assert_eq!(warnings(&observe_all(&mut supervisor, &[flying()])), 1);
    }

    fn missing(decisions: &[Decision]) -> Vec<&str> {
        decisions
            .iter()
            .flat_map(|decision| &decision.missing_pages)
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn gunner_on_a_deck_without_ship_weapons_takes_the_crew_page() {
        let mut supervisor = supervisor_with(&[(DECK_A, MID), (DECK_B, FULL)]);
        let decisions = observe_all(&mut supervisor, &[walking(), gunner()]);
        assert_eq!(
            targets(&decisions),
            vec![
                ("StarDeck Mid", 2),
                ON_FOOT,
                ("StarDeck Mid", 1),
                ("StarDeck Full", 2)
            ]
        );
        assert!(missing(&decisions).is_empty(), "{:?}", missing(&decisions));
    }

    #[test]
    fn gunner_on_a_deck_without_either_page_stays_put() {
        let mut supervisor = supervisor_with(&[(DECK_A, SMALL)]);
        let decisions = observe_all(&mut supervisor, &[walking(), gunner(), walking(), gunner()]);
        assert_eq!(targets(&decisions), vec![("StarDeck Small", 1)]);
        let warned = missing(&decisions);
        assert_eq!(warned.len(), 2, "{warned:?}");
        assert!(
            warned[0].contains("no page called `Ship Weapons`"),
            "{}",
            warned[0]
        );
        assert!(warned[1].contains("no page called `Ship`"), "{}", warned[1]);
    }

    #[test]
    fn a_freezing_flag_moves_no_deck_and_paused_or_stale_do_not_freeze() {
        let none = Flags::default();
        for flags in [
            Flags { dead: true, ..none },
            Flags {
                loading: true,
                ..none
            },
            Flags { menu: true, ..none },
            Flags {
                offline: true,
                ..none
            },
        ] {
            let mut supervisor = armed();
            assert_eq!(
                walk(
                    &mut supervisor,
                    &[walking(), GameContext { flags, ..flying() }]
                ),
                vec![ON_FOOT],
                "{flags:?}"
            );
            assert_eq!(
                walk(&mut supervisor, &[flying()]),
                vec![FLIGHT],
                "{flags:?} lifted"
            );
        }
        for flags in [
            Flags {
                paused: true,
                ..none
            },
            Flags {
                stale: true,
                ..none
            },
        ] {
            assert_eq!(
                walk(
                    &mut armed(),
                    &[walking(), GameContext { flags, ..flying() }]
                ),
                vec![ON_FOOT, FLIGHT],
                "{flags:?}"
            );
        }
    }

    #[test]
    fn a_page_row_change_moves_only_decks_whose_resolved_page_changed() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, SMALL)]);
        let _ = walk(&mut supervisor, &[walking()]);

        assert!(supervisor.set_rules(SwitchRules {
            mining: PageChoice::Page("Salvage".to_owned()),
            ..SwitchRules::default()
        }));
        assert!(supervisor.observe(&walking(), Instant::now()).is_none());

        assert!(supervisor.set_rules(SwitchRules {
            on_foot: PageChoice::Page("Social".to_owned()),
            ..SwitchRules::default()
        }));
        let decision = supervisor
            .observe(&walking(), Instant::now())
            .expect("deck A moves");
        assert_eq!(devices(std::slice::from_ref(&decision)), vec![DECK_A]);
        assert_eq!(decision.missing_pages.len(), 1, "deck B has no Social page");
    }

    #[test]
    fn auto_switch_off_moves_nothing_and_back_on_moves_every_deck() {
        let mut supervisor = armed();
        let _ = walk(&mut supervisor, &[flying()]);
        assert!(turn(&mut supervisor, DECK_A, NavTarget::Page(1)).is_some());

        assert!(supervisor.set_enabled(false));
        assert!(walk(&mut supervisor, &[walking(), in_space()]).is_empty());

        assert!(supervisor.set_enabled(true));
        assert!(!supervisor.set_enabled(true), "the change is edge-reported");
        assert_eq!(walk(&mut supervisor, &[in_space()]), vec![FLIGHT]);
    }

    #[test]
    fn auto_switch_turned_on_during_a_freeze_or_no_opinion_moves_on_the_first_resolved_pass() {
        let frozen = |context: GameContext| GameContext {
            flags: Flags {
                loading: true,
                ..Flags::default()
            },
            ..context
        };
        let mut supervisor = armed();
        let _ = walk(&mut supervisor, &[flying()]);
        assert!(supervisor.set_enabled(false));
        assert!(walk(&mut supervisor, &[walking()]).is_empty());
        assert!(supervisor.set_enabled(true));
        assert!(walk(&mut supervisor, &[frozen(walking()), unknown()]).is_empty());
        assert_eq!(walk(&mut supervisor, &[walking()]), vec![ON_FOOT]);
        assert!(walk(&mut supervisor, &[walking()]).is_empty(), "once");
    }

    #[test]
    fn a_rules_change_during_a_freeze_applies_after_it_ends() {
        let frozen = GameContext {
            flags: Flags {
                dead: true,
                ..Flags::default()
            },
            ..walking()
        };
        let mut supervisor = armed();
        let _ = walk(&mut supervisor, &[walking(), frozen]);
        assert!(supervisor.set_rules(SwitchRules {
            on_foot: PageChoice::Page("Social".to_owned()),
            ..SwitchRules::default()
        }));
        assert!(walk(&mut supervisor, &[frozen]).is_empty());
        assert_eq!(
            walk(&mut supervisor, &[walking()]),
            vec![("StarDeck Full", 5)]
        );
    }

    #[test]
    fn no_page_is_reported_missing_while_auto_switch_is_off() {
        let mut supervisor = supervisor_with(&[(DECK_A, SMALL), (DECK_B, UNKNOWN)]);
        supervisor.set_rules(SwitchRules {
            pilot: PageChoice::Page("Ship".to_owned()),
            ..SwitchRules::default()
        });
        supervisor.set_enabled(false);
        assert!(observe_all(&mut supervisor, &[flying(), walking(), flying()]).is_empty());

        supervisor.set_enabled(true);
        let decisions = observe_all(&mut supervisor, &[flying()]);
        let missing: usize = decisions.iter().map(|d| d.missing_pages.len()).sum();
        let warnings: usize = decisions.iter().map(|d| d.warnings.len()).sum();
        assert_eq!((missing, warnings), (1, 1), "{decisions:?}");
    }

    #[test]
    fn a_page_opened_by_hand_stays_until_the_resolved_page_changes() {
        let mut supervisor = armed();
        let _ = walk(&mut supervisor, &[flying()]);
        assert!(turn(&mut supervisor, DECK_A, NavTarget::Page(1)).is_some());
        assert!(walk(&mut supervisor, &[in_space(), flying()]).is_empty());
        assert_eq!(walk(&mut supervisor, &[walking()]), vec![ON_FOOT]);
    }

    #[test]
    fn a_deck_attached_mid_session_waits_for_the_next_change() {
        let mut supervisor = armed();
        let _ = walk(&mut supervisor, &[flying()]);
        assert!(supervisor.attach(DECK_B, FULL));
        assert!(walk(&mut supervisor, &[flying()]).is_empty());
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[walking()])),
            vec![DECK_A, DECK_B]
        );
    }

    #[test]
    fn each_deck_switches_to_its_own_profile_independently() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, SMALL)]);
        assert_eq!(
            walk(&mut supervisor, &[walking()]),
            vec![ON_FOOT, ("StarDeck Small", 1)]
        );
    }

    #[test]
    fn an_unrecognised_deck_is_left_alone_and_warned_about_once() {
        let mut supervisor = supervisor_with(&[(DECK_A, UNKNOWN), (DECK_B, FULL)]);
        let decisions = observe_all(&mut supervisor, &[walking(), flying(), walking(), flying()]);
        let warnings: Vec<&String> = decisions
            .iter()
            .flat_map(|decision| &decision.warnings)
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("ships no profiles for"),
            "{}",
            warnings[0]
        );
        assert_eq!(devices(&decisions), vec![DECK_B; 4]);
    }

    #[test]
    fn opting_out_is_the_default_and_switches_nothing() {
        let mut supervisor = ProfileSupervisor {
            profiles: TEST_PROFILES,
            ..ProfileSupervisor::default()
        };
        supervisor.attach(DECK_A, FULL);
        assert!(!supervisor.is_enabled());
        assert!(walk(
            &mut supervisor,
            &[walking(), flying(), crew(OperatorMode::Turret)]
        )
        .is_empty());
    }

    #[test]
    fn install_works_with_auto_switching_off() {
        let mut supervisor = armed();
        supervisor.set_enabled(false);
        assert_eq!(supervisor.install_switches().len(), 1);
    }

    #[test]
    fn install_sends_each_deck_with_a_profile_to_its_resolved_or_on_foot_page() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, UNKNOWN)]);
        assert_eq!(
            supervisor.install_switches(),
            vec![Switch {
                device: DECK_A.to_owned(),
                profile: "StarDeck Full",
                page: 4,
            }],
            "on foot before any context; the deck with no profile is left"
        );
        let _ = walk(&mut supervisor, &[flying()]);
        assert_eq!(
            supervisor.install_switches()[0].page,
            0,
            "the resolved page"
        );
    }

    #[test]
    fn page_names_match_without_regard_to_case_or_space() {
        assert_eq!(index_of(&TEST_PROFILES[0], "  on foot "), Some(4));
        assert_eq!(index_of(&TEST_PROFILES[0], "Cockpit"), None);
    }

    #[test]
    fn every_deck_profile_has_its_own_name_grid_and_pages() {
        let names: BTreeSet<&str> = DECK_PROFILES.iter().map(|p| p.name).collect();
        let grids: BTreeSet<(u32, u32, u32)> = DECK_PROFILES
            .iter()
            .map(|p| (p.device_type, p.columns, p.rows))
            .collect();
        assert_eq!(names.len(), DECK_PROFILES.len());
        assert_eq!(grids.len(), DECK_PROFILES.len());
        assert!(DECK_PROFILES
            .iter()
            .all(|profile| !profile.pages.is_empty()));
    }

    #[test]
    fn every_deck_has_an_id_and_one_label_per_page() {
        let ids: BTreeSet<&str> = DECK_PROFILES.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), DECK_PROFILES.len());
        for profile in DECK_PROFILES {
            assert!(!profile.id.is_empty());
            assert_eq!(profile.labels.len(), profile.pages.len(), "{}", profile.id);
            assert!(profile.labels.iter().all(|label| !label.is_empty()));
        }
    }

    #[test]
    fn the_virtual_deck_is_the_galleon_s_twin_by_id() {
        let find = |id: &str| {
            DECK_PROFILES
                .iter()
                .find(|p| p.id == id)
                .expect("deck exists")
        };
        let (twin, galleon) = (find("virtual"), find("galleon"));
        assert_eq!(twin.pages, galleon.pages);
        assert_eq!(twin.labels, galleon.labels);
    }

    #[test]
    fn the_plus_xl_labels_its_pages() {
        let plus_xl = DECK_PROFILES
            .iter()
            .find(|p| p.id == "plus-xl")
            .expect("deck exists");
        assert_eq!(plus_xl.labels[0], "PILOT");
        let on_foot = plus_xl
            .pages
            .iter()
            .position(|page| *page == "On Foot")
            .expect("page exists");
        assert_eq!(plus_xl.labels[on_foot], "SELF");
    }

    #[test]
    fn only_a_device_type_with_a_profile_resolves() {
        assert!(page_target(DeviceType::STREAM_DECK_PLUS, "Flight").is_some());
        assert!(page_target(DeviceType::STREAM_DECK_PLUS, "On Foot").is_some());
        assert_eq!(page_target(UNKNOWN.device_type, "Flight"), None);
    }

    fn shipped(device_type: u32, columns: u32, rows: u32) -> Option<&'static str> {
        profile_of(DECK_PROFILES, kind(device_type, columns, rows)).map(|profile| profile.name)
    }

    #[test]
    fn a_resizable_deck_takes_the_largest_profile_that_fits_its_grid() {
        for (device_type, columns, rows, name) in [
            (MOBILE, 5, 3, Some("StarDeck Mobile")),
            (MOBILE, 8, 4, Some("StarDeck Mobile 8x4")),
            (MOBILE, 8, 8, Some("StarDeck Mobile 8x4")),
            (MOBILE, 7, 4, Some("StarDeck Mobile")),
            (MOBILE, 3, 5, Some("StarDeck Mobile 3x4")),
            (MOBILE, 3, 2, Some("StarDeck Mobile 3x2")),
            (MOBILE, 2, 2, None),
            (VIRTUAL, 3, 4, Some("StarDeck Virtual")),
            (VIRTUAL, 8, 4, Some("StarDeck Virtual 8x4")),
            (VIRTUAL, 5, 3, Some("StarDeck Virtual 5x3")),
            (VIRTUAL, 4, 3, Some("StarDeck Virtual 3x2")),
        ] {
            assert_eq!(
                shipped(device_type, columns, rows),
                name,
                "device type {device_type}, {columns}x{rows}"
            );
        }
    }

    #[test]
    fn a_deck_with_one_profile_takes_it_whatever_size_it_reports() {
        assert_eq!(shipped(7, 0, 0), Some("StarDeck Plus"));
    }

    fn on(profile: &str, page: u8) -> PlacedPage {
        PlacedPage {
            profile: profile.to_owned(),
            page,
        }
    }

    fn mobile(columns: u32, rows: u32) -> ProfileSupervisor {
        let mut supervisor = ProfileSupervisor::new();
        supervisor.set_enabled(true);
        supervisor.attach(DECK_A, kind(MOBILE, columns, rows));
        supervisor
    }

    #[test]
    fn a_page_key_on_a_resized_deck_stays_in_the_profile_that_fits() {
        let mut supervisor = mobile(8, 4);
        assert!(report(
            &mut supervisor,
            DECK_A,
            &on("StarDeck Mobile 8x4", 2)
        ));
        let next = turn(&mut supervisor, DECK_A, NavTarget::Next).expect("moves");
        assert_eq!((next.profile, next.page), ("StarDeck Mobile 8x4", 3));
    }

    #[test]
    fn a_resize_moves_only_a_deck_that_still_shows_stardeck() {
        let old = on("StarDeck Mobile", 0);
        for (showing, leaves, moves) in [(true, false, 1), (true, true, 0), (false, false, 0)] {
            let mut supervisor = mobile(5, 3);
            let _ = walk(&mut supervisor, &[flying()]);
            if showing {
                let _ = report(&mut supervisor, DECK_A, &old);
            }
            let start = Instant::now();
            assert!(supervisor.resize(DECK_A, kind(MOBILE, 8, 4), start));
            if showing {
                let _ = report(&mut supervisor, DECK_A, &old);
            }
            if leaves {
                supervisor.note_gone(DECK_A, &old);
            }
            assert_eq!(refit_targets(&mut supervisor, start), []);
            assert_eq!(
                refit_targets(&mut supervisor, start + REFIT_SETTLE),
                vec![("StarDeck Mobile 8x4", 0); moves]
            );
            assert!(walk(&mut supervisor, &[flying()]).is_empty());
        }
    }

    fn refit_targets(supervisor: &mut ProfileSupervisor, now: Instant) -> Vec<Target> {
        let switches = supervisor.refits(now);
        switches.iter().map(|s| (s.profile, s.page)).collect()
    }

    #[test]
    fn a_resize_waits_for_the_last_size_and_remembers_the_page_across_a_grid_nothing_fits() {
        let old = on("StarDeck Mobile", 4);
        let mut supervisor = mobile(5, 3);
        let _ = report(&mut supervisor, DECK_A, &old);
        let start = Instant::now();
        let step = REFIT_SETTLE / 2;
        for (sizes, (columns, rows)) in (0u32..).zip([(4, 3), (2, 2), (3, 4), (4, 4)]) {
            let now = start + step * sizes;
            if supervisor.resize(DECK_A, kind(MOBILE, columns, rows), now) {
                let _ = report(&mut supervisor, DECK_A, &old);
            }
            assert_eq!(refit_targets(&mut supervisor, now), []);
        }
        let page = supervisor.profiles;
        let named = |name: &str| page.iter().find(|p| p.name == name).expect("ships");
        let wanted = named("StarDeck Mobile").pages[4];
        let moved = refit_targets(&mut supervisor, start + step * 3 + REFIT_SETTLE);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].0, "StarDeck Mobile 3x4");
        assert_eq!(
            named("StarDeck Mobile 3x4").pages[usize::from(moved[0].1)],
            wanted
        );
    }

    #[test]
    fn a_grid_put_back_before_it_settles_moves_nothing() {
        let old = on("StarDeck Mobile", 1);
        let mut supervisor = mobile(5, 3);
        let _ = report(&mut supervisor, DECK_A, &old);
        let start = Instant::now();
        for (columns, rows) in [(8, 4), (5, 3)] {
            assert!(supervisor.resize(DECK_A, kind(MOBILE, columns, rows), start));
            let _ = report(&mut supervisor, DECK_A, &old);
        }
        assert_eq!(refit_targets(&mut supervisor, start + REFIT_SETTLE), []);
        assert_eq!(supervisor.decks[DECK_A].placements, 1);
    }

    #[test]
    fn a_resize_within_one_profile_changes_nothing() {
        let mut supervisor = mobile(5, 3);
        let _ = walk(&mut supervisor, &[flying()]);
        let _ = report(&mut supervisor, DECK_A, &on("StarDeck Mobile", 0));
        let now = Instant::now();
        assert!(!supervisor.resize(DECK_A, kind(MOBILE, 6, 3), now));
        assert_eq!(supervisor.decks[DECK_A].placements, 1);
        assert!(walk(&mut supervisor, &[flying()]).is_empty());
        assert!(!supervisor.resize("other", kind(MOBILE, 8, 4), now));
    }

    #[test]
    fn a_launch_opens_only_the_grid_s_own_profile_once_installed() {
        let mut supervisor = mobile(8, 4);
        supervisor.set_installed(decks(&[DECK_A]));
        assert_eq!(
            supervisor.launch_switches().not_installed,
            vec![DECK_A.to_owned()],
            "a bare id records the 5x3 profile"
        );
        let _ = report(&mut supervisor, DECK_A, &on("StarDeck Mobile 8x4", 0));
        supervisor.note_gone(DECK_A, &on("StarDeck Mobile 8x4", 0));
        let plan = supervisor.launch_switches();
        assert!(plan.not_installed.is_empty());
        assert_eq!(plan.switches[0].profile, "StarDeck Mobile 8x4");
    }

    #[test]
    fn a_deck_reported_twice_is_one_deck() {
        let mut supervisor = ProfileSupervisor::default();
        assert!(supervisor.attach(DECK_A, PLUS));
        assert!(!supervisor.attach(DECK_A, PLUS));
        assert_eq!(supervisor.attached(), 1);

        assert!(supervisor.detach(DECK_A));
        assert!(!supervisor.detach(DECK_A));
        assert_eq!(supervisor.attached(), 0);
    }

    #[test]
    fn only_decks_with_profiles_count_as_switchable() {
        let mut supervisor = ProfileSupervisor::default();
        assert_eq!(supervisor.switchable(), 0);
        supervisor.attach(DECK_A, UNKNOWN);
        assert_eq!(supervisor.attached(), 1);
        assert_eq!(supervisor.switchable(), 0);
        supervisor.attach(DECK_B, PLUS);
        assert_eq!(supervisor.switchable(), 1);
    }

    #[test]
    fn a_detached_deck_is_forgotten() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, FULL)]);
        assert_eq!(walk(&mut supervisor, &[flying()]).len(), 2);
        assert!(supervisor.detach(DECK_B));
        assert_eq!(supervisor.attached(), 1);
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[walking()])),
            vec![DECK_A]
        );
    }

    #[test]
    fn page_keys_move_a_deck_round_its_profile() {
        let mut supervisor = ProfileSupervisor::new();
        let profile = DECK_PROFILES
            .iter()
            .find(|profile| profile.pages.len() > 1)
            .expect("a deck profile with pages");
        supervisor.attach(
            "deck",
            kind(profile.device_type, profile.columns, profile.rows),
        );
        let count = u8::try_from(profile.pages.len()).expect("few pages");

        assert_eq!(
            supervisor.page_views()["deck"].current,
            Some(0),
            "a fresh deck is on its first page"
        );
        let previous = turn(&mut supervisor, "deck", NavTarget::Previous).expect("moves");
        assert_eq!(
            previous.page,
            count - 1,
            "back from the first wraps to the last"
        );
        assert_eq!(supervisor.page_views()["deck"].current, Some(count - 1));
        assert_eq!(
            turn(&mut supervisor, "deck", NavTarget::Next)
                .expect("moves")
                .page,
            0
        );
        assert_eq!(
            turn(&mut supervisor, "deck", NavTarget::Home)
                .expect("home switches even when already there")
                .page,
            0
        );
        assert_eq!(
            turn(&mut supervisor, "deck", NavTarget::Page(200))
                .expect("moves")
                .page,
            200,
            "a tab past the end opens the page it names"
        );
        assert!(turn(&mut supervisor, "other", NavTarget::Next).is_none());
    }

    #[test]
    fn a_page_a_placement_reports_becomes_the_deck_s_page() {
        let mut supervisor = armed();
        assert!(report(&mut supervisor, DECK_A, &on_full(1)));
        assert_eq!(supervisor.page_views()[DECK_A].current, Some(1));
        assert!(
            !report(&mut supervisor, DECK_A, &on_full(1)),
            "the same page is no change"
        );
        assert!(
            report(&mut supervisor, DECK_A, &on_full(9)),
            "a page the player added"
        );
        assert!(
            !report(&mut supervisor, "other", &on_full(0)),
            "a deck nobody attached"
        );
    }

    #[test]
    fn a_placement_from_another_profile_is_ignored() {
        let mut supervisor = armed();
        let copied = PlacedPage {
            profile: "My Own Profile".to_owned(),
            page: 1,
        };
        assert!(!report(&mut supervisor, DECK_A, &copied));
        assert_eq!(supervisor.page_views()[DECK_A].current, Some(0));
    }

    #[test]
    fn a_reported_page_that_matches_the_context_is_not_switched_to_again() {
        let mut supervisor = armed();
        assert!(
            report(&mut supervisor, DECK_A, &on_full(0)),
            "page 0 is Flight"
        );
        assert!(walk(&mut supervisor, &[flying()]).is_empty());
    }

    #[test]
    fn a_placement_s_page_is_read_from_sd_profile_and_sd_page() {
        let galleon = |page| PlacedPage {
            profile: "StarDeck Galleon".to_owned(),
            page,
        };
        assert_eq!(
            placed_page(&serde_json::json!({ "sd_profile": "StarDeck Galleon", "sd_page": 3 })),
            Some(galleon(3))
        );
        assert_eq!(
            placed_page(&serde_json::json!({ "sd_profile": "StarDeck Galleon", "sd_page": 900 })),
            None
        );
        assert_eq!(placed_page(&serde_json::json!({ "sd_page": 3 })), None);
        assert_eq!(placed_page(&serde_json::json!({})), None);
    }

    fn after(
        supervisor: &mut ProfileSupervisor,
        context: &GameContext,
        start: Instant,
        seconds: u64,
    ) -> Vec<Target> {
        let decision = supervisor.observe(context, start + Duration::from_secs(seconds));
        targets(&decision.into_iter().collect::<Vec<_>>())
    }

    fn opened_ship(mode: ManualMode) -> (ProfileSupervisor, Instant) {
        let mut supervisor = armed();
        let start = Instant::now();
        supervisor.set_manual(mode, Duration::from_secs(30), start);
        assert_eq!(after(&mut supervisor, &flying(), start, 0), vec![FLIGHT]);
        assert!(supervisor
            .navigate(DECK_A, NavTarget::Page(1), start)
            .is_some());
        (supervisor, start)
    }

    #[test]
    fn return_after_goes_back_once_the_time_is_up() {
        let (mut supervisor, start) = opened_ship(ManualMode::Return);
        assert!(after(&mut supervisor, &flying(), start, 29).is_empty());
        assert_eq!(after(&mut supervisor, &flying(), start, 30), vec![FLIGHT]);
        assert!(after(&mut supervisor, &flying(), start, 31).is_empty());
    }

    #[test]
    fn a_return_due_during_a_freeze_waits_for_the_freeze_to_end() {
        let (mut supervisor, start) = opened_ship(ManualMode::Return);
        let dead = GameContext {
            flags: Flags {
                dead: true,
                ..Flags::default()
            },
            ..flying()
        };
        assert!(after(&mut supervisor, &dead, start, 30).is_empty());
        assert!(after(&mut supervisor, &dead, start, 60).is_empty());
        assert_eq!(after(&mut supervisor, &flying(), start, 61), vec![FLIGHT]);
    }

    #[test]
    fn a_resolved_page_change_moves_at_once_and_cancels_the_return() {
        let (mut supervisor, start) = opened_ship(ManualMode::Return);
        assert_eq!(after(&mut supervisor, &walking(), start, 5), vec![ON_FOOT]);
        assert!(after(&mut supervisor, &walking(), start, 30).is_empty());
    }

    #[test]
    fn hold_keeps_the_page_until_auto_switch_is_turned_back_on() {
        let (mut supervisor, start) = opened_ship(ManualMode::Hold);
        assert!(after(&mut supervisor, &walking(), start, 1).is_empty());
        assert!(after(&mut supervisor, &flying(), start, 2).is_empty());
        assert!(after(&mut supervisor, &pilot(OperatorMode::Mining), start, 3).is_empty());

        supervisor.set_enabled(false);
        supervisor.set_enabled(true);
        assert_eq!(
            after(&mut supervisor, &pilot(OperatorMode::Mining), start, 4),
            vec![MINING]
        );
    }

    #[test]
    fn a_page_the_app_reports_counts_as_opened_by_hand() {
        let mut supervisor = armed();
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), start);
        let _ = after(&mut supervisor, &flying(), start, 0);
        assert!(
            supervisor
                .note_page(DECK_A, &on_full(1), start)
                .page_changed
        );
        assert!(after(&mut supervisor, &walking(), start, 1).is_empty());
    }

    #[test]
    fn a_first_page_report_is_not_a_page_opened_by_hand() {
        let mut supervisor = armed();
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), start);
        assert!(
            supervisor
                .note_page(DECK_A, &on_full(1), start)
                .page_changed
        );
        assert_eq!(after(&mut supervisor, &walking(), start, 1), vec![ON_FOOT]);
    }

    #[test]
    fn opening_the_resolved_page_by_hand_ends_a_hold() {
        let (mut supervisor, start) = opened_ship(ManualMode::Hold);
        assert!(supervisor
            .navigate(DECK_A, NavTarget::Page(0), start)
            .is_some());
        assert_eq!(after(&mut supervisor, &walking(), start, 1), vec![ON_FOOT]);
    }

    #[test]
    fn pressing_the_current_page_tab_still_switches() {
        let mut supervisor = armed();
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), start);
        assert_eq!(after(&mut supervisor, &flying(), start, 0), vec![FLIGHT]);
        assert!(
            supervisor
                .note_page(DECK_A, &on_full(5), start)
                .page_changed
        );

        let switch = supervisor
            .navigate(DECK_A, NavTarget::Page(5), start)
            .expect("a press on the current page's tab still switches");
        assert_eq!((switch.profile, switch.page), ("StarDeck Full", 5));
        assert!(
            !supervisor
                .note_page(DECK_A, &on_full(5), start)
                .page_changed,
            "the page reappearing is no change"
        );
        assert!(
            after(&mut supervisor, &walking(), start, 1).is_empty(),
            "the press keeps the page held"
        );
        assert!(turn(&mut supervisor, DECK_A, NavTarget::Home).is_some());
    }

    #[test]
    fn changing_how_manual_pages_work_moves_no_deck() {
        let (mut supervisor, start) = opened_ship(ManualMode::Stay);
        let at = |seconds| start + Duration::from_secs(seconds);
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(5), at(10));
        assert!(after(&mut supervisor, &flying(), start, 10).is_empty());
        supervisor.set_manual(ManualMode::Stay, Duration::from_secs(5), at(20));
        assert!(after(&mut supervisor, &flying(), start, 20).is_empty());
        supervisor.set_manual(ManualMode::Return, Duration::from_secs(5), at(40));
        assert!(
            after(&mut supervisor, &flying(), start, 41).is_empty(),
            "the return counts from the change"
        );
        assert_eq!(after(&mut supervisor, &flying(), start, 45), vec![FLIGHT]);
    }

    #[test]
    fn a_page_the_app_reports_in_return_mode_starts_a_return_timer() {
        let mut supervisor = armed();
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Return, Duration::from_secs(30), start);
        let _ = after(&mut supervisor, &flying(), start, 0);
        assert!(
            supervisor
                .note_page(DECK_A, &on_full(1), start)
                .page_changed
        );
        assert!(after(&mut supervisor, &flying(), start, 29).is_empty());
        assert_eq!(after(&mut supervisor, &flying(), start, 30), vec![FLIGHT]);
    }

    #[test]
    fn a_return_due_while_auto_switch_is_off_waits_and_turning_it_on_clears_it() {
        let (mut supervisor, start) = opened_ship(ManualMode::Return);
        supervisor.set_enabled(false);
        assert!(after(&mut supervisor, &flying(), start, 30).is_empty());
        assert!(after(&mut supervisor, &flying(), start, 60).is_empty());
        supervisor.set_enabled(true);
        assert_eq!(after(&mut supervisor, &flying(), start, 61), vec![FLIGHT]);
        assert!(supervisor
            .navigate(DECK_A, NavTarget::Page(0), start + Duration::from_secs(62))
            .is_some());
        assert!(after(&mut supervisor, &flying(), start, 100).is_empty());
    }

    #[test]
    fn install_ends_a_hold() {
        let (mut supervisor, start) = opened_ship(ManualMode::Hold);
        assert_eq!(
            supervisor.install_switches()[0].page,
            0,
            "the resolved page"
        );
        assert_eq!(after(&mut supervisor, &walking(), start, 1), vec![ON_FOOT]);
    }

    fn decks(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn an_opted_out_deck_never_switches_and_the_others_still_do() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, FULL)]);
        assert!(supervisor.set_decks_off(decks(&[DECK_B])));
        assert!(!supervisor.set_decks_off(decks(&[DECK_B])), "edge-reported");
        let decisions = observe_all(
            &mut supervisor,
            &[walking(), flying(), pilot(OperatorMode::Mining)],
        );
        assert_eq!(devices(&decisions), vec![DECK_A; 3]);
    }

    #[test]
    fn an_opted_out_deck_still_answers_install_and_its_page_keys() {
        let mut supervisor = armed();
        supervisor.set_decks_off(decks(&[DECK_A]));
        assert_eq!(supervisor.install_switches().len(), 1);
        assert!(turn(&mut supervisor, DECK_A, NavTarget::Page(1)).is_some());
    }

    #[test]
    fn a_deck_ticked_back_on_moves_at_once_and_one_ticked_off_stays() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, FULL)]);
        supervisor.set_decks_off(decks(&[DECK_B]));
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[flying()])),
            vec![DECK_A]
        );

        supervisor.set_decks_off(decks(&[DECK_A]));
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[flying()])),
            vec![DECK_B]
        );
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[walking()])),
            vec![DECK_B]
        );
    }

    #[test]
    fn a_deck_ticked_back_on_during_a_freeze_moves_on_the_first_resolved_pass() {
        let frozen = GameContext {
            flags: Flags {
                menu: true,
                ..Flags::default()
            },
            ..flying()
        };
        let mut supervisor = supervisor_with(&[(DECK_A, FULL)]);
        supervisor.set_decks_off(decks(&[DECK_A]));
        assert!(observe_all(&mut supervisor, &[flying()]).is_empty());
        supervisor.set_decks_off(BTreeSet::new());
        assert!(observe_all(&mut supervisor, &[frozen, unknown()]).is_empty());
        assert_eq!(walk(&mut supervisor, &[flying()]), vec![FLIGHT]);
    }

    #[test]
    fn a_deck_that_is_not_connected_keeps_its_setting() {
        let mut supervisor = armed();
        supervisor.set_decks_off(decks(&[DECK_B]));
        supervisor.attach(DECK_B, FULL);
        assert_eq!(
            devices(&observe_all(&mut supervisor, &[walking()])),
            vec![DECK_A]
        );
    }

    #[test]
    fn an_opted_out_deck_is_not_warned_about() {
        let mut supervisor = supervisor_with(&[(DECK_A, SMALL), (DECK_B, UNKNOWN)]);
        supervisor.set_decks_off(decks(&[DECK_A, DECK_B]));
        let decisions = observe_all(&mut supervisor, &[pilot(OperatorMode::Salvage)]);
        assert!(decisions.is_empty(), "{decisions:?}");
    }

    fn launched(decks: &[(&str, DeckKind)]) -> ProfileSupervisor {
        let mut supervisor = supervisor_with(decks);
        supervisor.set_installed(decks.iter().map(|(id, _)| (*id).to_owned()).collect());
        supervisor
    }

    fn launch_targets(plan: &LaunchPlan) -> Vec<(&str, Target)> {
        plan.switches
            .iter()
            .map(|switch| (switch.device.as_str(), (switch.profile, switch.page)))
            .collect()
    }

    #[test]
    fn a_launch_moves_an_installed_deck_that_is_elsewhere() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        let plan = supervisor.launch_switches();
        assert_eq!(launch_targets(&plan), vec![(DECK_A, ON_FOOT)]);
        assert!(plan.not_installed.is_empty());
    }

    #[test]
    fn a_launch_leaves_a_deck_already_on_stardeck() {
        let mut supervisor = launched(&[(DECK_A, FULL), (DECK_B, FULL)]);
        let _ = report(&mut supervisor, DECK_B, &on_full(1));
        let plan = supervisor.launch_switches();
        assert_eq!(launch_targets(&plan), vec![(DECK_A, ON_FOOT)]);
        supervisor.note_gone(DECK_B, &on_full(1));
        assert_eq!(
            launch_targets(&supervisor.launch_switches()),
            vec![(DECK_A, ON_FOOT), (DECK_B, ON_FOOT)]
        );
    }

    #[test]
    fn a_launch_skips_an_opted_out_deck_and_one_with_auto_switch_off() {
        let mut supervisor = launched(&[(DECK_A, FULL), (DECK_B, FULL)]);
        supervisor.set_decks_off(decks(&[DECK_B]));
        let plan = supervisor.launch_switches();
        assert_eq!(launch_targets(&plan), vec![(DECK_A, ON_FOOT)]);
        assert!(plan.not_installed.is_empty());

        supervisor.set_enabled(false);
        let plan = supervisor.launch_switches();
        assert!(plan.switches.is_empty());
        assert!(plan.not_installed.is_empty());
    }

    #[test]
    fn a_launch_with_on_launch_off_moves_nothing() {
        let mut supervisor = launched(&[(DECK_A, FULL), (DECK_B, FULL)]);
        supervisor.set_installed(decks(&[DECK_A]));
        supervisor.set_on_launch(false);
        let plan = supervisor.launch_switches();
        assert!(plan.switches.is_empty());
        assert!(plan.not_installed.is_empty());
    }

    #[test]
    fn a_launch_skips_and_reports_a_deck_not_known_to_be_installed() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, FULL), ("odd", UNKNOWN)]);
        supervisor.set_installed(decks(&[DECK_A]));
        let plan = supervisor.launch_switches();
        assert_eq!(launch_targets(&plan), vec![(DECK_A, ON_FOOT)]);
        assert_eq!(plan.not_installed, vec![DECK_B.to_owned()]);
    }

    #[test]
    fn a_launch_lands_on_the_on_foot_page() {
        let mut supervisor = launched(&[(DECK_A, SMALL), (DECK_B, MID)]);
        let plan = supervisor.launch_switches();
        assert_eq!(
            launch_targets(&plan),
            vec![
                (DECK_A, ("StarDeck Small", 1)),
                (DECK_B, ("StarDeck Mid", 2))
            ]
        );
        supervisor.set_rules(SwitchRules {
            on_foot: PageChoice::DontSwitch,
            ..SwitchRules::default()
        });
        let plan = supervisor.launch_switches();
        assert_eq!(plan.switches[0].page, 0, "page 0 without an on-foot page");
    }

    #[test]
    fn after_a_launch_the_first_frame_moves_the_deck_to_its_seat_page() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        let _ = supervisor.launch_switches();
        assert_eq!(supervisor.page_views()[DECK_A].current, Some(ON_FOOT.1));
        assert_eq!(walk(&mut supervisor, &[flying()]), vec![FLIGHT]);
    }

    #[test]
    fn the_launch_page_appearing_is_not_a_page_opened_by_hand() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), start);
        let _ = after(&mut supervisor, &walking(), start, 0);
        let plan = supervisor.launch_switches();
        let landed = on_full(plan.switches[0].page);
        assert!(!supervisor.note_page(DECK_A, &landed, start).page_changed);
        assert_eq!(after(&mut supervisor, &flying(), start, 1), vec![FLIGHT]);
    }

    #[test]
    fn placements_count_up_and_down_per_deck() {
        let mut supervisor = launched(&[(DECK_A, FULL), (DECK_B, FULL)]);
        let foreign = PlacedPage {
            profile: "My Own Profile".to_owned(),
            page: 0,
        };
        let _ = report(&mut supervisor, DECK_A, &on_full(1));
        let _ = report(&mut supervisor, DECK_A, &on_full(1));
        let _ = report(&mut supervisor, DECK_B, &foreign);
        assert_eq!(supervisor.decks[DECK_A].placements, 2);
        assert_eq!(supervisor.decks[DECK_B].placements, 0);

        supervisor.note_gone(DECK_A, &on_full(1));
        supervisor.note_gone(DECK_B, &foreign);
        assert_eq!(supervisor.decks[DECK_A].placements, 1);
        supervisor.note_gone(DECK_A, &on_full(1));
        supervisor.note_gone(DECK_A, &on_full(1));
        assert_eq!(supervisor.decks[DECK_A].placements, 0, "never below zero");
        supervisor.note_gone("other", &on_full(1));
    }

    #[test]
    fn seeing_a_profile_placement_records_the_deck_as_installed() {
        let mut supervisor = armed();
        assert!(!supervisor.take_installed_change());
        let foreign = PlacedPage {
            profile: "My Own Profile".to_owned(),
            page: 0,
        };
        assert!(
            !supervisor
                .note_page(DECK_A, &foreign, Instant::now())
                .newly_installed
        );
        assert!(supervisor.installed().is_empty());

        let note = supervisor.note_page(DECK_A, &on_full(1), Instant::now());
        assert_eq!(
            note,
            PageNote {
                page_changed: true,
                newly_installed: true
            }
        );
        assert_eq!(supervisor.installed(), &decks(&[DECK_A]));
        assert!(supervisor.take_installed_change());
        assert!(!supervisor.take_installed_change());

        let note = supervisor.note_page(DECK_A, &on_full(2), Instant::now());
        assert!(!note.newly_installed);
        assert!(!supervisor.take_installed_change());
    }

    #[test]
    fn an_install_switch_alone_does_not_mark_the_deck_installed() {
        let mut supervisor = armed();
        let switches = supervisor.install_switches();
        assert!(supervisor.installed().is_empty());
        assert!(!supervisor.take_installed_change());

        let landed = on_full(switches[0].page);
        assert!(
            supervisor
                .note_page(DECK_A, &landed, Instant::now())
                .newly_installed
        );
        assert!(supervisor.take_installed_change());
    }

    #[test]
    fn a_release_returns_each_switched_deck_still_on_stardeck_once() {
        let mut supervisor = launched(&[(DECK_A, FULL), (DECK_B, FULL)]);
        let _ = supervisor.launch_switches();
        supervisor.note_sent(DECK_A);
        let _ = report(&mut supervisor, DECK_A, &on_full(4));
        let _ = report(&mut supervisor, DECK_B, &on_full(4));

        assert_eq!(supervisor.release(), vec![DECK_A.to_owned()]);
        assert!(supervisor.release().is_empty());
    }

    #[test]
    fn a_release_leaves_a_deck_the_player_moved_elsewhere() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        supervisor.note_sent(DECK_A);
        let _ = report(&mut supervisor, DECK_A, &on_full(4));
        supervisor.note_gone(DECK_A, &on_full(4));
        assert!(supervisor.release().is_empty());
    }

    #[test]
    fn a_released_deck_stays_put_until_the_next_launch() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        supervisor.set_on_launch(false);
        assert_eq!(walk(&mut supervisor, &[walking()]), vec![ON_FOOT]);
        supervisor.note_sent(DECK_A);
        let _ = report(&mut supervisor, DECK_A, &on_full(4));
        assert_eq!(supervisor.release(), vec![DECK_A.to_owned()]);
        supervisor.note_gone(DECK_A, &on_full(4));

        assert!(walk(&mut supervisor, &[walking()]).is_empty());
        assert!(supervisor.launch_switches().switches.is_empty());
        assert_eq!(walk(&mut supervisor, &[walking()]), vec![ON_FOOT]);
    }

    #[test]
    fn a_launch_ignores_a_page_resolved_in_an_earlier_session() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        let _ = walk(&mut supervisor, &[flying()]);
        assert_eq!(
            launch_targets(&supervisor.launch_switches()),
            vec![(DECK_A, ON_FOOT)]
        );
        assert_eq!(walk(&mut supervisor, &[flying()]), vec![FLIGHT]);
    }

    const OWN_FULL: Target = ("StarDeck Full", 9);
    const OWN_SMALL: Target = ("StarDeck Small", 3);

    fn own(page: u8) -> PageChoice {
        PageChoice::Added(page)
    }

    fn on_foot_added() -> SwitchRules {
        SwitchRules {
            on_foot: own(1),
            ..SwitchRules::default()
        }
    }

    fn placed(target: Target) -> PlacedPage {
        on(target.0, target.1)
    }

    fn send(
        supervisor: &mut ProfileSupervisor,
        context: &GameContext,
        now: Instant,
    ) -> Vec<Target> {
        let Some(decision) = supervisor.observe(context, now) else {
            return Vec::new();
        };
        for switch in &decision.switches {
            supervisor.note_sent(&switch.device);
        }
        targets(&[decision])
    }

    fn end(supervisor: &mut ProfileSupervisor, target: Target, outcome: Outcome) -> bool {
        supervisor.page_tracking_ended(DECK_A, target.1, outcome, Instant::now())
    }

    fn land(supervisor: &mut ProfileSupervisor, from: Option<Target>, to: Target) {
        if let Some(from) = from {
            supervisor.note_gone(DECK_A, &placed(from));
        }
        let _ = report(supervisor, DECK_A, &placed(to));
        end(supervisor, to, Outcome::Opened);
    }

    fn refuse(supervisor: &mut ProfileSupervisor, target: Target) {
        end(supervisor, target, Outcome::Refused { pressed: false });
    }

    fn press(supervisor: &mut ProfileSupervisor, page: u8) {
        let _ = turn(supervisor, DECK_A, NavTarget::Page(page)).expect("moves");
        supervisor.note_sent(DECK_A);
    }

    fn current(supervisor: &ProfileSupervisor) -> Option<u8> {
        supervisor.page_views()[DECK_A].current
    }

    // On Flight, confirmed by a page tracker, with the given rules and one key showing.
    fn flying_with(rules: SwitchRules) -> ProfileSupervisor {
        let mut supervisor = armed();
        supervisor.set_rules(rules);
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &flying(), now), vec![FLIGHT]);
        land(&mut supervisor, None, FLIGHT);
        supervisor
    }

    #[test]
    fn decks_of_different_models_open_the_same_added_page_at_their_own_number() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, SMALL)]);
        supervisor.set_rules(on_foot_added());
        let _ = report(&mut supervisor, DECK_A, &placed(FLIGHT));
        let _ = report(&mut supervisor, DECK_B, &on("StarDeck Small", 0));
        assert_eq!(
            walk(&mut supervisor, &[walking()]),
            vec![OWN_FULL, OWN_SMALL]
        );
    }

    #[test]
    fn of_two_decks_of_one_model_only_the_one_without_the_page_takes_the_fallback() {
        let mut supervisor = supervisor_with(&[(DECK_A, FULL), (DECK_B, FULL)]);
        supervisor.set_rules(on_foot_added());
        let now = Instant::now();
        for deck in [DECK_A, DECK_B] {
            let _ = report(&mut supervisor, deck, &placed(FLIGHT));
        }
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL; 2]);
        supervisor.page_tracking_ended(DECK_A, OWN_FULL.1, Outcome::Opened, now);
        supervisor.page_tracking_ended(
            DECK_B,
            OWN_FULL.1,
            Outcome::Refused { pressed: false },
            now,
        );
        let decision = supervisor.observe(&walking(), now).expect("deck B moves");
        assert_eq!(devices(std::slice::from_ref(&decision)), vec![DECK_B]);
        assert_eq!(targets(&[decision]), vec![ON_FOOT]);
    }

    #[test]
    fn a_refused_added_page_takes_the_fallback_of_its_row() {
        let defaults = SwitchRules::default;
        let weapons = ("StarDeck Full", 2);
        for (rules, context, fallback) in [
            (on_foot_added(), walking(), ON_FOOT),
            (on_foot_added(), floating(), ON_FOOT),
            (
                SwitchRules {
                    eva: own(1),
                    on_foot: PageChoice::DontSwitch,
                    ..defaults()
                },
                floating(),
                ON_FOOT,
            ),
            (
                SwitchRules {
                    crew: own(1),
                    ..defaults()
                },
                crew(OperatorMode::Turret),
                SHIP,
            ),
            (
                SwitchRules {
                    gunner: own(1),
                    ..defaults()
                },
                gunner(),
                weapons,
            ),
            (
                SwitchRules {
                    mining: own(1),
                    ..defaults()
                },
                pilot(OperatorMode::Mining),
                MINING,
            ),
            (
                SwitchRules {
                    salvage: own(1),
                    ..defaults()
                },
                pilot(OperatorMode::Salvage),
                SALVAGE,
            ),
            (
                SwitchRules {
                    scanning: own(1),
                    ..defaults()
                },
                pilot(OperatorMode::Scanning),
                SCANNING,
            ),
        ] {
            let mut supervisor = flying_with(rules);
            let now = Instant::now();
            assert_eq!(send(&mut supervisor, &context, now), vec![OWN_FULL]);
            refuse(&mut supervisor, OWN_FULL);
            assert_eq!(
                send(&mut supervisor, &context, now),
                vec![fallback],
                "{context:?}"
            );
        }
    }

    #[test]
    fn a_refused_pilot_page_takes_flight_from_either_row() {
        for (rules, context) in [
            (
                SwitchRules {
                    pilot: own(1),
                    ..SwitchRules::default()
                },
                flying(),
            ),
            (
                SwitchRules {
                    pilot: PageChoice::DontSwitch,
                    space: own(1),
                    ..SwitchRules::default()
                },
                in_space(),
            ),
        ] {
            let mut supervisor = armed();
            supervisor.set_rules(rules);
            let now = Instant::now();
            assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
            land(&mut supervisor, None, ON_FOOT);
            assert_eq!(send(&mut supervisor, &context, now), vec![OWN_FULL]);
            refuse(&mut supervisor, OWN_FULL);
            assert_eq!(send(&mut supervisor, &context, now), vec![FLIGHT]);
        }
    }

    fn gunner_without_weapons(crew: PageChoice) -> ProfileSupervisor {
        let mut supervisor = supervisor_with(&[(DECK_A, MID)]);
        supervisor.set_rules(SwitchRules {
            gunner: own(1),
            crew,
            ..SwitchRules::default()
        });
        let now = Instant::now();
        let start = ("StarDeck Mid", 2);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![start]);
        land(&mut supervisor, None, start);
        let own = ("StarDeck Mid", 3);
        assert_eq!(send(&mut supervisor, &gunner(), now), vec![own]);
        refuse(&mut supervisor, own);
        supervisor
    }

    #[test]
    fn a_refused_gunner_page_on_a_deck_without_ship_weapons_resolves_the_crew_row() {
        let now = Instant::now();
        let mut supervisor = gunner_without_weapons(PageChoice::Page("Ship".to_owned()));
        assert_eq!(
            send(&mut supervisor, &gunner(), now),
            vec![("StarDeck Mid", 1)]
        );

        let mut supervisor = gunner_without_weapons(own(2));
        let second = ("StarDeck Mid", 4);
        assert_eq!(send(&mut supervisor, &gunner(), now), vec![second]);
        refuse(&mut supervisor, second);
        assert_eq!(
            send(&mut supervisor, &gunner(), now),
            vec![("StarDeck Mid", 1)]
        );

        let mut supervisor = gunner_without_weapons(PageChoice::DontSwitch);
        assert!(send(&mut supervisor, &gunner(), now).is_empty());
        assert_eq!(current(&supervisor), Some(2), "the deck stays on its page");
    }

    #[test]
    fn a_remembered_refusal_is_asked_and_reported_once_and_starts_no_hold() {
        for mode in [ManualMode::Stay, ManualMode::Return, ManualMode::Hold] {
            let mut supervisor = flying_with(on_foot_added());
            let start = Instant::now();
            supervisor.set_manual(mode, Duration::from_secs(30), start);
            assert_eq!(after(&mut supervisor, &walking(), start, 0), vec![OWN_FULL]);
            supervisor.note_sent(DECK_A);
            refuse(&mut supervisor, OWN_FULL);
            assert_eq!(current(&supervisor), Some(FLIGHT.1));
            assert!(supervisor.decks[DECK_A].manual.is_none(), "{mode:?}");

            let decisions = observe_all(&mut supervisor, &[walking()]);
            assert_eq!(targets(&decisions), vec![ON_FOOT], "{mode:?}");
            let reported = missing(&decisions);
            assert_eq!(reported.len(), 1, "{reported:?}");
            assert!(reported[0].contains("no page 10"), "{}", reported[0]);
            supervisor.note_sent(DECK_A);
            land(&mut supervisor, Some(FLIGHT), ON_FOOT);

            let later = observe_all(&mut supervisor, &[flying(), walking()]);
            assert_eq!(targets(&later), vec![FLIGHT, ON_FOOT], "{mode:?}");
            assert!(missing(&later).is_empty());
            assert!(after(&mut supervisor, &walking(), start, 90).is_empty());
        }
    }

    fn remembered() -> ProfileSupervisor {
        let mut supervisor = flying_with(on_foot_added());
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
        land(&mut supervisor, Some(FLIGHT), ON_FOOT);
        assert_eq!(send(&mut supervisor, &flying(), now), vec![FLIGHT]);
        land(&mut supervisor, Some(ON_FOOT), FLIGHT);
        supervisor
    }

    #[test]
    fn a_refusal_is_forgotten_when_the_game_starts_a_row_changes_or_the_page_opens() {
        let asks = |mut supervisor: ProfileSupervisor| {
            send(&mut supervisor, &walking(), Instant::now()) == vec![OWN_FULL]
        };
        assert!(!asks(remembered()));

        let mut supervisor = remembered();
        let _ = supervisor.launch_switches();
        assert!(asks(supervisor), "game start");

        let mut supervisor = remembered();
        supervisor.set_rules(SwitchRules {
            mining: own(2),
            ..on_foot_added()
        });
        assert!(asks(supervisor), "row change");

        let mut supervisor = remembered();
        press(&mut supervisor, OWN_FULL.1);
        land(&mut supervisor, Some(FLIGHT), OWN_FULL);
        press(&mut supervisor, FLIGHT.1);
        land(&mut supervisor, Some(OWN_FULL), FLIGHT);
        assert!(asks(supervisor), "opened by a press");

        let mut supervisor = remembered();
        supervisor.note_gone(DECK_A, &placed(FLIGHT));
        let _ = report(&mut supervisor, DECK_A, &placed(OWN_FULL));
        let _ = report(&mut supervisor, DECK_A, &placed(FLIGHT));
        assert!(asks(supervisor), "opened outside the plugin");

        let mut supervisor = remembered();
        assert!(supervisor.detach(DECK_A));
        assert!(supervisor.attach(DECK_A, FULL));
        let _ = report(&mut supervisor, DECK_A, &placed(FLIGHT));
        assert!(asks(supervisor), "reconnect");
    }

    #[test]
    fn a_refusal_from_an_unconfirmed_page_takes_the_fallback_and_is_not_remembered() {
        let mut supervisor = flying_with(on_foot_added());
        let _ = report(&mut supervisor, DECK_A, &placed(ON_FOOT));
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        let decisions = observe_all(&mut supervisor, &[walking()]);
        assert_eq!(
            targets(&decisions),
            vec![ON_FOOT],
            "sent although the deck was taken to show it"
        );
        assert!(missing(&decisions).is_empty());
        supervisor.note_sent(DECK_A);
        end(&mut supervisor, ON_FOOT, Outcome::Opened);

        assert_eq!(send(&mut supervisor, &flying(), now), vec![FLIGHT]);
        end(&mut supervisor, FLIGHT, Outcome::Opened);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
    }

    #[test]
    fn in_return_mode_an_unconfirmed_refusal_is_asked_once() {
        let mut supervisor = armed();
        supervisor.set_rules(on_foot_added());
        let start = Instant::now();
        supervisor.set_manual(ManualMode::Return, Duration::from_secs(5), start);
        let _ = report(&mut supervisor, DECK_A, &placed(FLIGHT));
        assert_eq!(send(&mut supervisor, &walking(), start), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        assert_eq!(send(&mut supervisor, &walking(), start), vec![ON_FOOT]);
        land(&mut supervisor, Some(FLIGHT), ON_FOOT);
        for seconds in [5, 10, 60] {
            assert!(after(&mut supervisor, &walking(), start, seconds).is_empty());
        }
        press(&mut supervisor, SHIP.1);
        land(&mut supervisor, Some(ON_FOOT), SHIP);
        assert_eq!(after(&mut supervisor, &walking(), start, 60), vec![ON_FOOT]);
    }

    #[test]
    fn a_fallback_change_moves_the_deck_while_the_added_page_stays_refused() {
        let mut supervisor = flying_with(SwitchRules {
            on_foot: own(1),
            mining: own(1),
            ..SwitchRules::default()
        });
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
        land(&mut supervisor, Some(FLIGHT), ON_FOOT);
        let mining = pilot(OperatorMode::Mining);
        assert_eq!(send(&mut supervisor, &mining, now), vec![MINING]);
    }

    #[test]
    fn auto_switch_leaves_an_added_page() {
        let mut supervisor = flying_with(on_foot_added());
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        land(&mut supervisor, Some(FLIGHT), OWN_FULL);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        assert_eq!(send(&mut supervisor, &flying(), now), vec![FLIGHT]);
    }

    #[test]
    fn an_added_page_waits_for_a_running_tracker_and_a_press_cancels_it() {
        let mut supervisor = flying_with(on_foot_added());
        let now = Instant::now();
        press(&mut supervisor, SHIP.1);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        land(&mut supervisor, Some(FLIGHT), SHIP);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);

        let mut supervisor = flying_with(on_foot_added());
        press(&mut supervisor, SHIP.1);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        press(&mut supervisor, 5);
        land(&mut supervisor, Some(FLIGHT), ("StarDeck Full", 5));
        assert!(send(&mut supervisor, &walking(), now).is_empty());
    }

    #[test]
    fn from_another_profile_an_official_page_opens_once_before_the_added_page() {
        let mut supervisor = armed();
        supervisor.set_rules(on_foot_added());
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
        end(&mut supervisor, ON_FOOT, Outcome::Opened);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        let _ = report(&mut supervisor, DECK_A, &placed(ON_FOOT));
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
    }

    #[test]
    fn a_deck_that_left_stardeck_is_sent_the_official_page_it_last_showed() {
        let mut supervisor = flying_with(SwitchRules {
            eva: own(1),
            ..SwitchRules::default()
        });
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
        land(&mut supervisor, Some(FLIGHT), ON_FOOT);
        supervisor.note_gone(DECK_A, &placed(ON_FOOT));

        assert_eq!(send(&mut supervisor, &floating(), now), vec![ON_FOOT]);
        end(&mut supervisor, ON_FOOT, Outcome::Opened);
        assert!(send(&mut supervisor, &floating(), now).is_empty());
        let _ = report(&mut supervisor, DECK_A, &placed(ON_FOOT));
        assert_eq!(send(&mut supervisor, &floating(), now), vec![OWN_FULL]);
    }

    #[test]
    fn a_launch_page_that_never_arrives_is_not_sent_again() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        supervisor.set_rules(on_foot_added());
        assert_eq!(supervisor.launch_switches().switches.len(), 1);
        supervisor.note_sent(DECK_A);
        end(&mut supervisor, ON_FOOT, Outcome::Opened);
        let now = Instant::now();
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        assert!(send(&mut supervisor, &walking(), now).is_empty());
    }

    #[test]
    fn an_official_page_that_arrives_late_is_not_a_page_opened_by_hand() {
        let mut supervisor = armed();
        supervisor.set_rules(on_foot_added());
        let now = Instant::now();
        supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), now);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
        end(&mut supervisor, ON_FOOT, Outcome::Unclear(None));
        let _ = report(&mut supervisor, DECK_A, &placed(ON_FOOT));
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
    }

    #[test]
    fn a_refusal_during_a_freeze_sends_the_fallback_after_it_ends() {
        let mut supervisor = flying_with(on_foot_added());
        let now = Instant::now();
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        let dead = GameContext {
            flags: Flags {
                dead: true,
                ..Flags::default()
            },
            ..walking()
        };
        assert!(send(&mut supervisor, &dead, now).is_empty());
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
    }

    #[test]
    fn a_refused_press_changes_neither_the_page_nor_the_hold() {
        for held in [false, true] {
            let mut supervisor = flying_with(SwitchRules::default());
            let mut page = FLIGHT;
            if held {
                press(&mut supervisor, SHIP.1);
                land(&mut supervisor, Some(FLIGHT), SHIP);
                page = SHIP;
            }
            let hold = supervisor.decks[DECK_A].manual;
            assert_eq!(hold.is_some(), held);
            press(&mut supervisor, 20);
            assert_eq!(
                current(&supervisor),
                Some(20),
                "lit when the switch goes out"
            );
            let outcome = Outcome::Refused { pressed: true };
            assert!(end(&mut supervisor, ("StarDeck Full", 20), outcome));
            assert_eq!(current(&supervisor), Some(page.1));
            assert_eq!(supervisor.decks[DECK_A].manual, hold);
            assert!(observe_all(&mut supervisor, &[flying()]).is_empty());
        }
    }

    #[test]
    fn two_quick_presses_of_a_missing_page_leave_the_hold_as_it_was() {
        for held in [false, true] {
            let mut supervisor = flying_with(SwitchRules::default());
            let now = Instant::now();
            supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), now);
            if held {
                press(&mut supervisor, SHIP.1);
                land(&mut supervisor, Some(FLIGHT), SHIP);
            }
            let hold = supervisor.decks[DECK_A].manual;
            let page = current(&supervisor);
            press(&mut supervisor, 20);
            press(&mut supervisor, 20);
            end(
                &mut supervisor,
                ("StarDeck Full", 20),
                Outcome::Unclear(page),
            );
            assert_eq!(supervisor.decks[DECK_A].manual, hold);
            let moved = send(&mut supervisor, &walking(), now);
            assert_eq!(moved, if held { vec![] } else { vec![ON_FOOT] });
        }
    }

    #[test]
    fn a_context_change_during_a_press_moves_the_deck_only_if_the_press_fails() {
        for (outcome, moved) in [
            (Outcome::Refused { pressed: true }, vec![ON_FOOT]),
            (Outcome::Unclear(Some(FLIGHT.1)), vec![ON_FOOT]),
            (Outcome::Opened, vec![]),
        ] {
            let mut supervisor = flying_with(SwitchRules::default());
            let now = Instant::now();
            supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), now);
            press(&mut supervisor, OWN_FULL.1);
            assert!(send(&mut supervisor, &walking(), now).is_empty());
            end(&mut supervisor, OWN_FULL, outcome);
            assert_eq!(send(&mut supervisor, &walking(), now), moved, "{outcome:?}");
        }
    }

    #[test]
    fn a_context_that_wants_the_page_being_pressed_still_gets_its_fallback() {
        let mut supervisor = flying_with(on_foot_added());
        let now = Instant::now();
        press(&mut supervisor, OWN_FULL.1);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        end(
            &mut supervisor,
            OWN_FULL,
            Outcome::Refused { pressed: true },
        );
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
        refuse(&mut supervisor, OWN_FULL);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
    }

    #[test]
    fn an_unclear_end_takes_the_page_the_keys_name_without_a_hold() {
        for (shows, page) in [(Some(FLIGHT.1), Some(FLIGHT.1)), (None, None)] {
            let mut supervisor = flying_with(SwitchRules::default());
            press(&mut supervisor, SHIP.1);
            assert!(end(&mut supervisor, SHIP, Outcome::Unclear(shows)));
            assert_eq!(current(&supervisor), page);
            assert!(supervisor.decks[DECK_A].manual.is_none());
            assert_eq!(walk(&mut supervisor, &[walking()]), vec![ON_FOOT]);
        }
    }

    #[test]
    fn an_unclear_end_on_the_pressed_page_keeps_the_hold() {
        let mut supervisor = flying_with(SwitchRules::default());
        press(&mut supervisor, SHIP.1);
        end(&mut supervisor, SHIP, Outcome::Unclear(Some(SHIP.1)));
        assert!(supervisor.decks[DECK_A].manual.is_some());
    }

    #[test]
    fn a_page_turned_by_hand_while_tracking_starts_a_hold() {
        for shows in [Some(SHIP.1), None] {
            let mut supervisor = flying_with(SwitchRules::default());
            let now = Instant::now();
            supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), now);
            assert_eq!(send(&mut supervisor, &walking(), now), vec![ON_FOOT]);
            end(&mut supervisor, ON_FOOT, Outcome::Turned(shows));
            assert_eq!(current(&supervisor), shows);
            assert!(send(&mut supervisor, &flying(), now).is_empty());
        }
    }

    #[test]
    fn keys_while_tracking_change_only_the_counts() {
        let mut supervisor = armed();
        let _ = supervisor.install_switches();
        supervisor.note_sent(DECK_A);
        let note = supervisor.note_page(DECK_A, &on_full(1), Instant::now());
        assert_eq!(
            note,
            PageNote {
                page_changed: false,
                newly_installed: true
            }
        );
        assert_eq!(current(&supervisor), Some(ON_FOOT.1));
        assert_eq!(supervisor.decks[DECK_A].placements, 1);
        assert!(supervisor.decks[DECK_A].manual.is_none());
    }

    #[test]
    fn next_and_previous_from_an_added_or_unknown_page_open_the_first_and_last_official_page() {
        for (to, page) in [(NavTarget::Next, 0), (NavTarget::Previous, 8)] {
            let mut supervisor = armed();
            let _ = report(&mut supervisor, DECK_A, &placed(OWN_FULL));
            assert_eq!(turn(&mut supervisor, DECK_A, to).expect("moves").page, page);

            press(&mut supervisor, SHIP.1);
            end(&mut supervisor, SHIP, Outcome::Unclear(None));
            assert_eq!(turn(&mut supervisor, DECK_A, to).expect("moves").page, page);
        }
    }

    #[test]
    fn after_a_plugin_restart_saved_values_identify_an_added_page() {
        let mut supervisor = armed();
        supervisor.set_rules(on_foot_added());
        assert!(report(&mut supervisor, DECK_A, &placed(OWN_FULL)));
        assert_eq!(current(&supervisor), Some(OWN_FULL.1));
        assert!(walk(&mut supervisor, &[walking()]).is_empty());
    }

    #[test]
    fn install_opens_an_official_page_and_the_added_page_follows_the_first_key() {
        let mut supervisor = armed();
        supervisor.set_rules(on_foot_added());
        supervisor.set_enabled(false);
        assert!(walk(&mut supervisor, &[walking()]).is_empty());
        let switches = supervisor.install_switches();
        assert_eq!((switches[0].profile, switches[0].page), ON_FOOT);
        supervisor.set_enabled(true);
        supervisor.decks.get_mut(DECK_A).expect("attached").force = false;
        let now = Instant::now();
        assert!(
            send(&mut supervisor, &walking(), now).is_empty(),
            "the install still waits its turn"
        );
        supervisor.note_sent(DECK_A);
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        land(&mut supervisor, None, ON_FOOT);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
    }

    #[test]
    fn a_launch_opens_an_official_page_and_the_added_page_follows() {
        let mut supervisor = launched(&[(DECK_A, FULL)]);
        supervisor.set_rules(on_foot_added());
        assert_eq!(
            launch_targets(&supervisor.launch_switches()),
            vec![(DECK_A, ON_FOOT)]
        );
        supervisor.note_sent(DECK_A);
        let now = Instant::now();
        assert!(send(&mut supervisor, &walking(), now).is_empty());
        land(&mut supervisor, None, ON_FOOT);
        assert_eq!(send(&mut supervisor, &walking(), now), vec![OWN_FULL]);
    }

    #[test]
    fn a_resize_opens_an_official_page_and_the_added_page_follows() {
        let count = |supervisor: &ProfileSupervisor| supervisor.official_pages(DECK_A);
        for from_added in [true, false] {
            let mut supervisor = mobile(5, 3);
            supervisor.set_rules(on_foot_added());
            let now = Instant::now();
            supervisor.set_manual(ManualMode::Hold, Duration::from_secs(30), now);
            let old = if from_added {
                on("StarDeck Mobile", count(&supervisor).expect("ships"))
            } else {
                on("StarDeck Mobile", 0)
            };
            let _ = report(&mut supervisor, DECK_A, &old);
            supervisor.set_enabled(false);
            assert!(send(&mut supervisor, &walking(), now).is_empty());
            assert!(supervisor.resize(DECK_A, kind(MOBILE, 8, 4), now));
            let _ = report(&mut supervisor, DECK_A, &old);

            let moved = refit_targets(&mut supervisor, now + REFIT_SETTLE);
            let official = count(&supervisor).expect("ships");
            assert_eq!(moved.len(), 1);
            assert!(moved[0].1 < official);
            supervisor.note_sent(DECK_A);
            land(&mut supervisor, Some((moved[0].0, 0)), moved[0]);
            supervisor.enabled = true;
            assert_eq!(
                send(&mut supervisor, &walking(), now),
                vec![(moved[0].0, official)]
            );
        }
    }

    #[test]
    fn a_release_returns_a_deck_on_an_added_page_once_its_keys_are_learned() {
        let mut supervisor = armed();
        press(&mut supervisor, OWN_FULL.1);
        assert!(supervisor.release().is_empty(), "no recognised key");

        let mut supervisor = armed();
        press(&mut supervisor, OWN_FULL.1);
        land(&mut supervisor, None, OWN_FULL);
        assert_eq!(supervisor.release(), vec![DECK_A.to_owned()]);
    }

    #[test]
    fn a_release_while_tracking_waits_for_the_keys() {
        let released = |to: Option<Target>, launch: bool| {
            let mut supervisor = flying_with(SwitchRules::default());
            press(&mut supervisor, OWN_FULL.1);
            supervisor.note_gone(DECK_A, &placed(FLIGHT));
            assert!(supervisor.release().is_empty());
            assert!(supervisor.take_released_late().is_empty());
            if launch {
                let _ = supervisor.launch_switches();
            }
            match to {
                Some(to) => land(&mut supervisor, None, to),
                None => {
                    end(&mut supervisor, OWN_FULL, Outcome::Opened);
                }
            }
            supervisor.take_released_late()
        };
        assert_eq!(released(Some(OWN_FULL), false), vec![DECK_A.to_owned()]);
        assert!(released(None, false).is_empty(), "the deck went elsewhere");
        assert!(
            released(Some(OWN_FULL), true).is_empty(),
            "the game is back"
        );
    }

    #[test]
    fn a_release_leaves_a_deck_moved_away_from_an_added_page() {
        let mut supervisor = armed();
        press(&mut supervisor, OWN_FULL.1);
        land(&mut supervisor, None, OWN_FULL);
        supervisor.note_gone(DECK_A, &placed(OWN_FULL));
        assert!(supervisor.release().is_empty());
    }
}

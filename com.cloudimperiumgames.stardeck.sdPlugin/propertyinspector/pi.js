'use strict';

// Property Inspector for all seven action types.
//
// Settings this writes, by action UUID — the plugin reads the same keys:
//
//   trigger           { action_name: string, hold_to_confirm: bool, ...face }
//   state-toggle      { field_id: string, ...face, toggle look, label }
//   gauge             { field_id: string, ...face, label, number, visual (incl. tape) }
//   annunciator       { field_id: string, ...face }
//   status (Game)     { gk_view, gk_demo_color, gm_window, gm_low_fps, gm_low_secs, gm_frame, gm_color, status_fx_*, label, press_*, see_through }
//   encoder-master-mode { ...segment look }
//   encoder-instruments { fd_start, fd_hdg..fd_g, fd_auto, fd_atmo_ref, fd_g_caution, fd_g_danger, ...segment look, turn_*, press_* }
//   encoder-navigation { navd_start, navd_auto, navd_push, ...segment look }
//   navigation        { nk_animate, nk_frame, nk_color, ...face }
//   mission           { ms_press, ms_progress, ms_critical, ms_frame, ms_color, ms_obj_color, label, ...face }
//   encoder-mission   { msd_start, msd_auto, msd_announce, ms_critical, ms_obj_color, ...segment look }
//   encoder-game      { gmd_start, gm_low_fps, gm_low_secs, ...segment look }
//   flight-instrument { fi_metric, fi_display, fi_spd_unit, fi_spd_top, fi_atmo_ref, fi_frame, fi_color, fi_press, label, ...face }
//   pilot             { pl_view, pl_frame, pl_seat, pl_color, pl_press, label, ...face }
//   encoder-pilot     { pld_start, pld_style, pld_auto, pld_seat, ...segment look }
//   ship-status       { ss_vital, ss_display, ss_frame, ss_color, ss_press, label, ...face }
//   encoder-ship      { ssd_start, ssd_all, ssd_def, ssd_fuel, ssd_arms, ssd_auto, ssd_logo, ...segment look, press, turn }
//   page-nav          { nav_kind, nav_page, nav_also, nav_label, nav_icon, nav_image, nav_color, ...face }
//
// `face` is the look every keypad key shares: background, bg_opacity, art_blend / bg_color and
// dead_tint. The full list per action is `ACTION_SETTINGS` in `settings.rs`, which
// `tests/settings_seam.rs` holds against this page's markup.
//
// **An absent setting means "the default", and the plugin owns the defaults.** A <select> option
// whose value is '' therefore *removes* its setting rather than writing an empty string, and
// checkboxes and colour inputs show their `data-default` until the user touches them.
//
// Every picker stores a `fields.toml` id, never a proto path and never an action name — the toggle
// bindings live in the catalog, so the plugin resolves id -> action at press time and a renamed
// proto path stays a one-place edit.

// The ten annunciator systems are fixed by the proto, so this list is static rather than
// generated. The ids are their `fields.toml` entries, which keeps the plugin on one lookup path.
const ANNUNCIATORS = [
  { id: 'ann_pwr', label: 'Power' },
  { id: 'ann_wpn', label: 'Weapons' },
  { id: 'ann_thr', label: 'Thrusters' },
  { id: 'ann_shld', label: 'Shields' },
  { id: 'ann_cool', label: 'Cooling' },
  { id: 'ann_qdrv', label: 'Quantum Drive' },
  { id: 'ann_radr', label: 'Radar' },
  { id: 'ann_prox', label: 'Proximity' },
  { id: 'ann_hit', label: 'Hit' },
  { id: 'ann_misl', label: 'Missile' },
];

let websocket = null;
let piUuid = null;
let actionUuid = null;
let settings = {};
let sectionMatched = false;

// The live `ListTriggerableActions` result the plugin pushes on `propertyInspectorDidAppear`,
// or null while none has arrived. **Live wins**: `window.SC_ACTIONS` is a
// build-time snapshot of actions.toml, which is itself a snapshot of the game's action list, so it
// is one hop further from the truth and is only consulted when there is no wire to prefer. The
// variable is what makes the precedence a single decision rather than one per call site.
let liveActions = null;

// Plugin-wide settings, as last received. Null until `didReceiveGlobalSettings` arrives — and the
// global controls stay disabled until then, because writing before reading would replace every
// other global the plugin holds with just the one that changed.
let globalSettings = null;

// The allowlist drift, as pushed alongside the list. Null until the plugin reports one.
let actionDrift = null;

// Whether the plugin uses a game on another computer. Local until the plugin says so.
let gameIsRemote = false;

// The registration info the app passes the inspector, for its `devices`. Null if it did not parse.
let registrationInfo = null;

let keyDevice = null;

// The plugin's `[{device, name, pages, names}]`: each attached deck and its official pages.
let deckPages = [];

// The page names the generated profiles use, in their order. Kept valid JSON: a test parses it.
const PAGE_NAMES = ["Flight", "Ship", "Ship Weapons", "Ship IFCS", "On Foot", "Social", "Mining", "Salvage", "Scanning"];

// The pages a player adds, by their place after a deck's official ones. Kept valid JSON: a test parses it.
const ADDED_PAGES = [
  { "value": "added:1", "label": "Your page 1" },
  { "value": "added:2", "label": "Your page 2" },
  { "value": "added:3", "label": "Your page 3" },
  { "value": "added:4", "label": "Your page 4" },
  { "value": "added:5", "label": "Your page 5" }
];

// TODO(verify): the app refuses an eleventh page in a profile.
const MAX_PAGES = 10;

// The Decks list's name for each device type the app reports. Kept valid JSON: a test parses it.
const DECK_KINDS = {
  "0": "Stream Deck MK.2",
  "1": "Stream Deck Mini",
  "2": "Stream Deck XL",
  "3": "Stream Deck Mobile",
  "7": "Stream Deck +",
  "9": "Stream Deck Neo",
  "11": "Virtual Stream Deck",
  "12": "Galleon 100 SD",
  "13": "Stream Deck + XL"
};

// What Reset writes: the plugin's default for every auto-switch key. Kept valid JSON: a test parses it.
const AUTO_SWITCH_DEFAULTS = {
  "auto_profile_switch": true,
  "profile_flight_page": "Flight",
  "profile_space_page": "same",
  "profile_crew_page": "Ship",
  "profile_gunner_page": "Ship Weapons",
  "profile_on_foot_page": "On Foot",
  "profile_eva_page": "same",
  "profile_mining_page": "Mining",
  "profile_salvage_page": "Salvage",
  "profile_scanning_page": "Scanning",
  "profile_submodes_from_crew": true,
  "profile_switch_delay": 1,
  "profile_altitude_delay": 3,
  "profile_manual": "stay",
  "profile_manual_return": 30,
  "profile_decks_off": [],
  "profile_on_launch": true
};

// What Reset terrain warning writes: the plugin's default for every terrain key. Kept valid JSON: a test parses it.
const TERRAIN_DEFAULTS = {
  "terrain_caution": 800,
  "terrain_warning": 500,
  "terrain_critical": 100,
  "terrain_when": "descending"
};

// What Reset theme writes: the plugin's default for every role. Kept valid JSON: a test parses it.
const THEME_DEFAULTS = {
  "theme_accent": "#3d9df2",
  "theme_mode": "#9b7cf2",
  "theme_danger": "#ff4136",
  "theme_caution": "#d9a441",
  "theme_active": "#ffd01c",
  "theme_ready": "#4cd96a",
  "theme_charge": "#2fc4a8",
  "theme_label": "#8fb3d9",
  "theme_value": "#eaf4ff",
  "theme_track": "#16263a",
  "theme_face": "#0a1220",
  "theme_absent": "#4f6378"
};

// The Stream Deck app calls this global with the same five arguments it passes the plugin binary.
function connectElgatoStreamDeckSocket(inPort, inPropertyInspectorUUID, inRegisterEvent, inInfo, inActionInfo) {
  piUuid = inPropertyInspectorUUID;
  try {
    registrationInfo = JSON.parse(inInfo);
  } catch (error) {
    registrationInfo = null;
  }

  const actionInfo = JSON.parse(inActionInfo);
  actionUuid = actionInfo.action;
  keyDevice = actionInfo.device;
  settings = (actionInfo.payload && actionInfo.payload.settings) || {};

  buildColourControls(document);
  buildIconPickers(document);
  showSection();
  populatePickers();
  applySettings();
  bindInputs();
  bindGlobals();

  websocket = new WebSocket('ws://127.0.0.1:' + inPort);

  websocket.onopen = () => {
    send({ event: inRegisterEvent, uuid: piUuid });
    send({ event: 'getGlobalSettings', context: piUuid, id: 'inspector' });
    if (sectionMatched) {
      setStatus('');
    }
  };

  websocket.onmessage = (message) => {
    let event;
    try {
      event = JSON.parse(message.data);
    } catch (error) {
      return;
    }
    handle(event);
  };

  websocket.onclose = () => setStatus('Disconnected from Stream Deck.');
  websocket.onerror = () => setStatus('Stream Deck connection failed.');
}

function handle(event) {
  switch (event.event) {
    case 'didReceiveGlobalSettings':
      globalSettings = (event.payload && event.payload.settings) || {};
      applyGlobalSettings();
      break;

    case 'didReceiveSettings':
      settings = (event.payload && event.payload.settings) || {};
      // Rebuilt, not just reapplied: a binding that arrives here and is not in the current list
      // needs the same rescue an already-loaded one gets, or the picker blanks (`preserveBinding`).
      populateActionPicker(liveActions);
      applySettings();
      break;

    // The plugin's answer to `propertyInspectorDidAppear`: the live ListTriggerableActions result
    // so the picker reflects the connected game version, and the allowlist drift.
    //
    // `source` is what distinguishes "the game answered with nothing" from "there is no game".
    // Testing `payload.actions` alone would collapse the two, and an empty live list would then
    // silently show the bundled one as though it were current.
    case 'sendToPropertyInspector':
      onPluginMessage(event.payload || {});
      break;

    default:
      break;
  }
}

function onPluginMessage(payload) {
  if (payload.source !== 'live' && payload.source !== 'none') {
    // Not one of ours. A future message type must not be able to blank the picker.
    return;
  }
  // `none` means the session went away, so the bundled list takes over again rather than a list
  // that described a game which is no longer running.
  gameIsRemote = payload.remote === true;
  applyRemote();
  showPassphraseRefused(payload.passphrase_refused === true);
  showPassphraseSource(payload.passphrase_source);
  if (Array.isArray(payload.installed_decks) && globalSettings !== null) {
    // The plugin owns this key; keeping it here stops a later save from dropping it.
    globalSettings.installed_decks = payload.installed_decks;
  }
  liveActions =
    payload.source === 'live' && Array.isArray(payload.actions) ? payload.actions : null;
  actionDrift = payload.drift || null;
  deckPages = Array.isArray(payload.deck_pages) ? payload.deck_pages : [];
  populateActionPicker(liveActions);
  applySettings();
  renderDrift();
  renderAddedPages();
}

function send(payload) {
  if (websocket && websocket.readyState === WebSocket.OPEN) {
    websocket.send(JSON.stringify(payload));
  }
}

function saveSettings() {
  send({ event: 'setSettings', context: piUuid, payload: settings });
}

function setStatus(text) {
  const bar = document.getElementById('status-bar');
  bar.textContent = text;
  bar.hidden = text === '';
}

// -------------------------------------------------------------------------------------------
// Sections
// -------------------------------------------------------------------------------------------

function showSection() {
  sectionMatched = false;
  for (const section of document.querySelectorAll('section[data-action]')) {
    const visible = sameAction(section.dataset.action);
    section.hidden = !visible;
    sectionMatched = sectionMatched || visible;
  }
  if (!sectionMatched) {
    setStatus('No settings for ' + actionUuid + '.');
  }

  // The death tint is a keypad-key feature; an encoder's or the Game key's inspector does not
  // show its plugin-wide setting.
  const global = document.getElementById('global-settings');
  if (global) {
    const section = currentSection();
    global.hidden = !(section && section.querySelector('[data-setting="dead_tint"]'));
  }
}

function currentSection() {
  return [...document.querySelectorAll('section[data-action]')].find((section) =>
    sameAction(section.dataset.action)
  ) || null;
}

// Stream Deck 7.5 lowercases action UUIDs, so they are compared without regard to case.
function sameAction(uuid) {
  return typeof uuid === 'string' && typeof actionUuid === 'string'
    && uuid.toLowerCase() === actionUuid.toLowerCase();
}

// -------------------------------------------------------------------------------------------
// Pickers
// -------------------------------------------------------------------------------------------

function fieldLabel(field) {
  return field.unit ? field.long_label + ' (' + field.unit + ')' : field.long_label;
}

function option(value, label, disabled) {
  const element = document.createElement('option');
  element.value = value;
  element.textContent = label;
  if (disabled) {
    element.disabled = true;
  }
  return element;
}

function populatePickers() {
  const section = currentSection();
  if (!section) {
    return;
  }

  // `all` includes ReadOnly; `writable` is the intersection of the display set and the
  // trigger set, which is what a state-toggle has to be.
  for (const select of section.querySelectorAll('[data-fields]')) {
    const fields = window.SC_FIELDS.filter(
      (field) => select.dataset.fields === 'all' || field.access !== 'ReadOnly'
    );
    fields.sort((a, b) => fieldLabel(a).localeCompare(fieldLabel(b)));
    for (const field of fields) {
      select.appendChild(option(field.id, fieldLabel(field)));
    }
  }

  for (const select of section.querySelectorAll('[data-annunciators]')) {
    for (const system of ANNUNCIATORS) {
      select.appendChild(option(system.id, system.label));
    }
  }

  populateActionPicker(liveActions);
}

// `actions` is the live [{name, category}] list from the plugin, or null when none has arrived.
// Live wins; the build-time snapshot is consulted only for null.
//
// Whatever the key is already bound to stays selectable either way — see `preserveBinding`.
// Every action picker in the open section: the trigger's own, and the `data-actions` pickers of
// the keys whose press can be given an action. Each stores under its own `data-setting`.
function populateActionPicker(actions) {
  const section = currentSection();
  if (!section) {
    return;
  }
  const pickers = [...section.querySelectorAll('[data-actions]')];
  const trigger = section.querySelector('#trigger-action');
  if (trigger && !pickers.includes(trigger)) {
    pickers.push(trigger);
  }
  for (const select of pickers) {
    fillActionPicker(select, actions);
  }
}

function fillActionPicker(select, actions) {
  const key = select.dataset.setting;
  const hint = document.getElementById(select.id + '-hint') || { textContent: '' };
  select.textContent = '';

  // Fall back to the build-time snapshot of actions.toml. Without this the picker
  // is unusable with the game closed — the key cannot be bound at all, so the trigger action is
  // dead on arrival for anyone configuring their deck before launching.
  let usingFallback = false;
  if (!actions) {
    actions = window.SC_ACTIONS || null;
    usingFallback = actions !== null;
  }

  if (!actions) {
    if (settings[key]) {
      select.appendChild(option(settings[key], settings[key]));
    } else {
      select.appendChild(option('', 'Waiting for the game…', true));
    }
    hint.textContent = 'Start the game to list its actions.';
    return;
  }

  const byCategory = new Map();
  for (const action of actions) {
    if (!byCategory.has(action.category)) {
      byCategory.set(action.category, []);
    }
    byCategory.get(action.category).push(action);
  }

  // An optional picker starts on nothing chosen, so opening the inspector cannot bind an action.
  if (select.dataset.actions === 'optional') {
    select.appendChild(option('', 'Choose an action…'));
  } else if (select.dataset.actions === 'nothing') {
    select.appendChild(option('none', 'Nothing'));
  }

  const grouped = [...byCategory].sort((a, b) => a[0].localeCompare(b[0]));
  for (const [category, members] of grouped) {
    const group = document.createElement('optgroup');
    group.label = category;
    const byName = [...members].sort((a, b) => a.name.localeCompare(b.name));
    for (const action of byName) {
      group.appendChild(option(action.name, action.name));
    }
    select.appendChild(group);
  }

  const preserved = preserveBinding(select, actions, settings[key]);
  hint.textContent = usingFallback
    ? actions.length + ' actions from the bundled list. Start the game for its own list.'
    : actions.length + ' actions from the running game.';
  if (preserved) {
    hint.textContent +=
      ' Kept ' + preserved + ', which is not in this list.';
  }
}

// Keep a binding the list does not contain.
//
// A <select> silently deselects a value it has no <option> for, and the next change to any other
// control on the panel would then save the blank back over the binding. That must not happen just
// because the inspector was opened: the game the key was configured against may be a patch behind
// or a patch ahead, and either way the action is the user's, not ours to drop. Returns the name if
// one had to be rescued, so the hint can say why an unfamiliar entry is in the list.
function preserveBinding(select, actions, bound) {
  if (!bound || actions.some((action) => action.name === bound)) {
    return null;
  }
  const group = document.createElement('optgroup');
  group.label = 'Not offered by this game';
  group.appendChild(option(bound, bound));
  select.insertBefore(group, select.firstChild);
  return bound;
}

// The allowlist drift between actions.toml and the live list from the game.
//
// The two directions are not symmetrical and are not presented as though they were. Actions the
// game has that we do not are informational — today that is ~101 of 111 by design, actions.toml
// being a deliberate seed — and cannot break anything, because the picker never offers them. The
// reverse is the one that costs the user a key: it is listed, bindable, and answers UNKNOWN_ACTION
// when pressed.
function renderDrift() {
  const block = document.getElementById('drift');
  if (!block) {
    return;
  }
  const missing = (actionDrift && actionDrift.missing_from_game) || [];
  const unknown = (actionDrift && actionDrift.unknown_to_plugin) || [];

  const danger = document.getElementById('drift-missing');
  danger.hidden = missing.length === 0;
  if (missing.length > 0) {
    danger.textContent =
      missing.length +
      ' action(s) this plugin offers are missing from the running game. A key bound to one will ' +
      'do nothing when pressed: ' +
      missing.join(', ');
  }

  const notice = document.getElementById('drift-unknown');
  notice.hidden = unknown.length === 0;
  if (unknown.length > 0) {
    notice.textContent =
      'The game offers ' +
      unknown.length +
      ' action(s) this plugin has no bundled artwork or label for. They are selectable above.';
  }

  block.hidden = missing.length === 0 && unknown.length === 0;
}

// -------------------------------------------------------------------------------------------
// Settings <-> inputs
// -------------------------------------------------------------------------------------------

function applySettings() {
  const section = currentSection();
  if (!section) {
    return;
  }
  for (const input of section.querySelectorAll('[data-setting]')) {
    if (input.dataset.colour !== undefined || input.dataset.iconPicker !== undefined) {
      continue;
    }
    const value = settingShown(input.dataset.setting);
    // Some defaults depend on whether there is a background — a gauge's face starts see-through
    // over one — and the control has to show what the plugin will actually do.
    const fallback =
      settings.background && input.dataset.defaultWithBackground !== undefined
        ? input.dataset.defaultWithBackground
        : input.dataset.default;
    if (input.type === 'checkbox') {
      input.checked = value === undefined ? fallback === 'true' : value === true;
    } else if (input.multiple) {
      const selected = new Set(Array.isArray(value) ? value : []);
      for (const item of input.options) {
        item.selected = selected.has(item.value);
      }
    } else if (value !== undefined) {
      input.value = shownValue(input, String(value));
    } else if (fallback !== undefined) {
      input.value = fallback;
    } else if (hasDefaultOption(input)) {
      // A <select> on its '' option is "the default". A picker without one — the action and
      // field pickers — is left alone, as it always was.
      input.value = '';
    }
  }
  updateOutputs(section);
  updateVisibility(section);
  renderColourControls();
  renderIconPickers();
}

// A press saved without a kind does what its leftover action or shortcut says, and `none` is the
// first option of every On press list.
function settingShown(name) {
  if (name !== 'press_kind') {
    return settings[name];
  }
  if (settings.press_kind) {
    return settings.press_kind === 'none' ? undefined : settings.press_kind;
  }
  if (settings.press_action) {
    return 'game';
  }
  return settings.press_keys ? 'keys' : undefined;
}

// A control lists one option for two saved values that mean the same: `data-same="saved:shown"`.
function shownValue(input, value) {
  if (input.dataset.same === undefined) {
    return value;
  }
  const [saved, shown] = input.dataset.same.split(':');
  return value === saved ? shown : value;
}

function bindInputs() {
  const section = currentSection();
  if (!section) {
    return;
  }
  for (const input of section.querySelectorAll('[data-setting]')) {
    if (input.dataset.colour !== undefined || input.dataset.iconPicker !== undefined) {
      continue;
    }
    const save = () => {
      const value = readInput(input);
      if (value === undefined) {
        delete settings[input.dataset.setting];
      } else {
        settings[input.dataset.setting] = value;
      }
      if (input.dataset.setting === 'zones' && value === 'custom') {
        prefillZones();
        applySettings();
      }
      updateVisibility(section);
      saveSettings();
    };
    input.addEventListener('change', save);
    if (input.type === 'range') {
      // The number beside a slider follows the drag; the setting is saved once, on release.
      input.addEventListener('input', () => updateOutputs(section));
    }
  }

  // The file picker is a helper for the text field beside it, not a setting of its own: what is
  // saved is the path, so a path can also be typed or pasted, and a bundled image named relative
  // to the plugin.
  for (const button of section.querySelectorAll('[data-pick]')) {
    button.addEventListener('click', () => {
      const picker = document.getElementById(button.dataset.pick);
      if (picker && picker.click) {
        picker.click();
      }
    });
  }
  for (const picker of section.querySelectorAll('[data-file-for]')) {
    picker.addEventListener('change', () => {
      const path = pickedPath(picker);
      if (path) {
        settings[picker.dataset.fileFor] = path;
        applySettings();
        saveSettings();
      }
    });
  }
  for (const button of section.querySelectorAll('[data-reset-colours]')) {
    button.addEventListener('click', () => resetColours(button));
  }
  for (const button of section.querySelectorAll('[data-clear]')) {
    button.addEventListener('click', () => {
      delete settings[button.dataset.clear];
      const field = section.querySelector('[data-setting="' + button.dataset.clear + '"]');
      if (field) {
        field.value = '';
      }
      applySettings();
      saveSettings();
    });
  }
}

// What a setting's control holds, as the plugin wants it stored. `undefined` means "remove the
// setting", which is how a control is put back to the plugin's default.
function readInput(input) {
  if (input.dataset.colour !== undefined || input.dataset.iconPicker !== undefined) {
    return settings[input.dataset.setting];
  }
  if (input.type === 'checkbox') {
    return input.checked;
  }
  if (input.multiple) {
    return [...input.selectedOptions].map((item) => item.value);
  }
  if (input.type === 'range') {
    return Number(input.value);
  }
  const value = typeof input.value === 'string' ? input.value.trim() : input.value;
  if (value === '' && input.dataset.setting === 'press_kind') {
    return 'none';
  }
  if (value === '' && input.dataset.setting !== 'action_name' && input.dataset.setting !== 'field_id') {
    return undefined;
  }
  if (input.dataset.type === 'bool') {
    return value === 'true';
  }
  return value;
}

// The Stream Deck app's webview hands back the real path; a plain browser hides it behind
// `C:\fakepath\`, in which case there is nothing useful to save.
function pickedPath(picker) {
  const file = picker.files && picker.files[0];
  const raw = (file && file.path) || picker.value || '';
  let path = raw;
  try {
    path = decodeURIComponent(raw);
  } catch (error) {
    // A literal `%` in a file name is not an escape; keep the path as it came.
  }
  return path.startsWith('C:\\fakepath\\') ? '' : path;
}

function hasDefaultOption(input) {
  return Boolean(input.options) && [...input.options].some((item) => item.value === '');
}

// `<output data-output-for="id">` shows a slider's value.
function updateOutputs(section) {
  for (const output of section.querySelectorAll('[data-output-for]')) {
    const input = document.getElementById(output.dataset.outputFor);
    if (input) {
      output.textContent = input.value + '%';
    }
  }
}

// `data-show-when="visual=line,bars"` shows a row only while that setting holds one of those
// values. An absent setting compares as ''.
// Conditions joined with `&` must all hold: `visual=progress,ring&bar_motion=droop`.
// Rows marked `data-holdable-only` show only while the key's action is one the game lets the
// plugin hold. The live list from the game says so when it has arrived; the build-time snapshot
// otherwise.
function updateHoldable(section) {
  // A trigger's action, or the game action a gauge or lamp has been given as its press.
  const name =
    settings.action_name || (settingShown('press_kind') === 'game' ? settings.press_action : undefined);
  const known = (list) => (list || []).find((action) => (action.name || action.action_name) === name);
  const entry = known(liveActions) || known(window.SC_ACTIONS);
  const holdable = Boolean(entry && entry.holdable);
  for (const row of section.querySelectorAll('[data-holdable-only]')) {
    row.hidden = !holdable;
  }
}

// A gauge's custom thresholds, each with the side and level of the field's own it starts from.
const ZONE_SETTINGS = [
  ['warn_low', 'low', 'warning'],
  ['danger_low', 'low', 'danger'],
  ['crit_low', 'low', 'critical'],
  ['warn_high', 'high', 'warning'],
  ['danger_high', 'high', 'danger'],
  ['crit_high', 'high', 'critical'],
];

function fieldZones() {
  const field = (window.SC_FIELDS || []).find((item) => item.id === settings.field_id);
  return { low: (field && field.low) || {}, high: (field && field.high) || {} };
}

function describeZones(zones) {
  const side = (name, limits) => {
    const parts = ['warning', 'danger', 'critical']
      .filter((level) => limits[level] !== undefined)
      .map((level) => level + ' ' + limits[level]);
    return parts.length ? name + ': ' + parts.join(', ') : '';
  };
  const sides = [side('At or below', zones.low), side('at or above', zones.high)].filter(Boolean);
  return sides.length
    ? 'This field turns ' + sides.join('; ') + '.'
    : 'This field has no thresholds. Choose Custom to set your own.';
}

// Custom starts from the field's own thresholds rather than from nothing.
function prefillZones() {
  if (ZONE_SETTINGS.some(([name]) => settings[name] !== undefined)) {
    return;
  }
  const zones = fieldZones();
  for (const [name, side, level] of ZONE_SETTINGS) {
    if (zones[side][level] !== undefined) {
      settings[name] = String(zones[side][level]);
    }
  }
}

function updateVisibility(section) {
  for (const summary of section.querySelectorAll('[data-zones-summary]')) {
    summary.textContent = describeZones(fieldZones());
  }
  updateHoldable(section);
  for (const row of section.querySelectorAll('[data-show-when]')) {
    row.hidden = !row.dataset.showWhen.split('&').every((condition) => {
      const [name, values] = condition.split('=');
      const held = settingShown(name);
      const current = held === undefined ? '' : String(held);
      return values.split(',').includes(current);
    });
  }
  repickHiddenOptions(section);
}

// A select whose chosen option was just hidden moves to a visible option with the same value, or
// else to its first visible one, and saves that: options can belong to one choice of another
// setting, like a Flight Instrument's displays.
function repickHiddenOptions(section) {
  let changed = false;
  for (const select of section.querySelectorAll('select[data-setting]')) {
    const chosen = select.options[select.selectedIndex];
    if (!chosen || !chosen.hidden) {
      continue;
    }
    const visible = [...select.options].filter((item) => !item.hidden);
    const next = visible.find((item) => item.value === chosen.value) || visible[0];
    if (!next) {
      continue;
    }
    select.selectedIndex = next.index;
    if (next.value === chosen.value) {
      continue;
    }
    if (next.value === '') {
      delete settings[select.dataset.setting];
    } else {
      settings[select.dataset.setting] = next.value;
    }
    changed = true;
  }
  if (changed) {
    saveSettings();
  }
}

// `data-global-show-when` is `data-show-when` against the plugin-wide settings, which arrive
// separately. `name=a,b` shows the row while the setting is one of those values (absent reads as
// ''); `name=!a,b` while it is none of them.
function updateGlobalVisibility() {
  for (const row of document.querySelectorAll('[data-global-show-when]')) {
    const [name, spec] = row.dataset.globalShowWhen.split('=');
    const value = globalSettings && globalSettings[name] !== undefined ? String(globalSettings[name]) : '';
    const negate = spec.startsWith('!');
    const listed = (negate ? spec.slice(1) : spec).split(',').includes(value);
    row.hidden = negate ? listed : !listed;
  }
}

function applyGlobalSettings() {
  for (const input of document.querySelectorAll('[data-global]')) {
    if (input.dataset.colour !== undefined) {
      continue;
    }
    input.disabled = false;
    if (input.dataset.type === 'decks') {
      continue;
    }
    showGlobal(input);
  }
  renderDecks();
  updateGlobalVisibility();
  renderAddedPages();
  renderColourControls();
  showHostProblem();
  applyRemote();
}

// A game on another computer has no profile or process on this one to read or watch.
function applyRemote() {
  for (const line of document.querySelectorAll('[data-remote-only]')) {
    line.hidden = !gameIsRemote;
  }
  for (const id of ['global-passphrase-from-game', 'global-profile-on-launch']) {
    const control = document.getElementById(id);
    if (control) {
      const wasDisabled = control.disabled;
      control.disabled = gameIsRemote || globalSettings === null;
      if (gameIsRemote) {
        // Only the display changes; the saved choice returns with a local game.
        control.checked = false;
      } else if (wasDisabled && !control.disabled) {
        showGlobal(control);
      }
    }
  }
}

function showGlobal(input) {
  if (input.dataset.colour !== undefined) {
    return;
  }
  if (input.dataset.pages !== undefined) {
    const value = pageValue(input);
    fillPageSelect(input, value);
    input.value = value;
    return;
  }
  const stored = globalSettings[input.dataset.global];
  if (input.type === 'checkbox') {
    input.checked = stored === undefined ? input.dataset.default === 'true' : stored === true;
    return;
  }
  if (stored !== undefined && stored !== '') {
    input.value = String(stored);
  } else if (input.type === 'number' || input.dataset.type === 'host') {
    // Without a default of its own, the placeholder shows the plugin's default or an example host.
    input.value = input.dataset.default || '';
  }
}

// What a page row stands for, read the way the plugin reads it: trimmed, blank as the row's
// default, and "same" only on a row that has a fallback.
function pageValue(select) {
  const key = select.dataset.global;
  const stored = storedPage(key);
  const seatRow = key === 'profile_crew_page' || key === 'profile_gunner_page';
  if (stored === '' && seatRow && globalSettings.profile_flight_when === 'seat') {
    // The old Flight when "In any vehicle seat" still applies until the row is set.
    return 'same';
  }
  if (stored === '' && key === 'profile_gunner_page' && storedPage('profile_crew_page') !== '') {
    // A gunner seat followed the crew row before it had a row of its own.
    return 'same';
  }
  if (stored === '' || (stored === 'same' && !select.dataset.pages)) {
    return select.dataset.default;
  }
  return shippedPage(stored) || stored;
}

function storedPage(key) {
  const raw = globalSettings[key];
  const stored = typeof raw === 'string' ? raw.trim() : '';
  const unknownAdded = stored.startsWith('added:') && !ADDED_PAGES.some((page) => page.value === stored);
  return unknownAdded ? '' : stored;
}

function shippedPage(name) {
  return findPage(PAGE_NAMES, name);
}

// Matched as the plugin matches it: trimmed, ASCII case ignored.
function findPage(names, name) {
  const fold = (text) => text.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase());
  const wanted = fold(name);
  return names.find((page) => fold(page) === wanted) || null;
}

// What the game accepts: printable ASCII, at most 128 characters once trimmed. `null` means fine.
function passphraseProblem(text) {
  if (!/^[\x20-\x7e]*$/.test(text)) {
    return 'Use only letters, digits, spaces and the symbols on a US keyboard.';
  }
  if (text.length > 128) {
    return 'The passphrase can be at most 128 characters.';
  }
  return null;
}

// Why the plugin would refuse this host, by the rule in `settings.rs`, `fn usable_host`. `null` means fine.
function hostProblem(text) {
  const bracketed = text.match(/^\[(.*)\]$/);
  const isName = (name) => /^[A-Za-z0-9._-]+$/.test(name);
  if (!bracketed && isName(text)) {
    return null;
  }
  if (bracketed || text.includes(':')) {
    const address = bracketed ? bracketed[1] : text;
    const zone = address.indexOf('%');
    if (isIpv6(zone < 0 ? address : address.slice(0, zone)) && (zone < 0 || isName(address.slice(zone + 1)))) {
      return null;
    }
  }
  if (/^([^:/]+|\[.*\]):\d+$/.test(text)) {
    return 'Enter only the address or name here. The port goes in the Port field.';
  }
  return 'Use an IP address or a computer name, such as 192.168.1.20 or GAMING-PC.';
}

function isIpv6(text) {
  const sides = text.split('::');
  if (sides.length > 2) {
    return false;
  }
  const last = sides[sides.length - 1].split(':');
  const octet = '(25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)';
  if (new RegExp('^' + octet + '(\\.' + octet + '){3}$').test(last[last.length - 1])) {
    // A closing IPv4 address stands for two groups.
    last.splice(-1, 1, '0', '0');
    sides[sides.length - 1] = last.join(':');
  }
  const groups = sides.flatMap((side) => (side === '' ? [] : side.split(':')));
  return groups.every((group) => /^[0-9a-f]{1,4}$/i.test(group))
    && (sides.length === 2 ? groups.length < 8 : groups.length === 8);
}

function showHostProblem() {
  const input = document.getElementById('global-host');
  const hint = document.getElementById('global-host-error');
  if (!input || !hint || globalSettings === null) {
    return;
  }
  const text = input.value.trim();
  let problem = null;
  if (text !== '') {
    problem = hostProblem(text);
  } else if (globalSettings.remote_enabled === true) {
    problem = 'Enter the address or name of the computer that runs the game.';
  }
  hint.textContent = problem || '';
  hint.hidden = problem === null;
}

function showPassphraseError(problem) {
  const hint = document.getElementById('global-passphrase-error');
  if (hint) {
    hint.textContent = problem || '';
    hint.hidden = problem === null;
  }
}

// Where the plugin got the passphrase: `{game: channel}`, `"manual"` or nothing.
function showPassphraseSource(source) {
  const hint = document.getElementById('global-passphrase-source');
  if (!hint) {
    return;
  }
  let text = null;
  if (source && typeof source === 'object' && typeof source.game === 'string') {
    text = 'Using the passphrase from the game (' + source.game + ').';
  } else if (source === 'manual') {
    const box = document.getElementById('global-passphrase-from-game');
    if (box && box.checked && !gameIsRemote) {
      text = 'Game profile not found; using the passphrase above.';
    }
  }
  hint.textContent = text || '';
  hint.hidden = text === null;
}

// The game refused the saved passphrase: say so, and open the plugin settings where it is entered.
function showPassphraseRefused(refused) {
  const hint = document.getElementById('global-passphrase-refused');
  if (hint) {
    hint.hidden = !refused;
  }
  const group = document.getElementById('plugin-wide');
  if (refused && group) {
    group.open = true;
  }
}

// A number the plugin would refuse is not saved: the field goes back to what is stored.
function numberInRange(input, text) {
  const number = Number(text);
  if (!Number.isFinite(number)) {
    return null;
  }
  if (input.dataset.whole !== undefined && !Number.isInteger(number)) {
    return null;
  }
  const min = input.min === undefined || input.min === '' ? -Infinity : Number(input.min);
  const max = input.max === undefined || input.max === '' ? Infinity : Number(input.max);
  return number < min || number > max ? null : number;
}

// -------------------------------------------------------------------------------------------
// Plugin-wide settings
// -------------------------------------------------------------------------------------------

// Bound on every inspector, whichever section it shows: these settings move every deck.
function bindGlobals() {
  for (const select of document.querySelectorAll('select[data-pages]')) {
    fillPageSelect(select, select.dataset.default);
    select.value = select.dataset.default;
  }
  for (const input of document.querySelectorAll('[data-global]')) {
    if (input.dataset.type === 'decks' || input.dataset.colour !== undefined) {
      continue;
    }
    input.addEventListener('change', () => {
      if (globalSettings === null) {
        return;
      }
      const key = input.dataset.global;
      const value = typeof input.value === 'string' ? input.value.trim() : input.value;
      if (input.type === 'checkbox') {
        globalSettings[key] = input.checked;
      } else if (input.dataset.type === 'number' && value === '') {
        // An emptied number field goes back to the plugin's default.
        delete globalSettings[key];
        showGlobal(input);
      } else if (input.dataset.type === 'number') {
        const number = numberInRange(input, value);
        if (number === null) {
          showGlobal(input);
          return;
        }
        // The plugin reads tenths of a second, so a tenths field saves and shows what it will use.
        globalSettings[key] = input.step === '0.1' ? Math.round(number * 10) / 10 : number;
        input.value = String(globalSettings[key]);
      } else if (input.dataset.type === 'passphrase') {
        const problem = passphraseProblem(value);
        showPassphraseError(problem);
        if (problem !== null) {
          return;
        }
        globalSettings[key] = value;
        input.value = value;
      } else if (input.dataset.type === 'host' && value === '') {
        delete globalSettings[key];
      } else if (input.dataset.type === 'host') {
        if (hostProblem(value) !== null) {
          showHostProblem();
          return;
        }
        globalSettings[key] = value;
        input.value = value;
      } else if (input.dataset.type === 'bool') {
        globalSettings[key] = value === 'true';
      } else {
        globalSettings[key] = value;
      }
      saveGlobalSettings();
      updateGlobalVisibility();
      showHostProblem();
    });
  }

  const show = document.getElementById('global-passphrase-show');
  const passphrase = document.getElementById('global-passphrase');
  if (show && passphrase) {
    show.addEventListener('change', () => {
      passphrase.type = show.checked ? 'text' : 'password';
    });
  }

  const reset = document.getElementById('global-profiles-reset');
  if (reset) {
    reset.addEventListener('click', () => {
      if (globalSettings === null) {
        return;
      }
      const defaults = JSON.parse(JSON.stringify(AUTO_SWITCH_DEFAULTS));
      if (gameIsRemote) {
        // Its box is disabled and shown unticked, so the change would not be seen.
        delete defaults.profile_on_launch;
      }
      Object.assign(globalSettings, defaults);
      // A key the panel no longer writes; Reset removes it.
      delete globalSettings.profile_flight_when;
      saveGlobalSettings();
      applyGlobalSettings();
    });
  }

  const resetTerrain = document.getElementById('global-terrain-reset');
  if (resetTerrain) {
    resetTerrain.addEventListener('click', () => {
      if (globalSettings === null) {
        return;
      }
      Object.assign(globalSettings, TERRAIN_DEFAULTS);
      saveGlobalSettings();
      applyGlobalSettings();
    });
  }

  const resetTheme = document.getElementById('global-theme-reset');
  if (resetTheme) {
    resetTheme.addEventListener('click', () => {
      if (globalSettings === null) {
        return;
      }
      Object.assign(globalSettings, THEME_DEFAULTS);
      saveGlobalSettings();
      applyGlobalSettings();
    });
  }

  const install = document.getElementById('install-profiles');
  if (install) {
    install.addEventListener('click', () => {
      send({
        event: 'sendToPlugin',
        action: actionUuid,
        context: piUuid,
        payload: { install_profiles: true },
      });
    });
  }
  renderDecks();
}

function saveGlobalSettings() {
  send({ event: 'setGlobalSettings', context: piUuid, payload: globalSettings });
  renderAddedPages();
  renderColourControls();
}

// -------------------------------------------------------------------------------------------
// Colour controls
// -------------------------------------------------------------------------------------------

const COLOUR_ROLES = [
  ['accent', 'Accent'], ['mode', 'Mode'], ['danger', 'Danger'], ['caution', 'Caution'],
  ['active', 'Active'], ['ready', 'Ready'], ['charge', 'Charge'], ['label', 'Label'],
  ['value', 'Value'], ['track', 'Track'], ['face', 'Face'], ['absent', 'Absent'],
];

const HEX_COLOUR = /^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i;

function expandHex(hex) {
  return hex.length === 4 ? '#' + hex[1] + hex[1] + hex[2] + hex[2] + hex[3] + hex[3] : hex;
}

function currentTheme() {
  const theme = Object.assign({}, THEME_DEFAULTS);
  for (const key of Object.keys(THEME_DEFAULTS)) {
    const held = globalSettings && globalSettings[key];
    if (typeof held === 'string' && HEX_COLOUR.test(held)) {
      theme[key] = expandHex(held);
    }
  }
  return theme;
}

function resolveShade(value, theme) {
  if (typeof value === 'string' && value.startsWith('role:')) {
    return theme['theme_' + value.slice(5)] || null;
  }
  return typeof value === 'string' && HEX_COLOUR.test(value) ? expandHex(value) : null;
}

function roleName(role) {
  const found = COLOUR_ROLES.find((entry) => entry[0] === role);
  return found ? found[1] : null;
}

function colourKey(control) {
  return control.dataset.setting !== undefined ? control.dataset.setting : control.dataset.global;
}

function colourStore(control) {
  return control.dataset.setting !== undefined ? settings : globalSettings;
}

function buildColourControls(root) {
  for (const control of root.querySelectorAll('[data-colour]')) {
    if (control.colourParts) {
      continue;
    }
    const swatch = document.createElement('span');
    swatch.dataset.swatch = '';
    const select = document.createElement('select');
    // A <label for> cannot name a <span>, so the select takes its row's label as its name.
    const rowLabel = control.closest('.row') && control.closest('.row').querySelector('label');
    if (rowLabel && rowLabel.textContent) {
      select.setAttribute('aria-label', rowLabel.textContent);
    }
    select.appendChild(option('', 'Default'));
    for (const [role, name] of COLOUR_ROLES) {
      select.appendChild(option('role:' + role, name));
    }
    select.appendChild(option('custom', 'Custom…'));
    const picker = document.createElement('input');
    picker.type = 'color';
    picker.hidden = true;
    control.colourParts = { swatch, select, picker };
    control.appendChild(swatch);
    control.appendChild(select);
    control.appendChild(picker);

    select.addEventListener('change', () => chooseColour(control, select.value));
    picker.addEventListener('change', () => storeColour(control, picker.value));
  }
}

function chooseColour(control, choice) {
  if (choice === '') {
    storeColour(control, null);
  } else if (choice === 'custom') {
    // Starts from the colour the key shows now, so opening the picker changes nothing.
    storeColour(control, HEX_COLOUR.test(control.shownColour) ? control.shownColour : currentTheme().theme_accent);
  } else {
    storeColour(control, choice);
  }
}

function storeColour(control, value) {
  const store = colourStore(control);
  if (!store) {
    return;
  }
  if (value === null) {
    delete store[colourKey(control)];
  } else {
    store[colourKey(control)] = value;
  }
  if (control.dataset.setting !== undefined) {
    saveSettings();
  } else {
    saveGlobalSettings();
  }
  renderColourControls();
}

function renderColourControls() {
  const theme = currentTheme();
  for (const control of document.querySelectorAll('[data-colour]')) {
    const store = colourStore(control);
    const pageRole = control.dataset.roleSetting && settings ? settings[control.dataset.roleSetting] : undefined;
    const { select, picker } = control.colourParts;
    select.disabled = !store;
    picker.disabled = !store;
    renderColour(control, store ? store[colourKey(control)] : undefined, theme, pageRole);
  }
}

function renderColour(control, value, theme, pageRole) {
  const { swatch, select, picker } = control.colourParts;
  // A switch toggle's On colour starts as Ready, not Accent.
  const dataDefault =
    control.dataset.defaultSwitch !== undefined && settings && settings.toggle_style === 'switch'
      ? control.dataset.defaultSwitch
      : control.dataset.default || '';
  const defaultRole = pageRole && roleName(pageRole)
    ? pageRole
    : dataDefault.startsWith('role:') ? dataDefault.slice(5) : null;
  const named = defaultRole && roleName(defaultRole);
  select.options[0].textContent = named ? 'Default (' + named + ')' : 'Default';
  const custom = select.options[select.options.length - 1];

  custom.textContent = 'Custom…';
  let shown;
  if (typeof value === 'string' && value.startsWith('role:') && roleName(value.slice(5))) {
    select.value = value;
    picker.hidden = true;
    shown = resolveShade(value, theme);
  } else if (typeof value === 'string' && HEX_COLOUR.test(value)) {
    custom.textContent = 'Custom';
    select.value = 'custom';
    shown = expandHex(value);
    picker.value = shown;
    picker.hidden = false;
  } else {
    select.value = '';
    picker.hidden = true;
    shown = defaultRole ? resolveShade('role:' + defaultRole, theme) : resolveShade(dataDefault, theme);
  }
  control.shownColour = shown;
  swatch.style.background = shown || 'transparent';
}

// Clears every colour setting in the button's group. A page role is not a colour setting here.
function resetColours(button) {
  const group = button.closest('details') || document;
  let local = false;
  let global = false;
  for (const control of group.querySelectorAll('[data-colour]')) {
    const store = colourStore(control);
    if (!store) {
      continue;
    }
    delete store[colourKey(control)];
    if (control.dataset.setting !== undefined) {
      local = true;
    } else {
      global = true;
    }
  }
  if (local) {
    saveSettings();
  }
  if (global) {
    saveGlobalSettings();
  }
  renderColourControls();
}

// -------------------------------------------------------------------------------------------
// Icon pickers
// -------------------------------------------------------------------------------------------

// `<div data-icon-picker data-setting="…">` saves '' (removed: the default), a built-in name,
// `none`, `sc:<id>` from icons.js or `file:<path>`. It saves itself; the generic loops skip it.
const BUILTIN_ICONS = [
  { value: '', name: 'Visor trefoil', id: '11-hazard/radiation__Radiation' },
  { value: 'common', name: 'Common trefoil', id: '11-hazard/radiation__icon_common_radiation' },
  { value: 'ringed', name: 'Ringed trefoil', id: '11-hazard/radiation__icon_common_bio_hazard' },
  { value: 'damage', name: 'Radiation damage', id: '11-hazard/radiation__icon_common_status_widget_radiation_damage' },
  { value: 'suit', name: 'Suited figure', id: '11-hazard/radiation__RadiationMan' },
  { value: 'skull', name: 'Skull', id: '11-hazard/radiation__icon_common_misc_hazard' },
];

function iconPreview(id) {
  return '../imgs/icons/' + id + '.svg';
}

function shippedIcons() {
  return Array.isArray(window.SC_ICONS) ? window.SC_ICONS : [];
}

function buildIconPickers(root) {
  for (const picker of root.querySelectorAll('[data-icon-picker]')) {
    if (picker.iconParts) {
      continue;
    }
    const current = document.createElement('button');
    current.type = 'button';
    current.dataset.iconCurrent = '';
    const currentImage = document.createElement('img');
    currentImage.alt = '';
    const currentName = document.createElement('span');
    current.appendChild(currentImage);
    current.appendChild(currentName);

    const browse = document.createElement('div');
    browse.dataset.iconBrowse = '';
    browse.hidden = true;
    const search = document.createElement('input');
    search.type = 'text';
    search.placeholder = 'Search icons';
    search.dataset.iconSearch = '';
    const grid = document.createElement('div');
    grid.dataset.iconGrid = '';
    const groups = [{ name: 'Hazard (classic)', icons: BUILTIN_ICONS }];
    for (const icon of shippedIcons()) {
      let group = groups.find((entry) => entry.name === icon.group);
      if (!group) {
        group = { name: icon.group, icons: [] };
        groups.push(group);
      }
      group.icons.push({ value: 'sc:' + icon.id, name: icon.name, id: icon.id });
    }
    const buttons = [];
    for (const group of groups) {
      const block = document.createElement('div');
      block.dataset.iconGroup = group.name;
      const heading = document.createElement('div');
      heading.dataset.iconHeading = '';
      heading.textContent = group.name;
      block.appendChild(heading);
      for (const icon of group.icons) {
        const button = document.createElement('button');
        button.type = 'button';
        button.dataset.iconValue = icon.value;
        button.title = icon.name;
        button.setAttribute('aria-label', icon.name);
        button.searchText = [icon.name, group.name, icon.id].join(' ').toLowerCase();
        const image = document.createElement('img');
        image.alt = '';
        image.src = iconPreview(icon.id);
        button.appendChild(image);
        button.addEventListener('click', () => storeIcon(picker, icon.value));
        block.appendChild(button);
        buttons.push(button);
      }
      grid.appendChild(block);
    }

    const actions = document.createElement('span');
    actions.setAttribute('class', 'pair');
    const custom = document.createElement('button');
    custom.type = 'button';
    custom.dataset.iconCustom = '';
    custom.textContent = 'Custom file…';
    const none = document.createElement('button');
    none.type = 'button';
    none.dataset.iconValue = 'none';
    none.textContent = 'None';
    const file = document.createElement('input');
    file.type = 'file';
    file.accept = '.svg,.png,image/svg+xml,image/png';
    file.hidden = true;
    actions.appendChild(custom);
    actions.appendChild(none);
    actions.appendChild(file);

    browse.appendChild(search);
    browse.appendChild(grid);
    browse.appendChild(actions);
    picker.appendChild(current);
    picker.appendChild(browse);
    picker.iconParts = { current, currentImage, currentName, browse, search, grid, buttons, none, file };

    current.addEventListener('click', () => {
      browse.hidden = !browse.hidden;
    });
    search.addEventListener('input', () => filterIcons(picker, search.value));
    none.addEventListener('click', () => storeIcon(picker, 'none'));
    custom.addEventListener('click', () => {
      if (file.click) {
        file.click();
      }
    });
    file.addEventListener('change', () => {
      const path = pickedPath(file);
      if (path) {
        storeIcon(picker, 'file:' + path);
      }
    });
  }
}

// Every word must appear in the icon's name, group or id. A group with no match hides.
function filterIcons(picker, text) {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const { grid, buttons } = picker.iconParts;
  for (const button of buttons) {
    button.hidden = !words.every((word) => button.searchText.includes(word));
  }
  for (const block of grid.querySelectorAll('[data-icon-group]')) {
    block.hidden = ![...block.querySelectorAll('[data-icon-value]')].some((button) => !button.hidden);
  }
}

function storeIcon(picker, value) {
  if (value === '') {
    delete settings[picker.dataset.setting];
  } else {
    settings[picker.dataset.setting] = value;
  }
  saveSettings();
  renderIconPickers();
}

// What a saved value shows as: its name and, for a built-in or shipped icon, its preview.
function describeIcon(value) {
  const builtin = BUILTIN_ICONS.find((icon) => icon.value === (value || ''));
  if (builtin) {
    return { name: builtin.name, id: builtin.id };
  }
  if (value === 'none') {
    return { name: 'None', id: null };
  }
  if (value.startsWith('sc:')) {
    const id = value.slice(3);
    const shipped = shippedIcons().find((icon) => icon.id === id);
    return { name: shipped ? shipped.name : id, id };
  }
  if (value.startsWith('file:')) {
    const name = value.slice(5).split(/[\\/]/).pop();
    return { name: 'Custom: ' + name, id: null };
  }
  return { name: value + ' (unknown: the default is drawn)', id: null };
}

function renderIconPickers() {
  for (const picker of document.querySelectorAll('[data-icon-picker]')) {
    if (!picker.iconParts) {
      continue;
    }
    const value = settings[picker.dataset.setting];
    const shown = typeof value === 'string' ? value : '';
    const { current, currentImage, currentName, buttons, none } = picker.iconParts;
    const described = describeIcon(shown);
    currentName.textContent = described.name;
    current.title = described.name;
    currentImage.hidden = !described.id;
    currentImage.src = described.id ? iconPreview(described.id) : '';
    for (const button of [...buttons, none]) {
      button.setAttribute('aria-pressed', String(button.dataset.iconValue === shown));
    }
  }
}

// A page row offers the shipped and added pages, its fallback if it has one, and Don't switch. A
// stored name of the player's own is added as "(custom)", so a <select> cannot silently blank it.
function fillPageSelect(select, value) {
  select.textContent = '';
  for (const name of PAGE_NAMES) {
    select.appendChild(option(name, name));
  }
  for (const page of ADDED_PAGES) {
    select.appendChild(option(page.value, page.label));
  }
  if (select.dataset.pages) {
    select.appendChild(option('same', select.dataset.pages));
  }
  select.appendChild(option('none', "Don't switch"));
  const offered = [...select.options].some((item) => item.value === value) || (value && shippedPage(value));
  if (value && !offered) {
    select.appendChild(option(value, value + ' (custom)'));
  }
}

function renderAddedPages() {
  for (const select of document.querySelectorAll('select[data-pages]')) {
    const line = document.getElementById(select.id + '-added');
    if (line) {
      line.textContent = addedPageLine(select);
      line.hidden = line.textContent === '';
    }
  }

  const hint = document.getElementById('nav-page-hint');
  if (hint) {
    const official = officialPages(keyDevice);
    const known = official !== null && official < MAX_PAGES;
    hint.textContent = known ? 'Pages you add start at ' + (official + 1) + ' on this deck.' : '';
    hint.hidden = !known;
  }
}

function officialPages(device) {
  const deck = deckPages.find((entry) => entry && entry.device === device);
  return deck && Number.isInteger(deck.pages) ? deck.pages : null;
}

// The registration info names only the decks that were connected when the inspector opened.
function attachedDecks() {
  const known = connectedDecks();
  const late = deckPages
    .filter((entry) => entry && !known.some((device) => device.id === entry.device))
    .map((entry) => ({ id: entry.device, name: entry.name }));
  return [...known, ...late];
}

function addedPageLine(select) {
  const added = globalSettings === null
    ? -1
    : ADDED_PAGES.findIndex((page) => page.value === pageValue(select));
  if (added === -1) {
    return '';
  }
  const off = new Set(decksOff());
  const opens = [];
  const full = [];
  const fallbacks = new Map();
  for (const device of attachedDecks()) {
    const official = officialPages(device.id);
    if (official === null || off.has(device.id)) {
      continue;
    }
    const page = official + added + 1;
    const name = device.name || device.id;
    const fallback = addedFallback(select.dataset.global, added + 1, device.id);
    fallbacks.set(fallback, [...(fallbacks.get(fallback) || []), name]);
    if (page > MAX_PAGES) {
      full.push(name);
    } else {
      opens.push('page ' + page + ' on ' + name);
    }
  }
  if (opens.length === 0 && full.length === 0) {
    return '';
  }
  const sentences = [];
  if (opens.length > 0) {
    sentences.push('Opens ' + inWords(opens) + '.');
  }
  if (full.length > 0) {
    sentences.push('There is no room for it on ' + inWords(full) + '.');
  }
  for (const [page, names] of fallbacks) {
    const decks = fallbacks.size === 1 ? 'A deck without that page' : 'Without that page, ' + inWords(names);
    const many = fallbacks.size > 1 && names.length > 1;
    const stays = many ? ' stay on their current pages' : ' stays on its current page';
    sentences.push(decks + (page === null ? stays : (many ? ' open ' : ' opens ') + page) + '.');
  }
  return sentences.join(' ');
}

const FOLLOWED_ROWS = {
  profile_space_page: 'profile_flight_page',
  profile_crew_page: 'profile_flight_page',
  profile_gunner_page: 'profile_crew_page',
  profile_eva_page: 'profile_on_foot_page',
};

// What a row asks for, with "Same as" followed: an added page's number or 0, and an official page or null.
function pageRow(key) {
  const value = pageValue(document.querySelector('select[data-global="' + key + '"]'));
  if (value === 'same') {
    return pageRow(FOLLOWED_ROWS[key]);
  }
  const added = ADDED_PAGES.findIndex((page) => page.value === value) + 1;
  if (added === 0) {
    return { added, page: value === 'none' ? null : value };
  }
  const page = AUTO_SWITCH_DEFAULTS[key];
  return { added, page: page === 'same' ? AUTO_SWITCH_DEFAULTS[FOLLOWED_ROWS[key]] : page };
}

// The page `device` opens when it lacks added page `added`, or null when it stays where it is.
function addedFallback(key, added, device) {
  const deck = deckPages.find((entry) => entry && entry.device === device);
  const shipped = (page) => (page === null ? null : findPage(deck.names || [], page));
  const own = shipped(pageRow(key).page);
  if (own !== null || key !== 'profile_gunner_page') {
    return own;
  }
  const crew = pageRow('profile_crew_page');
  if (crew.added > 0 && crew.added !== added && deck.pages + crew.added <= MAX_PAGES) {
    return "the crew seat's page";
  }
  return shipped(crew.page);
}

function inWords(items) {
  return items.length < 2 ? items.join('') : items.slice(0, -1).join(', ') + ' and ' + items[items.length - 1];
}

function connectedDecks() {
  return (
    registrationInfo && Array.isArray(registrationInfo.devices) ? registrationInfo.devices : []
  ).filter((device) => device && typeof device.id === 'string' && device.id !== '');
}

// One tick per deck the app reports, ticked unless its id is in profile_decks_off.
function renderDecks() {
  const box = document.getElementById('global-decks');
  if (!box) {
    return;
  }
  box.textContent = '';
  const devices = connectedDecks();
  if (devices.length === 0) {
    const none = document.createElement('span');
    none.textContent = 'No deck connected';
    box.appendChild(none);
    return;
  }
  const off = new Set(decksOff());
  for (const device of devices) {
    const row = document.createElement('div');
    row.className = 'checkbox';
    const tick = document.createElement('input');
    tick.type = 'checkbox';
    tick.dataset.device = device.id;
    tick.checked = !off.has(device.id);
    tick.disabled = globalSettings === null;
    tick.addEventListener('change', () => saveDeck(tick));
    const label = document.createElement('span');
    const name = device.name || device.id;
    label.textContent =
      device.type === undefined || device.type === null ? name : name + ' (' + deckKind(device.type) + ')';
    row.appendChild(tick);
    row.appendChild(label);
    box.appendChild(row);
  }
}

function decksOff() {
  const off = globalSettings && globalSettings.profile_decks_off;
  return Array.isArray(off) ? off : [];
}

// Ids of decks that are not connected stay in the list, so an unplugged deck keeps its setting.
function saveDeck(tick) {
  if (globalSettings === null) {
    return;
  }
  const off = new Set(decksOff());
  if (tick.checked) {
    off.delete(tick.dataset.device);
  } else {
    off.add(tick.dataset.device);
  }
  globalSettings.profile_decks_off = [...off];
  saveGlobalSettings();
}

function deckKind(type) {
  return DECK_KINDS[String(type)] || 'device type ' + type;
}

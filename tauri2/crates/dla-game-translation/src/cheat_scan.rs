//! What a game's data says about the numbers a cheat could change, for
//! whoever writes the work's cheat sheet: the party, the maps with random
//! battles, and how the game's events, scripts and plugins use each
//! variable and switch. RPG Maker MV and MZ.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
};

use dla_application::game_translation::GameFolder;
use dla_domain::{
    cheat::{CHEAT_SHEET_FORMAT, Cheat, CheatEffect, CheatSheet},
    game_engine::GameEngine,
    package::GameVersion,
};
use serde_json::Value;

use crate::{
    DATA_FOLDER_OF_GAME, DesktopGameFolder, GameFiles, PLUGIN_FOLDER, PLUGIN_LIST, rpg_maker,
};

const SET: [&str; 6] = ["=", "+=", "-=", "*=", "/=", "%="];
const COMPARE: [&str; 6] = ["=", ">=", "<=", ">", "<", "!="];

// Names in a row that start alike are one group when this many do.
const GROUP: usize = 4;
const MARKS: [char; 12] = ['●', '▼', '★', '◆', '■', '□', '◇', '○', '▲', '☆', '※', ' '];

/// What a name suggests the number is for.
const HINTS: [(&str, &[&str]); 5] = [
    (
        "scenes",
        &[
            "シーン",
            "回想",
            "ギャラリー",
            "ＣＧ",
            "CG",
            "思い出",
            "閲覧",
            "scene",
            "gallery",
            "recollection",
        ],
    ),
    (
        "stat",
        &[
            "ＨＰ",
            "ＭＰ",
            "HP",
            "MP",
            "SAN",
            "正気",
            "理性",
            "好感",
            "親密",
            "信頼",
            "友好",
            "淫",
            "欲",
            "経験",
            "レベル",
            "ランク",
            "ポイント",
            "level",
            "rank",
            "point",
            "affection",
        ],
    ),
    ("money", &["金", "ゴールド", "gold", "money"]),
    ("difficulty", &["難易度", "difficulty"]),
    ("ending", &["周回", "クリア", "エンディング", "ending"]),
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GameScan {
    pub engine: Option<GameEngine>,
    pub title: String,
    pub currency: String,
    pub actors: Vec<ActorScan>,
    pub maps: usize,
    pub maps_with_encounters: usize,
    /// The plugins that are on, in the order the game loads them.
    pub plugins: Vec<String>,
    /// By id; the first is the unused id 0.
    pub variables: Vec<Number>,
    pub switches: Vec<Number>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActorScan {
    pub id: u32,
    pub name: String,
    pub initial_level: u32,
    pub max_level: u32,
    pub starts_in_party: bool,
}

/// One variable or switch and its uses, each counted.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Number {
    pub id: u32,
    pub name: String,
    /// What events write: `= 1`, `+= 1`, `= a variable`; `on`, `off`.
    pub writes: BTreeMap<String, usize>,
    /// What events and their pages ask: `>= 1`, `= 10`; `on`, `off`.
    pub asks: BTreeMap<String, usize>,
    /// The scripts and plugin settings that name it.
    pub named_by: BTreeMap<String, usize>,
    /// The messages that show its value.
    pub shown: usize,
}

impl Number {
    fn used(&self) -> bool {
        !self.writes.is_empty()
            || !self.asks.is_empty()
            || !self.named_by.is_empty()
            || self.shown > 0
    }
}

pub fn scan(root: &str) -> Result<GameScan, String> {
    let detection = DesktopGameFolder::new()
        .detect_engine(root)
        .map_err(|error| error.to_string())?
        .filter(|detection| {
            matches!(
                detection.engine,
                GameEngine::RpgMakerMz | GameEngine::RpgMakerMv
            )
        })
        .ok_or("no RPG Maker MV or MZ game was found in the folder")?;
    let files = GameFiles::new(root, detection.root.as_ref());
    let data = files.absolute(DATA_FOLDER_OF_GAME);
    let system = read_json(&data.join("System.json"))?
        .ok_or("the game has no data/System.json the tool can read")?;

    let mut scan = GameScan {
        engine: Some(detection.engine),
        title: text(&system["gameTitle"]),
        currency: text(&system["currencyUnit"]),
        variables: numbers(&system["variables"]),
        switches: numbers(&system["switches"]),
        ..GameScan::default()
    };
    let party = ids(&system["partyMembers"]);
    for actor in list(&read_json(&data.join("Actors.json"))?.unwrap_or_default()) {
        let id = number(&actor["id"]);
        scan.actors.push(ActorScan {
            id,
            name: text(&actor["name"]),
            initial_level: number(&actor["initialLevel"]),
            max_level: number(&actor["maxLevel"]),
            starts_in_party: party.contains(&id),
        });
    }

    let mut maps = fs::read_dir(&data)
        .map_err(|error| format!("{}: {error}", data.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_map(path))
        .collect::<Vec<PathBuf>>();
    maps.sort();
    for path in maps {
        let Some(map) = read_json(&path)? else {
            continue;
        };
        scan.maps += 1;
        if !list(&map["encounterList"]).is_empty() {
            scan.maps_with_encounters += 1;
        }
        for event in list(&map["events"]) {
            for page in list(&event["pages"]) {
                scan.page(&page["conditions"]);
                scan.commands(&page["list"]);
            }
        }
    }
    for event in list(&read_json(&data.join("CommonEvents.json"))?.unwrap_or_default()) {
        scan.commands(&event["list"]);
    }
    for troop in list(&read_json(&data.join("Troops.json"))?.unwrap_or_default()) {
        for page in list(&troop["pages"]) {
            if page["conditions"]["switchValid"] == true {
                scan.switch(
                    &page["conditions"]["switchId"],
                    Use::Ask,
                    "on (battle page)",
                );
            }
            scan.commands(&page["list"]);
        }
    }

    if let Ok(plugin_list) = fs::read_to_string(files.absolute(PLUGIN_LIST)) {
        for plugin in rpg_maker::entries(&plugin_list).unwrap_or_default() {
            let name = text(&plugin["name"]);
            if plugin["status"] != true || rpg_maker::is_launcher_plugin(&plugin) {
                continue;
            }
            scan.settings(&name, "", &plugin["parameters"]);
            let script = files.absolute(&format!("{PLUGIN_FOLDER}/{name}.js"));
            if let Ok(script) = fs::read_to_string(script) {
                scan.script(&script, &format!("plugin {name}"));
            }
            scan.plugins.push(name);
        }
    }
    Ok(scan)
}

#[derive(Clone, Copy)]
enum Use {
    Write,
    Ask,
    NamedBy,
}

impl GameScan {
    fn note(numbers: &mut [Number], id: &Value, kind: Use, what: &str) {
        let Some(number) = id
            .as_u64()
            .filter(|id| *id > 0)
            .and_then(|id| numbers.get_mut(id as usize))
        else {
            return;
        };
        let uses = match kind {
            Use::Write => &mut number.writes,
            Use::Ask => &mut number.asks,
            Use::NamedBy => &mut number.named_by,
        };
        *uses.entry(what.to_owned()).or_default() += 1;
    }

    fn variable(&mut self, id: &Value, kind: Use, what: &str) {
        Self::note(&mut self.variables, id, kind, what);
    }

    fn switch(&mut self, id: &Value, kind: Use, what: &str) {
        Self::note(&mut self.switches, id, kind, what);
    }

    fn page(&mut self, conditions: &Value) {
        if conditions["variableValid"] == true {
            let ask = format!(">= {} (page)", conditions["variableValue"]);
            self.variable(&conditions["variableId"], Use::Ask, &ask);
        }
        for switch in ["switch1", "switch2"] {
            if conditions[format!("{switch}Valid")] == true {
                self.switch(&conditions[format!("{switch}Id")], Use::Ask, "on (page)");
            }
        }
    }

    fn commands(&mut self, commands: &Value) {
        for command in list(commands) {
            let parameters = &command["parameters"];
            match command["code"].as_u64().unwrap_or_default() {
                // Control Switches: first, last, 0 for on.
                121 => {
                    let what = if parameters[2] == 0 { "on" } else { "off" };
                    for id in span(&parameters[0], &parameters[1]) {
                        self.switch(&Value::from(id), Use::Write, what);
                    }
                }
                // Control Variables: first, last, operation, kind of operand.
                122 => {
                    let operation = SET
                        .get(parameters[2].as_u64().unwrap_or_default() as usize)
                        .copied()
                        .unwrap_or("=");
                    let operand = match parameters[3].as_u64().unwrap_or_default() {
                        0 => parameters[4].to_string(),
                        1 => "a variable".to_owned(),
                        2 => format!("random {}..{}", parameters[4], parameters[5]),
                        3 => "game data".to_owned(),
                        _ => "a script".to_owned(),
                    };
                    for id in span(&parameters[0], &parameters[1]) {
                        self.variable(
                            &Value::from(id),
                            Use::Write,
                            &format!("{operation} {operand}"),
                        );
                    }
                }
                // Conditional Branch on a switch (0) or a variable (1).
                111 if parameters[0] == 0 => {
                    let what = if parameters[2] == 0 { "on" } else { "off" };
                    self.switch(&parameters[1], Use::Ask, what);
                }
                111 if parameters[0] == 1 => {
                    let compare = COMPARE
                        .get(parameters[4].as_u64().unwrap_or_default() as usize)
                        .copied()
                        .unwrap_or("=");
                    let with = match parameters[2] == 0 {
                        true => parameters[3].to_string(),
                        false => "a variable".to_owned(),
                    };
                    self.variable(&parameters[1], Use::Ask, &format!("{compare} {with}"));
                }
                // Input Number.
                103 => self.variable(&parameters[0], Use::Write, "= what the player types"),
                _ => {}
            }
            strings(parameters, &mut |text| {
                self.script(text, "script in an event");
                for id in ids_after(text, "\\V[").chain(ids_after(text, "\\v[")) {
                    if let Some(variable) = self.variables.get_mut(id as usize) {
                        variable.shown += 1;
                    }
                }
            });
        }
    }

    fn script(&mut self, script: &str, by: &str) {
        for needle in ["$gameVariables.value(", "$gameVariables.setValue("] {
            for id in ids_after(script, needle) {
                self.variable(&Value::from(id), Use::NamedBy, by);
            }
        }
        for needle in ["$gameSwitches.value(", "$gameSwitches.setValue("] {
            for id in ids_after(script, needle) {
                self.switch(&Value::from(id), Use::NamedBy, by);
            }
        }
    }

    /// A plugin's settings: one whose name says variable or switch and
    /// whose value is a number names that one. A setting may hold more
    /// settings as JSON text.
    fn settings(&mut self, plugin: &str, name: &str, value: &Value) {
        match value {
            Value::Object(settings) => {
                for (name, value) in settings {
                    self.settings(plugin, name, value);
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.settings(plugin, name, item);
                }
            }
            Value::String(text) if text.starts_with(['{', '[']) => {
                if let Ok(inner) = serde_json::from_str::<Value>(text) {
                    self.settings(plugin, name, &inner);
                }
            }
            Value::String(text) => {
                let Ok(id) = text.trim().parse::<u32>() else {
                    return;
                };
                let lower = name.to_lowercase();
                let by = format!("setting {name} of {plugin}");
                if lower.contains("variable") || lower.contains("変数") {
                    self.variable(&Value::from(id), Use::NamedBy, &by);
                } else if lower.contains("switch") || lower.contains("スイッチ") {
                    self.switch(&Value::from(id), Use::NamedBy, &by);
                }
            }
            _ => {}
        }
    }
}

fn is_map(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("Map"))
        .and_then(|name| name.strip_suffix(".json"))
        .is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// `None` for a file the game does not have. A file that is not JSON (some
/// games encrypt theirs) is an error: the scan would be of nothing.
fn read_json(path: &Path) -> Result<Option<Value>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    serde_json::from_slice(json)
        .map(Some)
        .map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

/// The rows of a data table or list; the editor leaves `null` at 0 and
/// where a row was deleted.
fn list(value: &Value) -> Vec<&Value> {
    value
        .as_array()
        .map(|rows| rows.iter().filter(|row| !row.is_null()).collect())
        .unwrap_or_default()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn number(value: &Value) -> u32 {
    value.as_u64().unwrap_or_default() as u32
}

fn ids(value: &Value) -> Vec<u32> {
    list(value).into_iter().map(number).collect()
}

fn numbers(names: &Value) -> Vec<Number> {
    names
        .as_array()
        .map(|names| {
            names
                .iter()
                .enumerate()
                .map(|(id, name)| Number {
                    id: id as u32,
                    name: text(name),
                    ..Number::default()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn span(first: &Value, last: &Value) -> std::ops::RangeInclusive<u64> {
    let first = first.as_u64().unwrap_or_default();
    // A range no game has would only be a damaged file.
    first..=last.as_u64().unwrap_or(first).min(first + 10_000)
}

fn strings(value: &Value, each: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) => each(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, each)),
        Value::Object(fields) => fields.values().for_each(|field| strings(field, each)),
        _ => {}
    }
}

/// The numbers written right after `needle`: 12 in `$gameVariables.value(12)`.
fn ids_after<'a>(text: &'a str, needle: &'a str) -> impl Iterator<Item = u32> + 'a {
    text.match_indices(needle).filter_map(move |(at, _)| {
        text[at + needle.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .ok()
    })
}

fn hints(name: &str) -> Vec<&'static str> {
    let lower = name.to_lowercase();
    HINTS
        .iter()
        .filter(|(_, words)| {
            words
                .iter()
                .any(|word| lower.contains(&word.to_lowercase()))
        })
        .map(|(hint, _)| *hint)
        .collect()
}

// The uses listed for one number or group; the rest are counted.
const LISTED: usize = 8;

/// The most frequent uses first.
fn counted(uses: &BTreeMap<String, usize>) -> String {
    let mut by_times = uses.iter().collect::<Vec<_>>();
    by_times.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let mut listed = by_times
        .iter()
        .take(LISTED)
        .map(|(what, times)| match times {
            1 => (*what).clone(),
            times => format!("{what} ×{times}"),
        })
        .collect::<Vec<_>>();
    if by_times.len() > LISTED {
        listed.push(format!("and {} more", by_times.len() - LISTED));
    }
    listed.join(", ")
}

fn uses(number: &Number) -> String {
    let mut parts = Vec::new();
    if !number.writes.is_empty() {
        parts.push(format!("writes: {}", counted(&number.writes)));
    }
    if !number.asks.is_empty() {
        parts.push(format!("asks: {}", counted(&number.asks)));
    }
    if number.shown > 0 {
        parts.push(format!("shown in text ×{}", number.shown));
    }
    if !number.named_by.is_empty() {
        parts.push(format!("named by: {}", counted(&number.named_by)));
    }
    match parts.is_empty() {
        true => "not used by events".to_owned(),
        false => parts.join(" | "),
    }
}

fn bare(name: &str) -> &str {
    name.trim_start_matches(MARKS)
}

fn shared(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count()
}

/// The runs of ids whose names start alike, as `(first, last)` places in
/// `numbers`.
fn groups(numbers: &[Number]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut first = 1;
    while first < numbers.len() {
        let name = bare(&numbers[first].name);
        let mut start = name.chars().count();
        let mut last = first;
        while start >= 2 && last + 1 < numbers.len() {
            let alike = shared(name, bare(&numbers[last + 1].name));
            if alike < 2 {
                break;
            }
            start = start.min(alike);
            last += 1;
        }
        if last + 1 - first >= GROUP {
            found.push((first, last));
        }
        first = last + 1;
    }
    found
}

fn describe(out: &mut String, kind: &str, numbers: &[Number], all: bool) {
    let groups = groups(numbers);
    let named = numbers
        .iter()
        .filter(|number| !number.name.is_empty())
        .count();
    let _ = writeln!(
        out,
        "\n{kind}: {} ids, {named} named",
        numbers.len().saturating_sub(1)
    );
    if !groups.is_empty() {
        let _ = writeln!(out, "  Named alike, in a row:");
    }
    for (first, last) in &groups {
        let members = &numbers[*first..=*last];
        let mut total = Number::default();
        for member in members {
            for (uses, of) in [
                (&mut total.writes, &member.writes),
                (&mut total.asks, &member.asks),
                (&mut total.named_by, &member.named_by),
            ] {
                for (what, times) in of {
                    *uses.entry(what.clone()).or_default() += times;
                }
            }
            total.shown += member.shown;
        }
        let unused = members.iter().filter(|member| !member.used()).count();
        let hint = hints(&members[0].name);
        let _ = writeln!(
            out,
            "  {}-{} ({}){}  {} … {}",
            members[0].id,
            members[members.len() - 1].id,
            members.len(),
            match hint.is_empty() {
                true => String::new(),
                false => format!(" [{}]", hint.join(", ")),
            },
            members[0].name,
            members[members.len() - 1].name,
        );
        let _ = writeln!(out, "      {}", uses(&total));
        if unused > 0 {
            let ids = members
                .iter()
                .filter(|member| !member.used())
                .map(|member| member.id.to_string())
                .collect::<Vec<_>>();
            let _ = writeln!(out, "      not used by events: {}", ids.join(" "));
        }
    }
    let grouped = |at: usize| {
        groups
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&at))
    };
    let mut left_out = 0;
    let mut heading = false;
    for (at, number) in numbers.iter().enumerate().skip(1) {
        if grouped(at) && !all {
            continue;
        }
        let hint = hints(&number.name);
        let asked = number.asks.values().sum::<usize>();
        let worth =
            !hint.is_empty() || asked >= 3 || !number.named_by.is_empty() || number.shown > 0;
        if !(all || worth && (number.used() || !number.name.is_empty())) {
            left_out += usize::from(number.used() || !number.name.is_empty());
            continue;
        }
        if !heading {
            let _ = writeln!(out, "  One by one:");
            heading = true;
        }
        let _ = writeln!(
            out,
            "  {:>5} {}{}  {}",
            number.id,
            number.name,
            match hint.is_empty() {
                true => String::new(),
                false => format!(" [{}]", hint.join(", ")),
            },
            uses(number)
        );
    }
    if left_out > 0 {
        let _ = writeln!(
            out,
            "  … and {left_out} more with a name or a use (--all lists them)"
        );
    }
}

/// The scan as text. Without `all`, only the variables and switches a
/// cheat is likely about are listed one by one.
pub fn report(scan: &GameScan, all: bool) -> String {
    let mut out = String::new();
    let engine = scan.engine.map(GameEngine::label).unwrap_or_default();
    let _ = writeln!(out, "{} ({engine})", scan.title);
    let _ = writeln!(out, "Money: {}", scan.currency);
    let _ = writeln!(
        out,
        "Actors (levels from the start to the highest; * starts in the party):"
    );
    for actor in scan.actors.iter().filter(|actor| !actor.name.is_empty()) {
        let _ = writeln!(
            out,
            "  {:>3}{} {}  {} to {}",
            actor.id,
            if actor.starts_in_party { "*" } else { " " },
            actor.name,
            actor.initial_level,
            actor.max_level
        );
    }
    let _ = writeln!(
        out,
        "Maps: {}, {} with random battles",
        scan.maps, scan.maps_with_encounters
    );
    let _ = writeln!(
        out,
        "Plugins on ({}): {}",
        scan.plugins.len(),
        scan.plugins.join(" ")
    );
    describe(&mut out, "Variables", &scan.variables, all);
    describe(&mut out, "Switches", &scan.switches, all);
    out
}

/// The game's version, when its title names one (`ver.1.11`).
fn version(title: &str) -> Option<String> {
    let lower = title.to_lowercase();
    let at = lower.rfind("ver")?;
    let version = lower[at + 3..]
        .trim_start_matches(['.', ' ', 'ｓ', 's', 'i', 'o', 'n'])
        .chars()
        .take_while(|letter| letter.is_ascii_digit() || *letter == '.')
        .collect::<String>();
    let version = version.trim_end_matches('.');
    (!version.is_empty()).then(|| version.to_owned())
}

/// A first sheet for the game: the cheats every game of the engine takes.
/// Cheats of the game's own come from reading the report. `day` is the day
/// this version of the game came out, which its files do not say; without
/// it the sheet names no tested version yet.
pub fn draft(scan: &GameScan, work: &str, day: Option<&str>) -> CheatSheet {
    let cheat = |id: &str, effect| Cheat {
        id: id.to_owned(),
        name: BTreeMap::new(),
        effect,
    };
    let mut cheats = vec![
        cheat("max_money", CheatEffect::MoneyMax),
        cheat("max_level", CheatEffect::LevelMax),
        cheat("no_damage", CheatEffect::NoDamage),
    ];
    if scan.maps_with_encounters > 0 {
        cheats.push(cheat("no_encounters", CheatEffect::NoEncounters));
    }
    CheatSheet {
        format: CHEAT_SHEET_FORMAT,
        work: work.to_owned(),
        revision: 1,
        engines: scan.engine.into_iter().collect(),
        tested: day
            .map(|day| GameVersion {
                day: day.to_owned(),
                version: version(&scan.title),
            })
            .into_iter()
            .collect(),
        cheats,
    }
}

/// What a sheet's writer should know about the sheet in this game: lines
/// that start with `PROBLEM` are things the sheet cannot do here.
pub fn check(sheet: &CheatSheet, scan: &GameScan) -> Vec<String> {
    let mut lines = Vec::new();
    if let Err(problem) = sheet.validate() {
        lines.push(format!("PROBLEM the sheet is not sound: {problem}"));
    }
    match scan.engine {
        Some(engine) if !sheet.engines.contains(&engine) => lines.push(format!(
            "PROBLEM the game is {}, which the sheet does not name",
            engine.label()
        )),
        _ => {}
    }
    match version(&scan.title) {
        Some(version)
            if !sheet
                .tested
                .iter()
                .any(|tested| tested.version.as_deref() == Some(version.as_str())) =>
        {
            lines.push(format!(
                "the game is version {version}; the sheet was tried on {}",
                sheet
                    .tested
                    .iter()
                    .map(GameVersion::label)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        _ => {}
    }
    for cheat in &sheet.cheats {
        match cheat.effect {
            CheatEffect::NoEncounters if scan.maps_with_encounters == 0 => {
                lines.push(format!(
                    "{}: no map of the game has random battles",
                    cheat.id
                ));
            }
            CheatEffect::LevelMax => {
                let fixed = scan
                    .actors
                    .iter()
                    .filter(|actor| actor.starts_in_party && actor.max_level <= actor.initial_level)
                    .map(|actor| actor.name.as_str())
                    .collect::<Vec<_>>();
                if !fixed.is_empty() {
                    lines.push(format!(
                        "{}: already at the highest level from the start: {}",
                        cheat.id,
                        fixed.join(", ")
                    ));
                }
            }
            CheatEffect::Variables {
                from, to, value, ..
            } => {
                let Some(variables) = scan.variables.get(from as usize..=to as usize) else {
                    lines.push(format!(
                        "PROBLEM {}: the game has variables up to {}",
                        cheat.id,
                        scan.variables.len().saturating_sub(1)
                    ));
                    continue;
                };
                lines.push(format!(
                    "{}: {} variables, {} … {}",
                    cheat.id,
                    variables.len(),
                    variables[0].name,
                    variables[variables.len() - 1].name
                ));
                let unused = variables.iter().filter(|variable| !variable.used()).count();
                if unused > 0 {
                    lines.push(format!("{}: {unused} of them no event uses", cheat.id));
                }
                // Turning the cheat off puts back only what still holds the
                // cheat's value, so the game should never write that value.
                let written = variables
                    .iter()
                    .filter(|variable| variable.writes.contains_key(&format!("= {value}")))
                    .map(|variable| variable.id.to_string())
                    .collect::<Vec<_>>();
                if !written.is_empty() {
                    lines.push(format!(
                        "PROBLEM {}: the game's events also write {value} to {}",
                        cheat.id,
                        written.join(" ")
                    ));
                }
            }
            _ => {}
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    use super::*;

    fn game() -> TempDir {
        let directory = tempdir().unwrap();
        let game = directory.path().join("Game");
        fs::create_dir_all(game.join("js/plugins")).unwrap();
        fs::create_dir_all(game.join("data")).unwrap();
        fs::write(game.join("js/rmmz_core.js"), "core").unwrap();
        let write = |file: &str, value: Value| {
            fs::write(game.join("data").join(file), value.to_string()).unwrap();
        };
        let mut variables = vec![json!(""), json!("●進行"), json!("所持金代入用")];
        variables.extend((1..=5).map(|scene| json!(format!("シーン：{scene:03}"))));
        variables.push(json!("シーン："));
        variables.push(json!(""));
        write(
            "System.json",
            json!({
                "gameTitle": "ためし ver.1.11",
                "currencyUnit": "G",
                "partyMembers": [1],
                "variables": variables,
                "switches": ["", "周回フラグ", "", "扉"],
            }),
        );
        write(
            "Actors.json",
            json!([null,
                { "id": 1, "name": "サン", "initialLevel": 1, "maxLevel": 99 },
                { "id": 2, "name": "コール", "initialLevel": 20, "maxLevel": 20 }]),
        );
        let seen = |scene: u32| {
            json!([
                { "code": 111, "parameters": [1, scene, 0, 1, 1] },
                { "code": 122, "parameters": [scene, scene, 0, 0, 1] },
                { "code": 0, "parameters": [] }
            ])
        };
        write(
            "Map001.json",
            json!({
                "encounterList": [{ "troopId": 1 }],
                "events": [null, {
                    "pages": [{
                        "conditions": { "variableValid": true, "variableId": 3, "variableValue": 1,
                            "switch1Valid": true, "switch1Id": 3, "switch2Valid": false, "switch2Id": 1 },
                        "list": [
                            { "code": 121, "parameters": [3, 3, 0] },
                            { "code": 122, "parameters": [1, 1, 1, 0, 1] },
                            { "code": 122, "parameters": [2, 2, 0, 3, 7, 0, 0] },
                            { "code": 401, "parameters": ["\\V[2]G あります"] },
                            { "code": 355, "parameters": ["$gameVariables.setValue(1, $gameVariables.value(2));"] },
                            { "code": 111, "parameters": [0, 1, 0] }
                        ]
                    }]
                }]
            }),
        );
        write("Map002.json", json!({ "encounterList": [], "events": [] }));
        write("MapInfos.json", json!([null]));
        write(
            "CommonEvents.json",
            json!([null,
                { "list": seen(3) }, { "list": seen(4) }, { "list": seen(5) },
                { "list": seen(6) }, { "list": seen(7) }]),
        );
        write(
            "Troops.json",
            json!([null, { "pages": [{ "conditions": { "switchValid": true, "switchId": 1 }, "list": [] }] }]),
        );
        fs::write(
            game.join("js/plugins.js"),
            format!(
                "var $plugins =\n[\n{},\n{}\n];\n",
                json!({ "name": "Gauge", "status": true, "description": "", "parameters": {
                    "Gauge Variable": "1", "Colour": "3",
                    "List": "[\"{\\\"Open Switch\\\":\\\"3\\\"}\"]" } }),
                json!({ "name": "Off", "status": false, "description": "", "parameters": { "Variable": "2" } }),
            ),
        )
        .unwrap();
        fs::write(
            game.join("js/plugins/Gauge.js"),
            "if ($gameSwitches.value(1)) {}",
        )
        .unwrap();
        directory
    }

    #[test]
    fn reads_how_the_game_uses_its_variables_and_switches() {
        let directory = game();

        let scan = scan(directory.path().to_str().unwrap()).unwrap();

        assert_eq!(scan.engine, Some(GameEngine::RpgMakerMz));
        assert_eq!((scan.maps, scan.maps_with_encounters), (2, 1));
        assert_eq!(scan.plugins, ["Gauge"]);
        assert_eq!(
            scan.actors
                .iter()
                .map(|actor| (actor.name.as_str(), actor.max_level, actor.starts_in_party))
                .collect::<Vec<_>>(),
            [("サン", 99, true), ("コール", 20, false)]
        );
        let progress = &scan.variables[1];
        assert_eq!(counted(&progress.writes), "+= 1");
        assert_eq!(
            counted(&progress.named_by),
            "script in an event, setting Gauge Variable of Gauge"
        );
        let money = &scan.variables[2];
        assert_eq!(counted(&money.writes), "= game data");
        assert_eq!(
            (money.shown, counted(&money.named_by).as_str()),
            (1, "script in an event")
        );
        let scene = &scan.variables[3];
        assert_eq!(counted(&scene.writes), "= 1");
        assert_eq!(counted(&scene.asks), ">= 1, >= 1 (page)");
        assert!(!scan.variables[8].used());
        assert_eq!(counted(&scan.switches[1].asks), "on, on (battle page)");
        assert_eq!(counted(&scan.switches[1].named_by), "plugin Gauge");
        assert_eq!(counted(&scan.switches[3].writes), "on");
        assert_eq!(
            counted(&scan.switches[3].named_by),
            "setting Open Switch of Gauge"
        );
    }

    #[test]
    fn the_report_groups_what_is_named_alike_and_drafts_the_shared_cheats() {
        let directory = game();
        let scan = scan(directory.path().to_str().unwrap()).unwrap();

        let report = report(&scan, false);

        assert!(
            report.starts_with("ためし ver.1.11 (RPG Maker MZ)\nMoney: G\n"),
            "{report}"
        );
        assert!(report.contains("    1* サン  1 to 99\n"), "{report}");
        assert!(
            report.contains("Maps: 2, 1 with random battles\n"),
            "{report}"
        );
        assert!(
            report.contains(
                "  3-8 (6) [scenes]  シーン：001 … シーン：\n      writes: = 1 ×5 | asks: >= 1 ×5, >= 1 (page)\n      not used by events: 8\n"
            ),
            "{report}"
        );
        assert!(
            report.contains("      2 所持金代入用 [money]  writes: = game data"),
            "{report}"
        );
        assert!(!report.contains("      4 シーン"), "{report}");
        assert!(super::report(&scan, true).contains("      4 シーン：002 [scenes]  writes: = 1"));

        let sheet = draft(&scan, "RJ000001", Some("2026-11-12"));
        assert_eq!(sheet.validate(), Ok(()));
        assert_eq!(
            sheet.tested,
            [GameVersion {
                day: "2026-11-12".to_owned(),
                version: Some("1.11".to_owned()),
            }]
        );
        assert!(draft(&scan, "RJ000001", None).tested.is_empty());
        assert_eq!(
            sheet
                .cheats
                .iter()
                .map(|cheat| cheat.id.as_str())
                .collect::<Vec<_>>(),
            ["max_money", "max_level", "no_damage", "no_encounters"]
        );
    }

    #[test]
    fn checks_a_sheet_against_the_game() {
        let directory = game();
        let scan = scan(directory.path().to_str().unwrap()).unwrap();
        let mut sheet = draft(&scan, "RJ000001", Some("2026-11-12"));
        let variables = |from, to, value| Cheat {
            id: "gallery".to_owned(),
            name: BTreeMap::new(),
            effect: CheatEffect::Variables {
                from,
                to,
                below: 1,
                value,
            },
        };

        sheet.cheats.push(variables(3, 8, 2));
        assert_eq!(
            check(&sheet, &scan),
            [
                "gallery: 6 variables, シーン：001 … シーン：",
                "gallery: 1 of them no event uses"
            ]
        );

        sheet.cheats[4] = variables(3, 7, 1);
        sheet.tested[0].version = Some("1.0".to_owned());
        sheet.engines = vec![GameEngine::RpgMakerMv];
        assert_eq!(
            check(&sheet, &scan),
            [
                "PROBLEM the game is RPG Maker MZ, which the sheet does not name",
                "the game is version 1.11; the sheet was tried on 1.0",
                "gallery: 5 variables, シーン：001 … シーン：005",
                "PROBLEM gallery: the game's events also write 1 to 3 4 5 6 7",
            ]
        );

        sheet.cheats[4] = variables(3, 40, 2);
        assert!(
            check(&sheet, &scan)
                .contains(&"PROBLEM gallery: the game has variables up to 9".to_owned())
        );
    }

    #[test]
    fn refuses_a_folder_without_a_game_it_reads() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("Game.rgss3a"), "archive").unwrap();
        assert!(scan(directory.path().to_str().unwrap()).is_err());

        let unreadable = game();
        fs::write(
            unreadable.path().join("Game/data/System.json"),
            [0x93, 0x12],
        )
        .unwrap();
        assert!(
            scan(unreadable.path().to_str().unwrap())
                .unwrap_err()
                .contains("is not JSON")
        );
    }

    #[test]
    fn finds_a_version_in_a_title() {
        assert_eq!(version("ホロウワルド ver.1.11").as_deref(), Some("1.11"));
        assert_eq!(version("Game Ver 2.0.").as_deref(), Some("2.0"));
        assert_eq!(version("Game version1.3").as_deref(), Some("1.3"));
        assert_eq!(version("とある冒険"), None);
        assert_eq!(version("Server of the river"), None);
    }
}

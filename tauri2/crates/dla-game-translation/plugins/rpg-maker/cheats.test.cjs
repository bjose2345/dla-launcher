const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const source = fs.readFileSync(path.join(__dirname, "DLA_Cheats.js"), "utf8");

// A game with the engine's objects the script touches, in a folder of its own.
function game() {
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), "dla-cheats-"));
    fs.mkdirSync(path.join(folder, "dla-cheats"));
    // The class teaches skill 1 at level 10 and skill 9 at level 50.
    const learnings = [{ level: 10, skillId: 1 }, { level: 50, skillId: 9 }];
    const actor = (id, level, exp) => ({
        _id: id, level, _exp: exp, hp: 100, mp: 20, tp: 5,
        _skills: learnings.filter(learning => learning.level <= level).map(learning => learning.skillId).concat(77),
        actorId() { return this._id; },
        maxLevel() { return 99; },
        currentExp() { return this._exp; },
        currentClass() { return { learnings }; },
        forgetSkill(id) { this._skills = this._skills.filter(skill => skill !== id); },
        changeLevel(to) {
            this.level = to;
            this._exp = to * 1000;
            this.hp = 900;
            for (const learning of learnings) {
                if (learning.level <= to && !this._skills.includes(learning.skillId)) {
                    this._skills.push(learning.skillId);
                }
            }
        },
        changeExp(exp) { this._exp = exp; this.level = exp / 1000; },
        setHp(hp) { this.hp = hp; },
        setMp(mp) { this.mp = mp; },
        setTp(tp) { this.tp = tp; },
    });
    function Game_Actor() {}
    Game_Actor.prototype.gainHp = function (value) { this.hp += value; };
    function Game_Player() {}
    Game_Player.prototype.canEncounter = () => true;
    function Scene_Map() {}
    Scene_Map.prototype.isStarted = () => true;
    function Scene_Battle() {}
    Scene_Battle.prototype.isStarted = () => true;
    const actors = [actor(1, 40, 40000), actor(3, 12, 12000)];
    const context = {
        require,
        process: { mainModule: { filename: path.join(folder, "index.html") }, cwd: () => folder },
        Utils: { RPGMAKER_NAME: "MZ" },
        Game_Actor,
        Game_Player,
        Scene_Map,
        Scene_Battle,
        SceneManager: { _scene: new Scene_Map(), updateScene() {} },
        $gameParty: {
            _gold: 19092,
            gold() { return this._gold; },
            maxGold: () => 99999999,
            gainGold(amount) { this._gold += amount; },
            members: () => actors,
        },
        $gameActors: { actor: id => actors.find(each => each._id === id) },
        $gameVariables: {
            _data: [0, 0, 10, undefined, 1],
            changed: 0,
            value(id) { return this._data[id] || 0; },
            setValue(id, value) { this._data[id] = value; },
            onChange() { this.changed++; },
        },
        $gameSystem: {},
        $gameMap: { running: false, isEventRunning() { return this.running; } },
        $gamePlayer: { isTransferring: () => false },
    };
    const write = on => fs.writeFileSync(path.join(folder, "dla-cheats", "cheats.json"), JSON.stringify({
        version: 1,
        cheats: [
            { id: "max_money", on: on.includes("max_money"), effect: { type: "money_max" } },
            { id: "max_level", on: on.includes("max_level"), effect: { type: "level_max" } },
            { id: "no_damage", on: on.includes("no_damage"), effect: { type: "no_damage" } },
            { id: "no_encounters", on: on.includes("no_encounters"), effect: { type: "no_encounters" } },
            { id: "gallery", on: on.includes("gallery"), effect: { type: "variables", from: 1, to: 4, below: 1, value: 2 } },
            { id: "later", on: true, effect: { type: "not_known_yet" } },
        ],
    }) + " ".repeat(on.length));
    let started = false;
    const tick = () => {
        if (!started) {
            vm.runInNewContext(source, context);
            started = true;
        }
        for (let frame = 0; frame < 30; frame++) context.SceneManager.updateScene();
    };
    return { context, actors, write, tick, Game_Actor, Game_Player, folder };
}

test("applies the cheats that are on and puts every value back when they go off", () => {
    const { context, actors, write, tick } = game();
    write(["max_money", "max_level", "gallery"]);
    tick();

    assert.equal(context.$gameParty.gold(), 99999999);
    assert.deepEqual(actors.map(actor => actor.level), [99, 99]);
    assert.deepEqual(actors.map(actor => actor._skills), [[1, 77, 9], [1, 77, 9]]);
    assert.deepEqual(context.$gameVariables._data, [0, 2, 10, 2, 1]);
    assert.deepEqual(Object.keys(context.$gameSystem._dlaCheats), ["max_money", "max_level", "gallery"]);

    // Spent money comes back while the cheat is on; the story opens a scene.
    context.$gameParty.gainGold(-500);
    context.$gameVariables.setValue(1, 10);
    tick();
    assert.equal(context.$gameParty.gold(), 99999999);

    write([]);
    tick();
    assert.equal(context.$gameParty.gold(), 19092);
    assert.deepEqual(actors.map(actor => [actor.level, actor._exp, actor.hp]), [[40, 40000, 100], [12, 12000, 100]]);
    // The skill the levels taught is forgotten; the others stay.
    assert.deepEqual(actors.map(actor => actor._skills), [[1, 77], [1, 77]]);
    // The variable the game changed since is the game's; the unset one is unset again.
    assert.deepEqual(context.$gameVariables._data, [0, 10, 10, null, 1]);
    assert.equal(context.$gameSystem._dlaCheats, undefined);
});

test("a member who joins while the level cheat is on goes back to their own level", () => {
    const { context, actors, write, tick } = game();
    write(["max_level"]);
    tick();
    const joined = { ...actors[0], _id: 7, level: 5, _exp: 5000 };
    actors.push(joined);
    tick();
    assert.equal(joined.level, 99);

    write([]);
    tick();
    assert.deepEqual(actors.map(actor => actor.level), [40, 12, 5]);
});

test("the switches that change no save follow the file at once", () => {
    const { write, tick, Game_Actor, Game_Player } = game();
    const actor = new Game_Actor();
    actor.hp = 100;
    const player = new Game_Player();
    write(["no_damage", "no_encounters"]);
    tick();

    actor.gainHp(-30);
    actor.gainHp(10);
    assert.equal(actor.hp, 110);
    assert.equal(player.canEncounter(), false);

    write([]);
    tick();
    actor.gainHp(-30);
    assert.equal(actor.hp, 80);
    assert.equal(player.canEncounter(), true);
});

test("changes a save only on a map, between events", () => {
    const { context, write, tick } = game();
    write(["max_money"]);
    context.$gameMap.running = true;
    tick();
    assert.equal(context.$gameParty.gold(), 19092);

    context.$gameMap.running = false;
    context.SceneManager._scene = new context.Scene_Battle();
    tick();
    assert.equal(context.$gameParty.gold(), 19092);

    context.SceneManager._scene = new context.Scene_Map();
    tick();
    assert.equal(context.$gameParty.gold(), 99999999);
});

test("without its file the script leaves a save as it is", () => {
    const { context, write, tick, folder } = game();
    write(["max_money"]);
    tick();
    assert.equal(context.$gameParty.gold(), 99999999);

    // The launcher writes every cheat of the sheet, on or off: only a cheat
    // the file names as off is put back.
    fs.rmSync(path.join(folder, "dla-cheats", "cheats.json"));
    tick();
    assert.equal(context.$gameParty.gold(), 99999999);
    assert.deepEqual(Object.keys(context.$gameSystem._dlaCheats), ["max_money"]);
});

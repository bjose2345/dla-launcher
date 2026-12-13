/*:
 * @target MZ
 * @plugindesc Cheats from DLA Launcher. Added and removed by the launcher.
 * @author DLA
 * @url https://github.com/bjose2345/dla-launcher
 *
 * @help
 * Added by DLA Launcher when cheats are turned on for this game, and removed
 * with them. The launcher writes which cheats are on to
 * dla-cheats/cheats.json, and this plugin reads that file again whenever it
 * changes, so a cheat can be switched while the game runs.
 *
 * A cheat that changes the save remembers what it changed inside that save.
 * Switching the cheat off puts those values back the next time the save is
 * on a map.
 */
(() => {
    "use strict";
    if (typeof require !== "function") {
        return;
    }
    const fs = require("fs");
    const path = require("path");

    const gameFolder = () => {
        const main = process.mainModule && process.mainModule.filename;
        if (main) {
            return path.dirname(main);
        }
        const www = path.join(process.cwd(), "www");
        return fs.existsSync(path.join(www, "index.html")) ? www : process.cwd();
    };
    const folder = path.join(gameFolder(), "dla-cheats");
    const stateFile = path.join(folder, "cheats.json");
    const logFile = path.join(folder, "log.txt");
    const log = line => {
        try {
            fs.appendFileSync(logFile, `${new Date().toISOString()} ${line}\n`);
        } catch (error) {
            // A read-only game folder still plays.
        }
    };

    // The key under which a save keeps what its cheats changed.
    const MEMORY = "_dlaCheats";
    const CHECK_FRAMES = 30;

    let cheats = [];
    let stamp = "";
    const readState = () => {
        let now = "none";
        try {
            const stat = fs.statSync(stateFile);
            now = `${stat.mtimeMs}:${stat.size}`;
        } catch (error) {
            // No file: no cheat is on.
        }
        if (now === stamp) {
            return;
        }
        stamp = now;
        try {
            const parsed = now === "none" ? {} : JSON.parse(fs.readFileSync(stateFile, "utf8"));
            cheats = Array.isArray(parsed.cheats) ? parsed.cheats.filter(cheat => cheat && cheat.effect) : [];
        } catch (error) {
            // Half-written: read again at the next check.
            stamp = "";
            return;
        }
        log(`cheats on: ${cheats.filter(cheat => cheat.on).map(cheat => cheat.id).join(", ") || "none"}`);
    };
    const isOn = type => cheats.some(cheat => cheat.on && cheat.effect.type === type);

    const actorGainHp = Game_Actor.prototype.gainHp;
    Game_Actor.prototype.gainHp = function(value) {
        actorGainHp.call(this, value < 0 && isOn("no_damage") ? 0 : value);
    };

    // MP and TP kept full: their setters, and a skill's cost, which the
    // engine takes without them.
    const fill = actor => {
        if (isOn("mp_full") && actor.mp < actor.mmp) {
            actor.setMp(actor.mmp);
        }
        if (isOn("tp_full") && actor.tp < actor.maxTp()) {
            actor.setTp(actor.maxTp());
        }
    };
    const actorSetMp = Game_Actor.prototype.setMp;
    Game_Actor.prototype.setMp = function(mp) {
        actorSetMp.call(this, isOn("mp_full") ? this.mmp : mp);
    };
    const actorSetTp = Game_Actor.prototype.setTp;
    Game_Actor.prototype.setTp = function(tp) {
        actorSetTp.call(this, isOn("tp_full") ? this.maxTp() : tp);
    };
    const actorPaySkillCost = Game_Actor.prototype.paySkillCost;
    Game_Actor.prototype.paySkillCost = function(skill) {
        actorPaySkillCost.call(this, skill);
        fill(this);
    };

    // A variable under a floor that is on is raised to it, in battle too.
    // The save remembers the value the game gave it the first time.
    const setVariable = Game_Variables.prototype.setValue;
    Game_Variables.prototype.setValue = function(variableId, value) {
        if (typeof value === "number" && $gameSystem) {
            for (const cheat of cheats) {
                const effect = cheat.effect;
                if (cheat.on && effect.type === "variable_floor" && effect.id === variableId && value < effect.value) {
                    const memories = ($gameSystem[MEMORY] = $gameSystem[MEMORY] || {});
                    const memory = (memories[cheat.id] = memories[cheat.id] || {});
                    memory.value = effect.value;
                    memory.values = memory.values || [[variableId, value]];
                    value = effect.value;
                }
            }
        }
        setVariable.call(this, variableId, value);
    };

    const canEncounter = Game_Player.prototype.canEncounter;
    Game_Player.prototype.canEncounter = function() {
        return !isOn("no_encounters") && canEncounter.call(this);
    };

    // Each save-changing effect: `apply` remembers what it is about to
    // change in `memory` (kept in the save) and may be called again while the
    // cheat stays on; `undo` puts back what `memory` holds.
    const EFFECTS = {
        money_max: {
            apply(effect, memory) {
                if (memory.gold === undefined) {
                    memory.gold = $gameParty.gold();
                }
                const missing = $gameParty.maxGold() - $gameParty.gold();
                if (missing > 0) {
                    $gameParty.gainGold(missing);
                }
            },
            undo(memory) {
                if (memory.gold !== undefined) {
                    $gameParty.gainGold(memory.gold - $gameParty.gold());
                }
            },
        },
        level_max: {
            apply(effect, memory) {
                memory.actors = memory.actors || {};
                for (const actor of $gameParty.members()) {
                    const id = actor.actorId();
                    if (!memory.actors[id]) {
                        memory.actors[id] = {
                            exp: actor.currentExp(),
                            hp: actor.hp,
                            mp: actor.mp,
                            tp: actor.tp,
                            skills: actor._skills.slice(),
                        };
                    }
                    if (actor.level < actor.maxLevel()) {
                        actor.changeLevel(actor.maxLevel(), false);
                    }
                }
            },
            undo(memory) {
                for (const id of Object.keys(memory.actors || {})) {
                    const actor = $gameActors.actor(Number(id));
                    const before = memory.actors[id];
                    if (actor) {
                        actor.changeExp(before.exp, false);
                        // What the class teaches above the level put back
                        // came with the cheat; a level going down forgets
                        // nothing by itself.
                        for (const learning of before.skills ? actor.currentClass().learnings : []) {
                            if (learning.level > actor.level && !before.skills.includes(learning.skillId)) {
                                actor.forgetSkill(learning.skillId);
                            }
                        }
                        actor.setHp(before.hp);
                        actor.setMp(before.mp);
                        actor.setTp(before.tp);
                    }
                }
            },
        },
        // Raises the variables `from`..`to` that are below `below` to `value`.
        variables: {
            apply(effect, memory) {
                memory.value = effect.value;
                memory.values = memory.values || [];
                for (let id = effect.from; id <= effect.to; id++) {
                    if ($gameVariables.value(id) < effect.below) {
                        const raw = $gameVariables._data[id];
                        memory.values.push([id, raw === undefined ? null : raw]);
                        $gameVariables.setValue(id, effect.value);
                    }
                }
            },
            undo(memory) {
                for (const [id, raw] of memory.values || []) {
                    // A variable the game changed since is the game's again.
                    if ($gameVariables.value(id) === memory.value) {
                        $gameVariables._data[id] = raw;
                    }
                }
                $gameVariables.onChange();
            },
        },
        // Keeps the variable `id` from going under `value`: raised here
        // through the variables' own setter, which remembers it.
        variable_floor: {
            apply(effect) {
                const now = $gameVariables.value(effect.id);
                if (typeof now === "number" && now < effect.value) {
                    $gameVariables.setValue(effect.id, now);
                }
            },
            undo(memory) {
                EFFECTS.variables.undo(memory);
            },
        },
    };

    const reconcile = () => {
        // In the save from the start: the variables' setter writes to it too.
        const memories = ($gameSystem[MEMORY] = $gameSystem[MEMORY] || {});
        for (const cheat of cheats) {
            const effect = EFFECTS[cheat.effect.type];
            if (!effect) {
                continue;
            }
            if (cheat.on) {
                const first = !memories[cheat.id];
                memories[cheat.id] = memories[cheat.id] || {};
                effect.apply(cheat.effect, memories[cheat.id]);
                if (first) {
                    log(`applied ${cheat.id}`);
                }
            } else if (memories[cheat.id]) {
                effect.undo(memories[cheat.id]);
                delete memories[cheat.id];
                log(`put back ${cheat.id}`);
            }
        }
        if (Object.keys(memories).length === 0) {
            delete $gameSystem[MEMORY];
        }
    };

    // Hooked at the scene manager: a plugin may give a scene an update of
    // its own that never reaches the base scene's.
    let frames = 0;
    const updateScene = SceneManager.updateScene;
    SceneManager.updateScene = function() {
        updateScene.call(this);
        frames++;
        if (frames % CHECK_FRAMES !== 0) {
            return;
        }
        readState();
        // A save changes only on a map, also while an event runs there:
        // some games are inside an event nearly all the time. Asked with
        // `isActive`, which MV scenes have too.
        const onMap = this._scene instanceof Scene_Map && this._scene.isActive();
        if (onMap && $gameSystem && !$gamePlayer.isTransferring()) {
            try {
                reconcile();
            } catch (error) {
                log(`could not apply the cheats: ${error && error.message}`);
            }
        }
        if ((onMap || this._scene instanceof Scene_Battle) && $gameParty) {
            $gameParty.members().forEach(fill);
        }
    };

    readState();
    log(`started (${Utils.RPGMAKER_NAME})`);
})();

# Cheats from DLA Launcher for RPG Maker XP, VX and VX Ace.
#
# The launcher puts this script among the game's scripts while cheats are
# turned on for the game, and takes it out with them. It writes which
# cheats are on to dla-cheats/cheats.txt, and this script reads that file
# again whenever it changes, so a cheat can be switched while the game runs.
#
# A cheat that changes the save remembers what it changed inside that save.
# Switching the cheat off puts those values back the next time the save is
# on a map, between events.
#
# One script serves the three engines and both of their Rubies (1.8 and
# 1.9), so it keeps to what all of them have.
module DLA_Cheats
  FOLDER = "dla-cheats"
  STATE = FOLDER + "/cheats.txt"
  LOG = FOLDER + "/log.txt"
  # The key under which a save keeps what its cheats changed.
  MEMORY = "@dla_cheats"
  CHECK_FRAMES = 30
  # The effects that change values a save keeps.
  SAVED = ["money_max", "level_max", "variables"]

  @cheats = []
  @stamp = nil
  @frames = 0
  @hooked = false

  class << self
    def log(text)
      Dir.mkdir(FOLDER) unless File.directory?(FOLDER)
      File.open(LOG, "a") { |file| file.write(Time.now.strftime("%Y-%m-%d %H:%M:%S ") + text + "\n") }
    rescue StandardError
      nil
    end

    def engine
      return "VX Ace" if defined?(SceneManager)
      return "VX" if defined?(Scene_Base)
      "XP"
    end

    # One line a cheat: id, 1 or 0, the effect, then the effect's numbers.
    def read_state
      stamp = File.exist?(STATE) ? [File.mtime(STATE).to_f, File.size(STATE)] : nil
      return if stamp == @stamp
      @stamp = stamp
      cheats = []
      if stamp
        lines = File.open(STATE, "rb") { |file| file.read }.split("\n")
        # Half-written: read again at the next check.
        if lines.first != "1" || lines.last != "end"
          @stamp = nil
          return
        end
        lines[1...-1].each do |line|
          id, on, type, *numbers = line.split("\t")
          next unless id && type
          cheats << { "id" => id, "on" => on == "1", "type" => type, "numbers" => numbers.map { |number| number.to_i } }
        end
      end
      @cheats = cheats
      on = @cheats.select { |cheat| cheat["on"] }.map { |cheat| cheat["id"] }
      log("cheats on: " + (on.empty? ? "none" : on.join(", ")))
    rescue StandardError
      @stamp = nil
    end

    def on?(type)
      @cheats.any? { |cheat| cheat["on"] && cheat["type"] == type }
    end

    def members
      $game_party.respond_to?(:members) ? $game_party.members : $game_party.actors
    end

    def max_gold
      $game_party.respond_to?(:max_gold) ? $game_party.max_gold : 9999999
    end

    def max_level(actor)
      return actor.max_level if actor.respond_to?(:max_level)
      return $data_actors[actor.id].final_level if $data_actors[actor.id].respond_to?(:final_level)
      99
    end

    # The second gauge is MP from VX on and SP in XP.
    def points(actor)
      actor.respond_to?(:mp) ? actor.mp : actor.sp
    end

    def set_points(actor, value)
      actor.respond_to?(:mp=) ? actor.mp = value : actor.sp = value
    end

    def set_level(actor, level)
      if actor.respond_to?(:change_level)
        actor.change_level(level, false)
      else
        actor.level = level
      end
    end

    def set_exp(actor, exp)
      if actor.respond_to?(:change_exp)
        actor.change_exp(exp, false)
      else
        actor.exp = exp
      end
    end

    def variables
      $game_variables.instance_variable_get(:@data)
    end

    # What the class teaches above the level put back came with the cheat;
    # a level going down forgets nothing by itself.
    def forget_learned(actor, had)
      $data_classes[actor.class_id].learnings.each do |learning|
        next unless learning.level > actor.level && !had.include?(learning.skill_id)
        actor.forget_skill(learning.skill_id)
      end
    end

    def apply(cheat, memory)
      case cheat["type"]
      when "money_max"
        memory["gold"] = $game_party.gold unless memory.key?("gold")
        missing = max_gold - $game_party.gold
        $game_party.gain_gold(missing) if missing > 0
      when "level_max"
        memory["actors"] ||= {}
        members.each do |actor|
          unless memory["actors"].key?(actor.id)
            before = { "exp" => actor.exp, "hp" => actor.hp, "points" => points(actor) }
            before["tp"] = actor.tp if actor.respond_to?(:tp)
            skills = actor.instance_variable_get(:@skills)
            before["skills"] = skills.dup if skills.is_a?(Array)
            memory["actors"][actor.id] = before
          end
          set_level(actor, max_level(actor)) if actor.level < max_level(actor)
        end
      when "variables"
        from, to, below, value = cheat["numbers"]
        memory["value"] = value
        memory["values"] ||= []
        (from..to).each do |id|
          next unless $game_variables[id] < below
          memory["values"] << [id, variables[id]]
          $game_variables[id] = value
        end
      end
    end

    def undo(type, memory)
      case type
      when "money_max"
        $game_party.gain_gold(memory["gold"] - $game_party.gold) if memory.key?("gold")
      when "level_max"
        (memory["actors"] || {}).each do |id, before|
          actor = $game_actors[id]
          next unless actor
          set_exp(actor, before["exp"])
          forget_learned(actor, before["skills"]) if before.key?("skills")
          actor.hp = before["hp"]
          set_points(actor, before["points"])
          actor.tp = before["tp"] if before.key?("tp") && actor.respond_to?(:tp=)
        end
      when "variables"
        (memory["values"] || []).each do |id, raw|
          # A variable the game changed since is the game's again.
          variables[id] = raw if $game_variables[id] == memory["value"]
        end
        $game_map.need_refresh = true if $game_map.respond_to?(:need_refresh=)
      end
    end

    def reconcile
      memories = $game_system.instance_variable_get(MEMORY) || {}
      @cheats.each do |cheat|
        next unless SAVED.include?(cheat["type"])
        id = cheat["id"]
        if cheat["on"]
          first = !memories.key?(id)
          memories[id] ||= { "type" => cheat["type"] }
          apply(cheat, memories[id])
          $game_system.instance_variable_set(MEMORY, memories)
          log("applied " + id) if first
        elsif memories.key?(id)
          undo(memories[id]["type"], memories[id])
          memories.delete(id)
          log("put back " + id)
        end
      end
      # XP and VX run Ruby 1.8.1, which cannot ask whether a variable is set.
      set = $game_system.instance_variables.any? { |name| name.to_s == MEMORY }
      $game_system.send(:remove_instance_variable, MEMORY) if memories.empty? && set
    end

    def on_map?
      scene = defined?(SceneManager) ? SceneManager.scene : $scene
      return false unless defined?(Scene_Map) && scene.is_a?(Scene_Map)
      return false unless $game_system && $game_map && $game_player && $game_party
      if $game_map.respond_to?(:interpreter)
        !$game_map.interpreter.running? && !$game_player.transfer?
      else
        !$game_system.map_interpreter.running? && !$game_temp.player_transferring
      end
    end

    # Each frame the engine draws. The game's classes exist by the first.
    def tick
      hook unless @hooked
      @frames += 1
      return unless @frames % CHECK_FRAMES == 0
      read_state
      # A save changes only on a map, between events.
      reconcile if on_map?
    rescue StandardError => error
      log("could not apply the cheats: #{error.class}: #{error.message.to_s[0, 200]}")
    end

    def hook
      return unless defined?(Game_Actor) && defined?(Game_Player)
      @hooked = true
      Game_Actor.class_eval do
        unless method_defined?(:dla_cheats_set_hp)
          alias_method :dla_cheats_set_hp, :hp=
          def hp=(value)
            value = @hp if @hp && value < @hp && DLA_Cheats.on?("no_damage")
            dla_cheats_set_hp(value)
          end
        end
      end
      Game_Player.class_eval do
        if method_defined?(:encounter) && !method_defined?(:dla_cheats_encounter)
          alias_method :dla_cheats_encounter, :encounter
          def encounter(*args)
            return false if DLA_Cheats.on?("no_encounters")
            dla_cheats_encounter(*args)
          end
        elsif (method_defined?(:update_encounter) || private_method_defined?(:update_encounter)) &&
              !(method_defined?(:dla_cheats_update_encounter) || private_method_defined?(:dla_cheats_update_encounter))
          alias_method :dla_cheats_update_encounter, :update_encounter
          def update_encounter(*args)
            return if DLA_Cheats.on?("no_encounters")
            dla_cheats_update_encounter(*args)
          end
        elsif method_defined?(:encounter_count) && !method_defined?(:dla_cheats_encounter_count)
          # XP starts a battle when this count reaches 0.
          alias_method :dla_cheats_encounter_count, :encounter_count
          def encounter_count
            count = dla_cheats_encounter_count
            count == 0 && DLA_Cheats.on?("no_encounters") ? 1 : count
          end
        end
      end
      read_state
      log("started (#{engine})")
    rescue StandardError => error
      log("could not start: #{error.class}: #{error.message.to_s[0, 200]}")
    end
  end
end

# Graphics is the engine's own, kept across an F12 reset, so it is wrapped
# once. Every scene of the three engines calls its update once a frame.
class << Graphics
  unless method_defined?(:dla_cheats_update)
    alias_method :dla_cheats_update, :update
    def update(*args)
      result = dla_cheats_update(*args)
      DLA_Cheats.tick
      result
    end
  end
end

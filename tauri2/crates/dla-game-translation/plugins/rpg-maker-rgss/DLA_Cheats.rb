# Cheats from DLA Launcher for RPG Maker XP, VX and VX Ace.
#
# The launcher puts this script among the game's scripts while cheats are
# turned on for the game, and takes it out with them. It writes which
# cheats are on to dla-cheats/cheats.txt, and this script reads that file
# again whenever it changes, so a cheat can be switched while the game runs.
#
# A cheat that changes the save remembers what it changed inside that save.
# Switching the cheat off puts those values back the next time the save is
# on a map.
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
  SAVED = ["money_max", "level_max", "variables", "variable_floor"]

  # What a game's own pop-up of a hit shows for a member no damage reaches.
  # To the script asking whether there is a number to pop it is not zero, and
  # what is drawn of it is 0. It stands in for the hit's number only while
  # that script reads it, so a save never holds it.
  NO_HIT = Object.new
  class << NO_HIT
    def ==(other)
      false
    end

    def >(other)
      true
    end

    def <(other)
      false
    end

    def abs
      0
    end

    def to_s
      "0"
    end
  end

  @cheats = []
  @stamp = nil
  @frames = 0
  @hooked = false
  @quiet = false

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

    # The first number of every cheat of an effect that is on, added up.
    def added(type)
      @cheats.inject(0) { |sum, cheat| cheat["on"] && cheat["type"] == type ? sum + cheat["numbers"][0].to_i : sum }
    end

    def spared?(battler)
      on?("no_damage") && battler.is_a?(Game_Actor)
    end

    # A hit on a member no damage reaches takes 0, set before the engine
    # takes it: the battle then shows 0, or that there was no damage.
    def no_hit(battler)
      return unless spared?(battler)
      if battler.respond_to?(:result)
        result = battler.result
        result.hp_damage = 0 if result.hp_damage.is_a?(Numeric) && result.hp_damage > 0
        result.hp_drain = 0 if result.respond_to?(:hp_drain=) && result.hp_drain.to_i > 0
      elsif battler.instance_variable_get(:@hp_damage).to_i > 0
        battler.instance_variable_set(:@hp_damage, 0)
      end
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

    def max_points(actor)
      return actor.mmp if actor.respond_to?(:mmp)
      actor.respond_to?(:maxmp) ? actor.maxmp : actor.maxsp
    end

    # MP and TP kept full for a cheat switched on in the middle of play;
    # their setters keep them there.
    def fill
      mp = on?("mp_full")
      tp = on?("tp_full")
      return unless mp || tp
      members.each do |actor|
        set_points(actor, max_points(actor)) if mp && points(actor) < max_points(actor)
        actor.tp = actor.max_tp if tp && actor.respond_to?(:max_tp) && actor.tp < actor.max_tp
      end
    end

    # A variable under a floor that is on is raised to it, in battle too.
    # The save remembers the value the game gave it the first time.
    def floored(id, value)
      return value unless value.is_a?(Numeric) && $game_system
      @cheats.each do |cheat|
        next unless cheat["on"] && cheat["type"] == "variable_floor"
        floor_id, floor = cheat["numbers"]
        next unless floor_id == id && floor && value < floor
        memories = $game_system.instance_variable_get(MEMORY) || {}
        memory = (memories[cheat["id"]] ||= { "type" => cheat["type"] })
        memory["value"] = floor
        memory["values"] ||= [[id, value]]
        $game_system.instance_variable_set(MEMORY, memories)
        value = floor
      end
      value
    end

    # A game may play a sound at every level-up, and dozens started in one
    # frame can hang it.
    def quiet?
      @quiet
    end

    def set_level(actor, level)
      @quiet = true
      if actor.respond_to?(:change_level)
        actor.change_level(level, false)
      else
        actor.level = level
      end
    ensure
      @quiet = false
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
      when "variable_floor"
        # Through the variables' own setter, which raises and remembers it.
        id, floor = cheat["numbers"]
        now = $game_variables[id]
        $game_variables[id] = now if now.is_a?(Numeric) && now < floor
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
      when "variables", "variable_floor"
        (memory["values"] || []).each do |id, raw|
          # A variable the game changed since is the game's again.
          variables[id] = raw if $game_variables[id] == memory["value"]
        end
        $game_map.need_refresh = true if $game_map.respond_to?(:need_refresh=)
      end
    end

    def reconcile
      # In the save from the start: the variables' setter writes to it too.
      memories = $game_system.instance_variable_get(MEMORY) || $game_system.instance_variable_set(MEMORY, {})
      @cheats.each do |cheat|
        next unless SAVED.include?(cheat["type"])
        id = cheat["id"]
        if cheat["on"]
          first = !memories.key?(id)
          memories[id] ||= { "type" => cheat["type"] }
          apply(cheat, memories[id])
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

    # Also while an event runs on the map: some games are inside an event
    # nearly all the time.
    def on_map?
      scene = defined?(SceneManager) ? SceneManager.scene : $scene
      return false unless defined?(Scene_Map) && scene.is_a?(Scene_Map)
      return false unless $game_system && $game_map && $game_player && $game_party
      if $game_player.respond_to?(:transfer?)
        !$game_player.transfer?
      else
        !$game_temp.player_transferring
      end
    end

    def in_battle?
      scene = defined?(SceneManager) ? SceneManager.scene : $scene
      defined?(Scene_Battle) && scene.is_a?(Scene_Battle) && !$game_party.nil?
    end

    # Each frame the engine draws. The game's classes exist by the first.
    def tick
      hook unless @hooked
      @frames += 1
      return unless @frames % CHECK_FRAMES == 0
      read_state
      # A save changes only on a map.
      reconcile if on_map?
      fill if on_map? || in_battle?
    rescue StandardError => error
      log("could not apply the cheats: #{error.class}: #{error.message.to_s[0, 200]}")
    end

    def hook
      return unless defined?(Game_Actor) && defined?(Game_Player) && defined?(Game_Variables)
      @hooked = true
      Game_Actor.class_eval do
        unless method_defined?(:dla_cheats_set_hp)
          alias_method :dla_cheats_set_hp, :hp=
          def hp=(value)
            value = @hp if @hp && value < @hp && DLA_Cheats.on?("no_damage")
            dla_cheats_set_hp(value)
          end
        end
        points = method_defined?(:mp=) ? :mp= : :sp=
        unless method_defined?(:dla_cheats_set_points)
          alias_method :dla_cheats_set_points, points
          define_method(points) do |value|
            dla_cheats_set_points(DLA_Cheats.on?("mp_full") ? DLA_Cheats.max_points(self) : value)
          end
        end
        if method_defined?(:tp=) && !method_defined?(:dla_cheats_set_tp)
          alias_method :dla_cheats_set_tp, :tp=
          def tp=(value)
            dla_cheats_set_tp(DLA_Cheats.on?("tp_full") ? max_tp : value)
          end
        end
        # The points kure's skill point script gives a member to learn with.
        if method_defined?(:max_skillpoint) && !method_defined?(:dla_cheats_max_skillpoint)
          alias_method :dla_cheats_max_skillpoint, :max_skillpoint
          def max_skillpoint(*args)
            dla_cheats_max_skillpoint(*args) + DLA_Cheats.added("skill_points")
          end
        end
      end
      # The number a hit shows. A game whose own script pops the number (the
      # SideView battle script) asks the hit's result whether to pop and
      # what: there the result keeps its number and the pop draws 0.
      if defined?(Sprite_Damage) && Sprite_Damage.method_defined?(:set_damage)
        Sprite_Damage.class_eval do
          unless method_defined?(:dla_cheats_set_damage)
            alias_method :dla_cheats_set_damage, :set_damage
            def set_damage(*args)
              result = @battler.result if DLA_Cheats.spared?(@battler) && @battler.respond_to?(:result)
              hit = result.hp_damage if result && result.hp_damage.is_a?(Numeric) && result.hp_damage > 0
              result.hp_damage = DLA_Cheats::NO_HIT if hit
              dla_cheats_set_damage(*args)
            ensure
              result.hp_damage = hit if hit
            end
          end
        end
      else
        Game_Actor.class_eval do
          if method_defined?(:execute_damage)
            unless method_defined?(:dla_cheats_execute_damage)
              alias_method :dla_cheats_execute_damage, :execute_damage
              def execute_damage(*args)
                DLA_Cheats.no_hit(self)
                dla_cheats_execute_damage(*args)
              end
            end
          elsif method_defined?(:damage=) && !method_defined?(:dla_cheats_attack_effect)
            # XP: each effect takes the HP itself and leaves the number to pop.
            [:attack_effect, :skill_effect].each do |name|
              next unless method_defined?(name)
              kept = ("dla_cheats_" + name.to_s).to_sym
              alias_method kept, name
              define_method(name) do |*args|
                result = send(kept, *args)
                self.damage = 0 if DLA_Cheats.spared?(self) && damage.is_a?(Numeric) && damage > 0
                result
              end
            end
          end
        end
      end
      Game_Variables.class_eval do
        unless method_defined?(:dla_cheats_set)
          alias_method :dla_cheats_set, :[]=
          def []=(id, value)
            dla_cheats_set(id, DLA_Cheats.floored(id, value))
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

class << Audio
  unless method_defined?(:dla_cheats_se_play)
    alias_method :dla_cheats_se_play, :se_play
    def se_play(*args)
      dla_cheats_se_play(*args) unless DLA_Cheats.quiet?
    end
    alias_method :dla_cheats_me_play, :me_play
    def me_play(*args)
      dla_cheats_me_play(*args) unless DLA_Cheats.quiet?
    end
  end
end

# Sandbox duration and rescans

- [documented] The GECK lists the sandbox setting names and defaults. Duration
  base is 10 seconds and range is 0.25. Eating, furniture, idle marker and
  wandering duration multipliers are 0.75, 3, 1.5 and 0.5. The rescan bounds are 3 and 6 seconds.
  [Sandbox Package](https://geckwiki.com/index.php?title=Sandbox_Package)
  [Complete List of GameSettings](https://geckwiki.com/index.php?title=Complete_List_of_GameSettings)
  [Unused Game Settings](https://geckwiki.com/index.php?title=Unused_Game_Settings)
- [documented] Scheduled meal duration is rolled between the configured
  `fSandboxMealDurationMin` and `fSandboxMealDurationMax` in game hours.
  The GECK lists casual eating among the other activities, outside meal
  windows. [Sandbox Package](https://geckwiki.com/index.php?title=Sandbox_Package)
- [observed] Raising `fSandboxDurationBase` from 10 to 50 coincided with
  longer sit and wander spans and fewer state transitions in the measured
  saloon sessions. One actor, differing observation windows and right
  censoring limit the inference. [NPC behaviour comparison, §15.7](npc-behaviour-compare.md#157-sandbox-durations-q9_saloon_sandbox_default-q5_saloon_sandbox_x5-suggestive)
- [hypothesis] Scale each baseline duration by `(base / 10) *
  (activity multiplier / default activity multiplier) *
  max(0, 1 + (2u - 1) * range)`, where `u` is a uniform sample in [0, 1)
  and the three settings are floored at zero. Baselines are 8 seconds for
  wandering, `45 + 120 * (1 - stored energy)` seconds for furniture,
  and the existing 15–90 second marker-timer rule. Timed stays at a spot
  have a one-second minimum from arrival. No exact vanilla combination
  was isolated by the observations.
- [design] Keep rolled meal windows at their scheduled duration. The
  casual-eating duration multiplier is reserved for casual eating, which
  this scheduler has yet to implement.
- [design] With no activity available, choose a whole-second delay uniformly
  between the live rescan settings, inclusive. Each bound is at least one
  second, and inverted bounds are sorted. Equal bounds require no random
  draw. The 60-second sole-object rule
  and the Guard package's 4–12 second pauses continue to apply.
- [design] Use the engine's existing game-setting precedence: a runtime
  override, then a loaded record, then the built-in default. The defaults
  let runtime scripts change these settings even when no plugin defines them.

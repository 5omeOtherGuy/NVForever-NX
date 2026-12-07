# What does ReleaseWeatherOverride do to a weather forced without the flag?

Priority: P2
Needs: any save outside in the Mojave (Goodsprings), the console, screenshots of the sky; for the door part, a save near a worldspace door (Freeside gate, or the Divide's exit with Lonesome Road).
Spec: #6097; docs/spec-notes/world.md §6 ("Choosing a weather")

NVForever now: ReleaseWeatherOverride ends a script's weather whether or not it was forced with the override flag, and the climate's weather fades back in at once. A weather forced without the flag does not go through a door into a worldspace of another climate [hypothesis]. Lonesome Road's finale trigger (SCPT 0x0100C479) runs `forceweather` NVDLC04WastelandClear with no flag, then `releaseweatheroverride` after the stage [observed: fnvtool script decompile].

In the original:

1. In Goodsprings at noon: `ForceWeather NVHooverDamWeather` (no flag). Wait 3 game hours (`wait`). Is it still shown?
2. Then `ReleaseWeatherOverride`. Does the Mojave's weather come back at once (and does it fade), or only later?
3. `ForceWeather NVHooverDamWeather` again (no flag), then go through the Freeside gate. Does the weather follow into Freeside?

Report the `GetIsCurrentWeather NVHooverDamWeather` value after each step, with a screenshot of the sky.

## Answer, 2026-12-06: NVForever differs

[observed: captures o36b_weather_6097 and o36f_weather2_6097, save nvfstrip, `coc
Goodsprings`, noon; read with `GetIsCurrentWeather` and JIP `GetCurrentWeather`]

1. Forced without the flag, NVHooverDamWeather was still current 3 game hours later
   (TimeScale raised to 900 rather than the Wait menu).
2. ReleaseWeatherOverride on it changed nothing: still current 2.3 game hours later.
   Forced **with** the flag, the release ended it within 30 loops (NVWastelandClear).
   `GetCurrentWeatherPercent` read 1.000 in every sample, so no fade was measured.
3. It did not follow through the Freeside gate (FreesideNorthWorld showed NVUrbanClear).
   Also: `MoveTo` to the gate inside the Mojave ended it within 300 loops with no
   release (NVUrbanClear, the weather there).

NVForever ends a weather forced without the flag on ReleaseWeatherOverride
(`engine/nvforever/src/sky.rs` `release_script_weather`) and keeps it until the next
roll otherwise. The original ignores the release for it and drops it when the player
moves somewhere else. The engine should follow; this file goes with that fix (world.md §6
has the details).

# Extender spells and Hardcore stages

### SetHardcoreStageThreshold and the player stage tick

[observed] On 2026-11-25, the native capture started a fresh game in
`GSDocMitchellHouse` (`0x00103DF9`) with Fallout: New Vegas `1.4.0.525`
(`040020D0`), ten official masters, xNVSE `6.4.9`, JIP LN NVSE `57.30`,
ShowOffNVSE `184`, JohnnyGuitarNVSE `528`, and lStewieAl's Tweaks `1005`
with only `bUseConsoleOutputFile=1` enabled, in isolated read-only staging.
The [threshold probe](../../tools/capture/nvse/catalogs/wave6d7_hardcore_stage_threshold.json)
sets Water1 to 50 and Dehydration to 60, waits four ticks, then samples
the player's stage spell. It printed:

```text
PROBE|w6d7_25_hardcore_stage_threshold_and_tracking_live|thr(200->50,spAt60=1)|trk(0->1,spAt250=1)
```

The probe formats and prints the line with these commands.

```text
string_var sOut = sv_Construct "PROBE|w6d7_25_hardcore_stage_threshold_and_tracking_live|thr(%g->%g,spAt60=%g)|trk(%g->%g,spAt250=%g)" iThr0 iThr1 iSp60 iTrk0 iTrkOff iSpTrkOff
PrintToConsole "%z" sOut
```

[design] NVForever reads valid overrides during the normal player stage
evaluation. The capture sampled the spell after four ticks.

### AddSpellNS return contract

[documented] `schemas/script/functions.json` lists `AddSpellNS` as void.
[observed] The native
[spell-return probe](../../tools/capture/nvse/catalogs/wave6d12_magic_effects_explosions_proj.json)
`w6d12_01_addspell_addspellns_removespell_returns_and_pools` printed
`ns(1,0,is=1,r=1)`. The first two numbers are the results of adding the
spell twice. The last number is the subsequent `RemoveSpell` result.

[design] NVForever adopts the catalogue's void contract so the runtime
agrees with the script interface in the checked-in catalogue. Adding a
valid spell and continuing on a non-spell argument are covered by the
script regression.

```text
PROBE|w6d12_01_addspell_addspellns_removespell_returns_and_pools|add(1,0,is=1)|rem(1,1,is=1)|ns(1,0,is=1,r=1)|hp0(200,200,200)|hp1(200,200,200)|hp2(200,200,200)|bad(m=10,e=10,a=10)
```

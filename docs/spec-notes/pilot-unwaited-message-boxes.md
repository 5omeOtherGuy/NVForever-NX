# Quest Pilot unattended message boxes

- [observed in NVForever] Selecting the last Auto-Doc choice opened the
  implant menu. The last implant choice led to an insufficient-funds
  warning that returned to the same implant menu. See
  [issue #5234](https://github.com/LootJunkieAzza/NVForever/issues/5234).
- [design] On unattended multi-button boxes, prefer a visible button
  whose label is a known exit or completion phrase. Use the first
  visible button when there is no match, and leave hidden buttons alone.
  Keep the ordinary OK action for unattended single-button boxes and
  leave boxes awaited by the chain to their existing handlers.
- [design] Read the front box's labels from its queued showing for a
  form-less box and from the script HUD for a message form.
- [design] Validate and deliver a form-less box's button using that
  showing's button count and script owner. Close the same queue entry
  after the script frame, leaving later entries unanswered.
- [design] Keep unread replies from queued form-less boxes by showing
  serial and script owner. GetButtonPressed consumes that owner's oldest
  queued reply once, even when other boxes have closed in the meantime.
  Saves retain unread replies. A queued callback receives its own index
  through the callback path.

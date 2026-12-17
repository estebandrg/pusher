# Finish Pusher: real calendar and posts, the planner chat, publishing on schedule
Replace every remaining mock with daemon data, make the chat plan slots with the Planner model, and post at the scheduled time when the owner asked for it.

## Specs
S1 “Termina de implementar todo bro.”
S2 (definition) “The AI plans from what the owner says and manages the calendar. Everything it decides becomes concrete slots: account + exact datetime + content + state.”
S3 (definition) “Constraints the owner states explicitly … are checked by the system before a plan is accepted. The AI is told why a plan was rejected and corrects it.”
S4 (definition) “Slots missed because the process was not running are shown on launch; the owner decides to run now, reschedule or discard. Nothing is published out of schedule automatically.”
S5 (definition) Views: “Calendar — planned and past slots, per account … Posts — videos created, their state and destination.”

## Tasks
T1 S2-S4 — Daemon: planner (`chat.plan`, `plan.get`, `plan.accept`), auto-publish at slot time (opt-in per slot, consent given when scheduling), `slots.overview`; worker; commit pending.
T2 S4-S5 — GUI: Calendar and Posts pages on real data, missed-slot decisions, all mock data removed; worker; commit pending.
T3 S1-S2 — GUI chat talks to the planner and shows proposals to accept; parent; commit pending.
T4 S1 — Integrated checks, launch checks, docs; parent; commit pending.

## Contracts (both workers follow these exactly)
- `slots.overview {"from"?, "to"?}` → `{"slots":[{id, account, at, local_hour, title, state, reason, output, output_exists, variant_id, variant_title, template_name, auto_publish, publish:{status, error, retry, privacy}|null}]}` ordered by `at`.
- `variant.schedule` gains optional `"auto_publish": {"privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label"}`. Stored with the slot. Absent = manual publishing as today.
- `slot.set_auto_publish {"id", "auto_publish": {…}|null}` sets or clears it while the slot is planned or ready.
- `chat.plan {"message", "time_zone"}` → `{"job"}`; follow with `ai.job`; then `plan.get {"job"}` → `{"reply", "proposals":[{variant_id, variant_title, account_id, account, at, local_hour, local, ok, reason}]}`.
- `plan.accept {"job", "indexes":[…]}` → `{"results":[{index, ok, slot_id|null, reason|null}]}`.

## Log
L1 Termina de implementar todo bro.
L2 Auto-publish follows the definition (“publishes them … on AI-planned schedules”, “nothing out of schedule”). It is opt-in per slot, chosen with its privacy/caption when scheduling; a missed slot never posts by itself.

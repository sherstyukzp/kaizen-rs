# Reference: rules taken from the Python server and the apps

The Python `kaizen-server` (FastAPI) is being retired. Nothing here is a
compatibility promise: the Rust server has a new `/v1` API and a new schema.
This page records the domain rules worth keeping, so the old repo can be
archived. Sources: `kaizen-server/app/{models,mcp,services,sync}`,
`kaizen-ios/Kaizen/Models/*.swift`.

## Entities

| Entity | Key fields | Notes |
|---|---|---|
| Task | title, notes, priority 0..3, due_date, scheduled_date, start/end time, duration, completed_at, is_inbox, life_area, goal, tags, people, sort_order | Assigning a goal or life area takes the task out of the inbox. |
| Goal | title, vision/notes, icon, color, status, start/target date, progress type/start/target/label, life area, tags | Statuses: active, completed, paused, cancelled. |
| GoalProgressEntry | goal, date, value, note | The goal's current value is the value of the latest entry by date, else the start value. |
| Habit | title, notes, icon, color, frequency, weekdays / month days / interval, start date, quantity goal (count, unit, period), reminder time, end condition, life area, goal, tags | |
| HabitEntry | habit, date, status, value | Statuses: completed, skipped, failed. |
| LifeArea | name, description, icon, color, sort_order, favorite | |
| Tag, Person | name, color, favorite | |
| Note | title, content (Markdown), pinned, favorite, life area, goal, tags, people | Python had Note and NoteMarkdown; Rust has one Note. |
| SmartList | name, icon, color, match_all, filters: tags, people, life areas, goals, priorities, scheduled/due date filter, content keywords | |
| UserSettings | display name, time format, week start, weekend days | Rust adds an IANA time zone. |

All syncable records were soft-archivable (`is_archived`), versioned
(`version`), and tagged with the last writing device.

## Rules

**Tasks**
- Today: not archived, not completed, and `scheduled_date` or `due_date` is
  today. (Python compared against the UTC day, which was a bug for anyone not
  in UTC; Rust uses calendar dates in the user's time zone.)
- Inbox: `is_inbox`, not archived, not completed, no goal and no life area.
- Upcoming: not completed, `scheduled_date` after today.
- Completing sets `completed_at`; uncompleting clears it.

**Goals: 8 progress types** `completedTasks, numeric, money, percentage,
weight, distance, time, custom`.
- completedTasks: completed linked tasks / all linked tasks (0 when none).
- money with target > start (saving up): `current / target`. The start value is
  an already saved balance, so progress is the share of the target.
- everything else (and money with target <= start): `(current - start) /
  (target - start)`, 0 when the range is ~0.
- Always clamped to 0..1. Default labels: money `$`, weight `kg`, distance
  `km`, time `h`.

**Habits**
- Frequency `weekly` (weekdays, 0 = Sunday .. 6 = Saturday), `monthly` (days
  1..31), `interval` (every N days counted from start date).
- Never scheduled before the start date.
- Completed on a day: with a quantity goal, the sum of that day's entry values
  >= goal count; otherwise any completed entry that day.
- Current streak: walk back from today; if today is scheduled and not done yet,
  start from yesterday (grace). A scheduled day must be completed or the
  streak ends; unscheduled days are skipped; completions logged before the
  start date count. Max 366 days.
- Completion rate over N days: completed scheduled days / scheduled days.
- Quantity goal units: times, steps, kg, g, lb, oz, ml, l, flOz, cup, minutes,
  hours, kcal, kj, m, km, mi, ft, custom; periods day/week/month/year.
- End conditions: never, date, streak, totalCompletions, totalSum.

**Smart lists**: each non-empty filter yields one boolean; `match_all` means
AND, otherwise OR; no filters matches everything. Date filters: any, today,
thisWeek, hasDate, noDate. Content keywords are comma separated and match the
title or notes case-insensitively.

## Python MCP tools (26)

Tasks: `list_tasks(filter=today|upcoming|all|inbox|completed)`, `create_task`,
`update_task`, `complete_task`, `uncomplete_task`, `archive_task`,
`unarchive_task`, `delete_task`, `search_tasks(query, include_completed)`.
Habits: `list_habits(for_date)`, `log_habit(status)`, `create_habit`.
Goals: `list_goals(status)`, `create_goal`, `update_goal`,
`update_goal_status`, `update_goal_progress`.
Notes: `list_notes(filter=all|favorites|pinned, limit)`, `get_note`,
`search_notes`, `create_note`, `update_note`.
Other: `list_life_areas`, `list_tags`, `list_persons`, `get_daily_summary`.

Gaps the Rust version should close: tool descriptions in English; write
access for tags, people, life areas and smart lists; deleting/archiving for
every entity.

## Sync scenarios worth keeping as tests

From `tests/test_sync_service.py` and `tests/test_sync_router*.py`:
- a retried push with the same `mutation_id` returns the cached result and
  writes nothing;
- a push based on an old version is reported as a conflict with the server's
  copy;
- deletes reach other devices as tombstones;
- pull is paginated and resumable from the returned cursor;
- batch and payload size limits (Python: 500 records, 5 MB, 2000 per page).

# UI

The board is the primary human surface. It must stay readable while many agents
run in parallel. Context is summary-first; raw detail is opt-in.

## Visual direction

- **Dark walnut + cream.** Walnut panels, cream paper text, brass accents,
  muted green/red stamps.
- **Boxy.** Square corners, thick borders, beveled insets, visible seams,
  wooden trays and planks. No blur, no glass, no rounded pills.
- **Subtle grain.** CSS-only layered gradients/noise; no external image assets.
- **Stamped labels.** Monospace uppercase metadata and status stamps.
- **Calm density.** Fewer lines by default; expand for detail.

The current dark ink/Chinese-motif theme is superseded.

## Board

- Five columns: Inbox, Working, Review, Blocked, Done.
- Cards are compact planks: title, status/phase stamp, priority and label
  badges, AC count, agent count, small live dot when activity exists.
- Clicking a card opens the detail panel.
- Create ticket from the top bar.
- Empty columns stay visible but quiet.

## Ticket detail hierarchy

Always visible, top to bottom:

1. **Header** — title, ticket id, status/phase stamps, priority and label
   badges, age, Stop/Reopen, Edit.
2. **Edit mode** — toggled from the header; exposes title, description,
   priority (None/Low/Medium/High/Urgent), freeform label chips, and AC rows.
   Saving records `human_interactions` and a `TicketEdited` event.
3. **Description** — human-readable intent; editable by the human.
4. **Acceptance criteria** — id, text, verification if present. Human-owned and
   editable with audit; the coordinator cannot edit them.
5. **Blockers** — every pending human decision:
   - open questions with multiple-choice buttons and free text;
   - followup proposals with Add/Reject;
   - harness-change proposals with Approve/Reject;
   - AC-amendment proposals.
6. **Comments** — human and coordinator comments, latest first, with a compact
   composer at the top.
7. **Status updates** — compact per-agent rows: role, status, latest one-line
   summary, elapsed time. Expand a row for task, tools, report, and transcript.
   Live token output is a toggle, off by default.

Collapsed by default: description detail, status updates, followups, harness
changes, raw event data. The AC contract and comments are the default reading
surface.

## New Ticket and From Transcript

- Fields: title, description (dictation-friendly), priority, labels, acceptance
  criteria.
- **From Transcript** button opens a transcript panel:
  - paste a long transcript;
  - **Propose** runs the drafter;
  - returns 3–6 short ACs, each under 10 words;
  - each proposal has a checkbox, inline edit, and discard/cross;
  - the human can add custom ACs;
  - Create is enabled with at least one selected AC.
- Show a word counter on proposed ACs and keep the layout short.
- On create, send the transcript and every proposal decision for audit.

## Blockers

Blockers are the most important interactive area. They must be impossible to
miss and require one click where possible:

- Question: option buttons plus a free-text input.
- Followup: Add ticket / Reject.
- Harness change: Approve / Reject.
- Any approval that needs a human pauses the ticket until answered.

## Comments and status

- Comments are a dedicated latest-first thread with a compact composer at the
  top of the detail view.
- Status updates are per-agent and compact. The default row is one line; expand
  for details. Do not show a global live token feed by default.
- Raw JSON is never shown unless the human opens an explicit “raw” disclosure.

## Current implementation

`crates/ren-web/src/main.rs` and `style.css` currently render a dark ink theme
with always-visible activity, full agent reports, and all detail sections. The
redesign in [PLAN.md](../PLAN.md) replaces the theme and restructures the detail
view around the hierarchy above.

## Accessibility and responsiveness

- Buttons and checkboxes are keyboard reachable.
- Contrast stays readable on walnut and cream.
- The detail panel becomes a full-width drawer on narrow screens.
- Reduced-motion preferences are respected.
- Live updates never steal focus; blockers announce themselves without moving
  unrelated content.
